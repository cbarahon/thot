//! Fault injection across the scheduler, wire protocol and local-agent RPC boundary.
//! Author: Carlos; created 2026-12-12; last edited by Codex on 2026-12-16.
use super::*;
mod other_provider;
mod recording;
mod results;
use super::{
    handlers::programs::{native_parameters, output_collection_deadline, test_limits},
    observation::{pull_capture, pull_native_outputs, standalone_outcome},
    session::close_guest_for_release,
    transfer::{stage_delivery, verify_retained_delivery},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    os::{
        fd::AsRawFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::Path,
};
use thot_core::{
    on_demand::frozen::SavedPlan,
    run_files::ReasonCode,
    sandbox_contracts::{PlatformCapability, provider::*},
    sandbox_protocol::*,
};

#[test]
fn directory_delivery_wire_transfers_archive_before_guest_extraction() {
    let staging =
        std::env::temp_dir().join(format!("thot-directory-wire-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&staging).unwrap();
    let archive_path = staging.join("archive.tar");
    let archive_bytes = b"bounded synthetic archive bytes";
    fs::write(&archive_path, archive_bytes).unwrap();
    let sha256 = format!("{:x}", Sha256::digest(archive_bytes));

    let (socket, mut peer) = UnixStream::pair().unwrap();
    let expected_hash = sha256.clone();
    let worker = std::thread::spawn(move || {
        let mut received = Vec::new();
        loop {
            let request: AgentRequest = read_frame(&mut peer).unwrap();
            match request {
                AgentRequest::StageFileChunk(chunk) => {
                    assert_eq!(chunk.file_path, "/work/.thot/inputs/id-tree.tar");
                    received.extend_from_slice(&chunk.bytes);
                    write_frame(
                        &mut peer,
                        &AgentResponse::StageFileChunkResult(StageFileChunkResult {
                            task_id: chunk.task_id,
                            complete: chunk.final_chunk,
                            sha256: chunk.final_chunk.then_some(chunk.expected_sha256),
                        }),
                    )
                    .unwrap();
                    if chunk.final_chunk {
                        break;
                    }
                }
                _ => panic!("expected a directory archive chunk"),
            }
        }
        assert_eq!(received, archive_bytes);
        assert_eq!(format!("{:x}", Sha256::digest(&received)), expected_hash);
        match read_frame::<_, AgentRequest>(&mut peer).unwrap() {
            AgentRequest::ExtractDirectoryInput(request) => {
                assert_eq!(request.archive_path, "/work/.thot/inputs/id-tree.tar");
                assert_eq!(request.target_path, "/work/.thot/inputs/id-tree");
                assert_eq!(request.expected_sha256, expected_hash);
                assert_eq!(request.max_bytes, 64);
                assert_eq!(request.max_files, 5);
                write_frame(
                    &mut peer,
                    &AgentResponse::DirectoryInputStaged {
                        path: request.target_path,
                        sha256: request.expected_sha256,
                    },
                )
                .unwrap();
            }
            _ => panic!("expected a directory extraction request"),
        }
    });
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut session = Session {
        socket: File::from(std::os::fd::OwnedFd::from(socket)),
        peer: None,
        copy_delay: None,
        fail_unmount: false,
        fail_close: false,
        events,
    };
    let staged = stage_delivery(
        &mut session,
        &serde_json::json!({"path":archive_path,"bytes":archive_bytes.len(),"sha256":sha256}),
        "tree",
        Instant::now() + Duration::from_secs(2),
        2,
        true,
        64,
        5,
    )
    .unwrap();
    assert_eq!(staged, "/work/.thot/inputs/id-tree");
    unsafe { libc::shutdown(session.socket.as_raw_fd(), libc::SHUT_RDWR) };
    worker.join().unwrap();
    fs::remove_dir_all(staging).unwrap();
}
#[derive(Default)]
struct Provider {
    /// Student whose guest never starts.
    unavailable: Option<&'static str>,
    /// Cause for which the first start fails. The later ones work.
    first_start: Mutex<Option<FailureKind>>,
    prepare_error: Option<&'static str>,
    prepare_delay: Duration,
    /// Time that every VM needs to start.
    boot_delay: Duration,
    /// Time needed to copy the test programs.
    copy_delay: Duration,
    /// How the guest answers when it is asked to run a test.
    answer: Option<results::Answers>,
    events: Arc<Mutex<Vec<String>>>,
}
struct Session {
    /// Time needed to copy the test programs, if this guest can run them.
    copy_delay: Option<Duration>,
    socket: File,
    peer: Option<std::thread::JoinHandle<()>>,
    fail_unmount: bool,
    fail_close: bool,
    events: Arc<Mutex<Vec<String>>>,
}
impl Guest for Session {
    fn channel(&mut self) -> &mut dyn Channel {
        &mut self.socket
    }
    fn capabilities(&self) -> &[PlatformCapability] {
        &[]
    }
    fn negotiate_modules(
        &mut self,
        offer: ModuleOffer,
        blobs: &BTreeMap<String, Vec<u8>>,
        _: Instant,
    ) -> StepResult<()> {
        for operation in &offer.operations {
            let blob = &blobs[&operation.executable_sha256];
            assert_eq!(blob.len() as u64, operation.length);
            assert_eq!(
                format!("{:x}", Sha256::digest(blob)),
                operation.executable_sha256
            );
        }
        std::thread::sleep(self.copy_delay.expect("no Bash node is eligible"));
        Ok(())
    }
    /// Acknowledge the verified share receipt in the replacement-session fixture.
    ///
    /// - `input`: file identity captured for the delivery under test.
    /// - `_deadline`: unused because the fixture does no I/O.
    fn publish_input(
        &mut self,
        input: &VerifiedInput,
        _deadline: Instant,
    ) -> StepResult<GuestInput> {
        assert_eq!(input.staged_path, Path::new("/staging/attempt-1"));
        assert_eq!(input.bytes, 42);
        assert_eq!(input.delivery_id, "ova");
        self.events.lock().unwrap().push("publish".into());
        Ok(GuestInput {
            path: "/verified/mounted.ova".into(),
            sha256: input.sha256.clone(),
        })
    }
    /// Reject share detach because this scheduler fixture has no share export.
    ///
    /// # Parameters
    /// - `self`: fake session used by the scheduler test.
    /// - `_deadline`: unused operation deadline.
    fn detach_inputs(&mut self, _deadline: Instant) -> Result<()> {
        if self.fail_unmount {
            return Err("Broken pipe".into());
        }
        Ok(())
    }
    /// Close the fake session and record whether removal could be verified.
    ///
    /// The ownership journal is unused because the fixture has no external guest.
    fn close(&mut self, _: &mut dyn Ownership) -> Result<()> {
        unsafe {
            libc::shutdown(self.socket.as_raw_fd(), libc::SHUT_RDWR);
        }
        if let Some(peer) = self.peer.take() {
            peer.join().unwrap();
        }
        self.events.lock().unwrap().push("close".into());
        if self.fail_close {
            return Err("guest removal unverified".into());
        }
        Ok(())
    }
}
impl SandboxProvider for Provider {
    /// Accept the test fixture's provider configuration without host probing.
    ///
    /// # Parameters
    /// - `self`: fake provider recording scheduler lifecycle events.
    /// - `_`: unused provider configuration.
    /// - `_`: unused cache path.
    fn preflight(&self, _: &ProviderConfiguration, _: &Path) -> Result<()> {
        Ok(())
    }
    /// Record baseline preparation and return the test cache fixture.
    ///
    /// # Parameters
    /// - `self`: fake provider recording scheduler lifecycle events.
    /// - `_`: unused provider configuration.
    /// - `_`: unused cache path.
    /// - `_`: unused preparation context.
    /// - `_`: unused ownership journal.
    fn prepare(
        &self,
        _: &ProviderConfiguration,
        _: &Path,
        _: &PreparationContext,
        _: &mut dyn Ownership,
    ) -> Result<Baseline> {
        self.events.lock().unwrap().push("prepare".into());
        std::thread::sleep(self.prepare_delay);
        if let Some(error) = self.prepare_error {
            return Err(error.into());
        }
        Ok(Baseline::new("baseline".into(), ()))
    }
    /// Create a socket-backed guest double for the scheduler test.
    ///
    /// # Parameters
    /// - `self`: fake provider recording scheduler lifecycle events.
    /// - `_`: unused provider configuration.
    /// - `_`: unused baseline fixture.
    /// - `request`: student and run identity forwarded to the fake agent.
    /// - `_`: unused ownership journal.
    fn create_student(
        &self,
        _: &ProviderConfiguration,
        _: &Baseline,
        request: &StudentEnvironment,
        _: &mut dyn Ownership,
    ) -> StepResult<Box<dyn Guest>> {
        self.events.lock().unwrap().push("create".into());
        if self.unavailable == Some(request.student_id.as_str()) {
            return Err("the VM did not start".into());
        }
        if let Some(kind) = self.first_start.lock().unwrap().take() {
            return Err(StepError::new(kind, "no answer"));
        }
        std::thread::sleep(self.boot_delay);
        let (socket, mut peer) = UnixStream::pair().unwrap();
        let run_id = request.run_id.clone();
        let student_id = request.student_id.clone();
        let answer = self.answer.clone();
        let worker = std::thread::spawn(move || {
            let mut output = Default::default();
            while let Ok(request) = read_frame(&mut peer) {
                let AgentRequest::AcquireDelivery {
                    task_id,
                    delivery,
                    source,
                } = request
                else {
                    let answer = answer.as_ref().expect("this guest runs no test");
                    match results::respond(request, answer, &mut output) {
                        Some(response) => write_frame(&mut peer, &response).unwrap(),
                        // The VM stops.
                        None => return,
                    }
                    continue;
                };
                write_frame(
                    &mut peer,
                    &AgentResponse::AcquisitionRequested {
                        task_id,
                        run_id: run_id.clone(),
                        student_id: student_id.clone(),
                        delivery,
                        source,
                    },
                )
                .unwrap();
            }
        });
        Ok(Box::new(Session {
            socket: File::from(std::os::fd::OwnedFd::from(socket)),
            peer: Some(worker),
            copy_delay: self.answer.is_some().then_some(self.copy_delay),
            fail_unmount: false,
            fail_close: false,
            events: self.events.clone(),
        }))
    }
}
/// Describe a small Alpine platform for the fake provider.
fn configuration(root: &Path) -> ProviderConfiguration {
    ProviderConfiguration {
        kind: thot_core::sandbox_contracts::ProviderKind::KvmAlpine,
        provider_settings: thot_core::sandbox_contracts::provider::ProviderSettings::Alpine {
            no_kvmapf: true,
        },
        image: Some(thot_core::sandbox_contracts::provider::ResolvedImage {
            url: String::new(),
            version: "test".into(),
            sha512: String::new(),
            source: thot_core::sandbox_contracts::provider::ImageSource::ProjectUrl,
            notice: None,
        }),
        cpus: 1,
        memory_mib: 512,
        disk_gib: 4,
        packages: vec![],
        agent: root.join("agent"),
        agent_sha256: String::new(),
        build: String::new(),
        host_timeout_seconds: 10,
        preparation_timeout_seconds: 10,
        guest_boot_timeout_seconds: 10,
        guest_network: thot_core::sandbox_contracts::provider::GuestNetwork::Disabled,
        firmware: "bios".into(),
        input_mode: "transfer".into(),
        allow_sharing: false,
        network_mappings: BTreeMap::new(),
        preparation_scripts: Vec::new(),
        files: Default::default(),
    }
}
/// Describe the engine that owns `run`.
fn active(run: &Path, run_id: &str) -> Active {
    Active {
        version: 1,
        run: run.to_owned(),
        project: run.to_owned(),
        run_id: run_id.into(),
        pid: 0,
        start_identity: String::new(),
        boot_id: String::new(),
        endpoint: None,
    }
}
/// Verify acquisition outcomes retain OS-style codes and failure diagnostics.
#[test]
fn operational_retry_is_retained_and_missing_work_blocks_only_its_dependents() {
    let root = std::env::temp_dir().join(format!("thot-scheduler-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let listener = UnixListener::bind(root.join("agent.sock")).unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let broker_events = events.clone();
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let committed = attempts.clone();
    let broker = std::thread::spawn(move || {
        for _ in 0..11 {
            let (mut socket, _) = listener.accept().unwrap();
            let command: Command = serde_json::from_reader(&mut socket).unwrap();
            let response = match command {
                Command::Node { progress, .. } => {
                    assert!(progress.eligible || progress.reason.is_some());
                    broker_events.lock().unwrap().push("node".into());
                    serde_json::json!({"acknowledged":true})
                }
                Command::Acquire { test, attempt, .. } => {
                    if test == "acquire" && attempt == 1 {
                        serde_json::json!({"available":false,"outcome":"platform_error","reason":"Input/output error","retryable":true})
                    } else if test == "acquire" {
                        serde_json::json!({"available":true})
                    } else {
                        serde_json::json!({"available":false,"outcome":"missing","reason":"confirmed absence"})
                    }
                }
                Command::Attempt { attempt, .. } => {
                    committed.lock().unwrap().push((
                        attempt.test,
                        attempt.number,
                        attempt.outcome,
                        attempt.exit_code,
                        attempt.stderr,
                    ));
                    serde_json::json!({"acknowledged":true})
                }
                _ => panic!("unexpected broker command"),
            };
            socket
                .write_all(serde_json::to_string(&response).unwrap().as_bytes())
                .unwrap();
        }
    });
    let node = |id: &str, requires: Value| serde_json::json!({"id":id,"operation":"delivery/acquire","requires":requires,"parameters":{"delivery":{"delivery_id":"script"}},"settings":{"retries":1,"timeout_seconds":2}});
    let plan = serde_json::json!({"plan":{"settings":{"runtime":{"transfer_timeout_seconds":10}},"students":[{"student_id":"student","assignments":{"script":{"source":"submissions"}}}],"nodes":[node("acquire",serde_json::json!([])),node("independent",serde_json::json!([])),node("blocked",serde_json::json!([{"test":"independent"}]))]}});
    let config = configuration(&root);
    let active = active(&root, "run_test");
    let provider = Arc::new(Provider {
        events: events.clone(),
        ..Provider::default()
    });
    let run = Run {
        plan: crate::test_plan::saved(plan).plan,
        provider,
        configuration: config,
        catalog: root.join("catalog"),
        active,
        runtime: root.clone(),
        cache: root.clone(),
        running: Arc::default(),
    };
    let outcome = execute(&run, &History::default(), |_| {});
    assert_eq!(outcome, Ok(RunOutcome::Completed));
    broker.join().unwrap();
    assert_eq!(
        *attempts.lock().unwrap(),
        vec![
            (
                "acquire".into(),
                1,
                "platform_error".into(),
                Some(1),
                b"Input/output error".to_vec(),
            ),
            ("acquire".into(), 2, "completed".into(), Some(0), vec![]),
            (
                "independent".into(),
                1,
                "missing".into(),
                Some(1),
                b"confirmed absence".to_vec(),
            ),
            ("blocked".into(), 1, "blocked".into(), None, vec![],)
        ]
    );
    let events = events.lock().unwrap();
    assert_eq!(&events[..3], &["prepare", "node", "create"]);
    assert_eq!(events.iter().filter(|event| *event == "prepare").count(), 1);
    assert_eq!(events.last().unwrap(), "close");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn timeout_capture_is_retained_with_a_bounded_collection_window() {
    let (socket, mut peer) = UnixStream::pair().unwrap();
    let worker = std::thread::spawn(move || {
        for stderr in [false, true] {
            assert!(
                matches!(read_frame::<_,AgentRequest>(&mut peer).unwrap(),AgentRequest::ReadCapture{stderr:requested,..} if requested==stderr)
            );
            write_frame(
                &mut peer,
                &AgentResponse::CaptureChunk {
                    bytes: if stderr { vec![] } else { vec![255] },
                    complete: true,
                },
            )
            .unwrap();
        }
    });
    let mut guest = Session {
        socket: File::from(std::os::fd::OwnedFd::from(socket)),
        peer: Some(worker),
        copy_delay: None,
        fail_unmount: false,
        fail_close: false,
        events: Default::default(),
    };
    let capture = CaptureReference {
        id: "opaque".into(),
        stdout_bytes: 1,
        stderr_bytes: 0,
        stdout_sha256: format!("{:x}", Sha256::digest([255])),
        stderr_sha256: format!("{:x}", Sha256::digest([])),
        stdout_truncated: false,
        stderr_truncated: false,
    };
    let deadline = Instant::now() - Duration::from_millis(10);
    assert!(pull_capture(&mut guest, &capture, false, deadline).is_err());
    let collection = output_collection_deadline();
    assert_eq!(
        pull_capture(&mut guest, &capture, false, collection).unwrap(),
        [255]
    );
    assert!(
        pull_capture(&mut guest, &capture, true, collection)
            .unwrap()
            .is_empty()
    );
    guest.peer.take().unwrap().join().unwrap();
}

/// Reclaim staging after a lost connection only if guest teardown is verified.
#[test]
fn failed_detach_does_not_prevent_verified_guest_removal() {
    let (left, _right) = UnixStream::pair().unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut guest = Session {
        socket: File::from(std::os::fd::OwnedFd::from(left)),
        peer: None,
        copy_delay: None,
        fail_unmount: true,
        fail_close: false,
        events: events.clone(),
    };
    let mut journal = AgentOwnership {
        runtime: PathBuf::from("/unused"),
        run_id: "run_test".into(),
    };
    let result = close_guest_for_release(&mut guest, Instant::now(), &mut journal).unwrap();
    assert!(result.unwrap().contains("Broken pipe"));
    assert_eq!(events.lock().unwrap().as_slice(), ["close"]);
    guest.fail_close = true;
    let result = close_guest_for_release(&mut guest, Instant::now(), &mut journal).unwrap_err();
    assert!(result.contains("Broken pipe"));
    assert!(result.contains("guest removal unverified"));
}

/// Reuse the host receipt and republish the same file when an import retries in another guest.
#[test]
fn shared_delivery_is_republished_for_a_replacement_guest() {
    let root = PathBuf::from("/unused");
    let events = Arc::new(Mutex::new(Vec::new()));
    let plan = crate::test_plan::plan(serde_json::json!({
        "deliveries":{"ova":{"kind":"file","required":true}},
        "students":[{"student_id":"student-01"}],
        "operations":{"ova/import":{"parameters":{"ova":{"kind":"file","required":true}}}},
        "nodes":[{"id":"import","operation":"ova/import"}]
    }));
    let run = Run {
        plan: Arc::new(plan),
        provider: Arc::new(Provider {
            events: events.clone(),
            ..Provider::default()
        }),
        configuration: ProviderConfiguration {
            input_mode: "share".into(),
            ..configuration(&root)
        },
        catalog: root.clone(),
        active: active(&root, "run_test"),
        runtime: root.clone(),
        cache: root.clone(),
        running: Arc::default(),
    };
    let student = &run.plan.students[0];
    let history = History::default();
    let mut evidence = Evidence {
        available: BTreeMap::from([(
            "ova".into(),
            serde_json::json!({
                "available":true, "path":"/staging/attempt-1", "bytes":42,
                "sha256":"receipt-digest", "guest_path":"/retired-guest/ova"
            }),
        )]),
        ..Evidence::default()
    };
    let step = Scheduler::new(&run.plan, student, &history)
        .unwrap()
        .next(&mut evidence)
        .unwrap()
        .unwrap();
    let baseline = run.prepare().unwrap();
    let mut session = super::session::Session::new(&run, student, Some(&baseline));
    let deadline = Instant::now() + Duration::from_secs(2);
    for replace_session in [false, false, true] {
        if replace_session {
            session.close().unwrap();
        }
        session.open(deadline).unwrap();
        let mut context = StepContext {
            run: &run,
            student,
            previous: None,
            step: &step,
            session: &mut session,
            evidence: &mut evidence,
            values: ResolvedBindings {
                parameters: crate::test_plan::bindings(
                    serde_json::json!({"ova":{"file_delivery":"ova"}}),
                ),
                ..ResolvedBindings::default()
            },
            deadline,
        };
        let parameters = native_parameters(&mut context).unwrap();
        assert_eq!(parameters["ova"], "/verified/mounted.ova");
    }
    session.close().unwrap();
    assert_eq!(
        events.lock().unwrap().as_slice(),
        [
            "prepare", "create", "publish", "close", "create", "publish", "close"
        ]
    );
}

#[test]
fn standalone_artifact_transfer_rejects_disconnect_and_tampering() {
    use thot_core::native_test::{OutputFile, OutputManifest, OutputSpec};
    let artifact = b"a\0\xffb";
    let size = artifact.len() as u64;
    let manifest = OutputManifest::from_files(vec![OutputFile {
        role: "fixture".into(),
        path: "fixture.bin".into(),
        size_bytes: size,
        sha256: format!("{:x}", Sha256::digest(artifact)),
    }])
    .unwrap();
    let specs = [OutputSpec {
        role: "fixture".into(),
        path: "fixture.bin".into(),
        required: true,
        max_bytes: 1024,
    }];
    for (chunks, accepted) in [
        (vec![artifact[..2].to_vec(), artifact[2..].to_vec()], true),
        (vec![artifact[..2].to_vec()], false),
        (vec![b"bad!".to_vec()], false),
    ] {
        let (left, mut right) = UnixStream::pair().unwrap();
        let peer = std::thread::spawn(move || {
            let mut offset = 0;
            for bytes in chunks {
                let request = read_frame::<_, AgentRequest>(&mut right).unwrap();
                assert!(matches!(request, AgentRequest::ReadOutput {
                    offset: received, max_bytes, ..
                } if received == offset && max_bytes == size));
                let complete = offset + bytes.len() as u64 == size;
                let next = offset + bytes.len() as u64;
                write_frame(
                    &mut right,
                    &AgentResponse::OutputChunk {
                        output_id: "attempt".into(),
                        path: "fixture.bin".into(),
                        offset,
                        complete,
                        bytes,
                    },
                )
                .unwrap();
                offset = next;
            }
        });
        let mut guest = Session {
            socket: File::from(std::os::fd::OwnedFd::from(left)),
            peer: None,
            copy_delay: None,
            fail_unmount: false,
            fail_close: false,
            events: Default::default(),
        };
        let result = pull_native_outputs(
            &mut guest,
            "attempt",
            &manifest,
            &specs,
            Instant::now() + Duration::from_secs(2),
            true,
        );
        peer.join().unwrap();
        if accepted {
            assert_eq!(result.unwrap()[0].bytes, artifact);
        } else {
            assert!(result.is_err());
        }
    }
}

#[test]
fn only_reserved_codes_and_crashes_mean_that_there_is_no_result() {
    let mut result = ExecuteTaskResult {
        capture: None,
        task_id: "test".into(),
        run_id: "run".into(),
        student_unit_id: "student".into(),
        exit_code: None,
        signal: None,
        stdout: String::new(),
        stderr: String::new(),
        diagnostics: String::new(),
        elapsed_ms: 1,
        status: ExecutionStatus::Completed,
        timed_out: false,
        resource_exceeded: false,
        platform_error: false,
        failure: None,
        cancelled: false,
        interrupted: false,
        truncated: false,
        output_manifest: None,
    };
    let outcome = |result: &ExecuteTaskResult| {
        let (outcome, _, reason) = standalone_outcome(result, true);
        (outcome, reason)
    };
    let no_result = ("platform_error", Some(ReasonCode::InfrastructureFailure));
    let crash = ("platform_error", Some(ReasonCode::TestCrash));
    for code in 0..=255 {
        result.exit_code = Some(code);
        let expected = if code == 115 {
            crash
        } else if (101..=119).contains(&code) {
            no_result
        } else {
            ("completed", None)
        };
        assert_eq!(outcome(&result), expected, "exit {code}");
        assert_eq!(standalone_outcome(&result, false).0, "completed");
    }
    result.exit_code = None;
    result.signal = Some(libc::SIGSEGV);
    assert_eq!(outcome(&result), crash);
    result.signal = None;
    result.exit_code = Some(101);
    result.cancelled = true;
    assert_eq!(outcome(&result).0, "cancelled");
    result.cancelled = false;
    result.timed_out = true;
    assert_eq!(
        outcome(&result),
        ("timed_out", Some(ReasonCode::TestTimeout))
    );
    result.timed_out = false;
    result.interrupted = true;
    assert_eq!(outcome(&result).0, "interrupted");
}

#[test]
fn transport_retry_does_not_depend_on_the_message() {
    for (kind, attempts) in [
        (FailureKind::Transport, 2),
        (FailureKind::Internal, 1),
        (FailureKind::Resource, 1),
        (FailureKind::Contract, 1),
    ] {
        let mut class = Class::new(&["acquire"]);
        for node in class.plan["plan"]["nodes"].as_array_mut().unwrap() {
            node["settings"]["retries"] = 1.into();
        }
        let result = class.execute(Provider {
            first_start: Mutex::new(Some(kind)),
            ..Provider::default()
        });
        assert_eq!(result, Ok(RunOutcome::Completed));
        let students = crate::sandbox_repository::on_demand::expedients(&class.run()).unwrap();
        let saved = &students[0].tests["acquire"];
        assert_eq!(saved.len(), attempts, "{kind:?}");
        let reason = if kind == FailureKind::Transport {
            ReasonCode::RetryableTransport
        } else {
            ReasonCode::InfrastructureFailure
        };
        assert_eq!(saved[0].reason_code, Some(reason));
        assert_eq!(saved[attempts - 1].outcome == "completed", attempts == 2);
    }
    // Texts that were once searched for no longer matter.
    assert!(!StepError::from("Connection reset").retryable());
    let lost = ProtocolError::Io(std::io::Error::other("any text"));
    assert!(StepError::from(lost).retryable());
}

#[test]
fn retained_input_recheck_rejects_same_length_corruption_before_staging() {
    let directory = crate::planning::tests::Fixture::new();
    let path = directory.root.join("retained");
    fs::write(&path, b"valid").unwrap();
    let receipt = serde_json::json!({
        "path":path, "bytes":5, "sha256":format!("{:x}", Sha256::digest(b"valid"))
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    verify_retained_delivery(&receipt, deadline).unwrap();
    fs::write(&path, b"wrong").unwrap();
    assert_eq!(
        verify_retained_delivery(&receipt, deadline).unwrap_err(),
        "retained delivery digest mismatch"
    );
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink("/dev/null", &path).unwrap();
    assert!(verify_retained_delivery(&receipt, deadline).is_err());
}

/// A class saved in a real run directory, whose tests only acquire the submission.
struct Class {
    fixture: crate::planning::tests::Fixture,
    writer: Option<crate::sandbox_repository::on_demand::RunWriter>,
    plan: Value,
    events: Arc<Mutex<Vec<String>>>,
}
impl Class {
    /// Freeze a run of five students with the given tests, one second each.
    fn new(tests: &[&str]) -> Self {
        let fixture = crate::planning::tests::Fixture::new();
        let plan = serde_json::to_value(fixture.compile().unwrap()).unwrap();
        let mut node = plan["plan"]["nodes"][0].clone();
        assert_eq!(node["operation"], "delivery/acquire");
        node["settings"]["timeout_seconds"] = 1.into();
        let nodes = tests
            .iter()
            .map(|test| {
                node["id"] = (*test).into();
                node.clone()
            })
            .collect();
        Self::with(fixture, plan, nodes, serde_json::json!({}), &[])
    }
    /// Freeze a run with the given tests and checks.
    ///
    /// `files` are the ones named in the plan, with their content.
    fn with(
        fixture: crate::planning::tests::Fixture,
        mut plan: Value,
        nodes: Vec<Value>,
        checks: Value,
        files: &[(&str, &[u8])],
    ) -> Self {
        use crate::sandbox_repository::on_demand::{STAGED_PLAN, State, test_reserve};
        plan["plan"]["nodes"] = nodes.into();
        plan["plan"]["evaluation"] = serde_json::json!({"checks":checks,"rubrics":{},"grades":{}});
        let mut plan = crate::test_plan::document(plan);
        plan["digest"] = crate::planning::execution_plan_digest(&plan)
            .unwrap()
            .into();
        let mut writer = test_reserve(&fixture.root).unwrap();
        writer.transition(State::Validating, None, None).unwrap();
        for (file, content) in files {
            let staged = writer.path().join(STAGED_PLAN).join(file);
            fs::create_dir_all(staged.parent().unwrap()).unwrap();
            fs::write(staged, content).unwrap();
        }
        writer
            .freeze_value(serde_yaml::to_value(&plan).unwrap())
            .unwrap();
        writer.transition(State::Running, None, None).unwrap();
        Self {
            fixture,
            writer: Some(writer),
            plan,
            events: Default::default(),
        }
    }
    fn run(&self) -> PathBuf {
        self.writer.as_ref().unwrap().path().to_owned()
    }
    fn saved(&self) -> SavedPlan {
        SavedPlan::new(self.plan.clone()).unwrap()
    }
    /// Execute what is pending, saving each result as the local agent does.
    fn execute(&mut self, provider: Provider) -> Result<RunOutcome> {
        let events = self.events.clone();
        self.execute_with(Arc::new(Provider { events, ..provider }))
    }
    /// Do the same with any platform.
    fn execute_with(&mut self, provider: Arc<dyn SandboxProvider>) -> Result<RunOutcome> {
        let runtime = self.fixture.root.clone();
        let run = self.run();
        let socket = runtime.join("agent.sock");
        let _ = fs::remove_file(&socket);
        let listener = UnixListener::bind(socket).unwrap();
        let mut writer = self.writer.take().unwrap();
        let run_id = writer.status().run_id.clone();
        let agent = std::thread::spawn(move || {
            loop {
                let (mut socket, _) = listener.accept().unwrap();
                let mut response = serde_json::json!({"acknowledged":true});
                let mut finished = false;
                match serde_json::from_reader(&mut socket).unwrap() {
                    Command::Node {
                        student,
                        test,
                        progress,
                        ..
                    } => {
                        writer.node(&student, &test, progress).unwrap();
                    }
                    Command::Acquire { .. } => {
                        let path = writer.path().join("runtime/staging/copy");
                        response = serde_json::json!({"available":true, "path":path});
                    }
                    Command::Attempt { attempt, .. } => {
                        writer.commit_attempt(attempt).unwrap();
                    }
                    Command::Ready { .. } => finished = true,
                    _ => panic!("unexpected agent command"),
                }
                serde_json::to_writer(socket, &response).unwrap();
                if finished {
                    return writer;
                }
            }
        });
        let history = crate::recovery::history(&run).unwrap();
        let run = Run {
            plan: self.saved().plan,
            provider,
            configuration: configuration(&runtime),
            catalog: self.fixture.catalog().to_owned(),
            active: active(&run, &run_id),
            runtime: runtime.clone(),
            cache: runtime.clone(),
            running: Arc::default(),
        };
        let result = execute(&run, &history, |_| {});
        control::rpc(
            &runtime,
            &Command::Ready {
                run_id,
                endpoint: String::new(),
            },
        )
        .unwrap();
        self.writer = Some(agent.join().unwrap());
        result
    }
    /// Return the outcome of each saved attempt, by student and test.
    fn outcomes(&self) -> Vec<(String, String, String)> {
        crate::sandbox_repository::on_demand::expedients(&self.run())
            .unwrap()
            .into_iter()
            .flat_map(|student| {
                student.tests.into_iter().flat_map(move |(test, attempts)| {
                    let id = student.student_id.clone();
                    attempts
                        .into_iter()
                        .map(move |attempt| (id.clone(), test.clone(), attempt.outcome))
                })
            })
            .collect()
    }
    fn count(&self, event: &str) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|saved| *saved == event)
            .count()
    }
}

/// The engine works with the full path of the copy, but saves it relative to the run.
#[test]
fn acquired_copy_is_saved_without_the_location_of_the_project() {
    let mut class = Class::new(&["acquire"]);
    let result = class.execute(Provider::default());
    assert_eq!(result, Ok(RunOutcome::Completed));
    let output = class.run().join("id-student-01/id-acquire/stdout");
    let summary = fs::read_to_string(output).unwrap();
    assert!(
        summary.contains(r#""path":"runtime/staging/copy""#),
        "{summary}"
    );
    assert!(
        !summary.contains(class.fixture.root.to_str().unwrap()),
        "{summary}"
    );
}

#[test]
fn one_unavailable_guest_completes_the_run_with_one_student_needing_attention() {
    use crate::sandbox_repository::on_demand::State;
    let mut class = Class::new(&["acquire"]);
    let result = class.execute(Provider {
        unavailable: Some("student-02"),
        ..Provider::default()
    });
    assert_eq!(result, Ok(RunOutcome::Completed));

    let (state, error, attention) = control::final_state(result, &class.run());
    assert_eq!((state, error), (State::Completed, None));
    let attention = attention.unwrap();
    assert_eq!(
        attention.to_string(),
        "1 student needs attention: student-02"
    );
    assert_eq!(attention.items.len(), 1);
    assert_eq!(attention.items[0].test, "acquire");
    assert_eq!(
        attention.items[0].reason_code,
        ReasonCode::InfrastructureFailure
    );
    let outcomes = class.outcomes();
    assert_eq!(outcomes.len(), 5);
    assert_eq!(outcomes.iter().filter(|o| o.2 == "completed").count(), 4);

    let writer = class.writer.as_mut().unwrap();
    writer
        .transition(State::Completed, None, Some(attention.clone()))
        .unwrap();
    let saved = crate::sandbox_repository::on_demand::read_status(writer.path()).unwrap();
    assert_eq!(saved.attention, Some(attention));
}

#[test]
fn baseline_failure_fails_the_run_without_student_results() {
    use crate::sandbox_repository::on_demand::State;
    let mut class = Class::new(&["acquire"]);
    let result = class.execute(Provider {
        prepare_error: Some("mirror unavailable"),
        ..Provider::default()
    });
    let (state, error, attention) = control::final_state(result, &class.run());
    assert_eq!(state, State::Failed);
    assert_eq!(
        error.unwrap(),
        "cannot prepare the platform: mirror unavailable"
    );
    assert_eq!(attention, None);
    assert!(class.outcomes().is_empty());
    assert_eq!(class.count("create"), 0);
}

#[test]
fn baseline_time_is_not_charged_to_the_first_student() {
    let mut class = Class::new(&["acquire"]);
    let result = class.execute(Provider {
        // Longer than the one second allowed for the test.
        prepare_delay: Duration::from_millis(1200),
        ..Provider::default()
    });
    assert_eq!(result, Ok(RunOutcome::Completed));
    assert!(class.outcomes().iter().all(|o| o.2 == "completed"));
    assert_eq!(class.events.lock().unwrap()[0], "prepare");
}

#[test]
fn resumed_student_can_finish_after_a_long_interruption() {
    let mut class = Class::new(&["acquire", "acquire-again"]);
    let started_at = Utc::now() - chrono::Duration::days(7);
    let attempt = serde_json::json!({
        "student":"student-01", "test":"acquire", "number":1, "prerequisites":[],
        "started_at":started_at, "finished_at":started_at, "outcome":"completed",
        "exit_code":0, "stdout":[], "stderr":[], "stdout_truncated":false,
        "stderr_truncated":false, "artifacts":[], "evaluation":null,
        "standalone":false, "signal":null, "process_diagnostic":null,
        "runner_exit_code":null, "runner_signal":null, "child_result":null,
        "reason_code":null
    });
    let writer = class.writer.as_mut().unwrap();
    writer
        .commit_attempt(serde_json::from_value(attempt).unwrap())
        .unwrap();

    assert_eq!(
        class.execute(Provider::default()),
        Ok(RunOutcome::Completed)
    );
    let outcomes = class.outcomes();
    assert_eq!(outcomes.len(), 10, "the finished test is not repeated");
    assert!(outcomes.iter().all(|outcome| outcome.2 == "completed"));
}

#[test]
fn attention_is_the_same_after_recovery() {
    let mut class = Class::new(&["acquire"]);
    let result = class.execute(Provider {
        unavailable: Some("student-02"),
        ..Provider::default()
    });
    let before = control::final_state(result, &class.run()).2.unwrap();
    assert_eq!(before.students, 1);

    // A second engine finds every result saved, so it neither prepares nor starts a guest.
    let result = class.execute(Provider {
        prepare_error: Some("nothing should be prepared"),
        ..Provider::default()
    });
    assert_eq!(result, Ok(RunOutcome::Completed));
    assert_eq!(class.count("prepare"), 1);
    assert_eq!(
        control::final_state(result, &class.run()).2.unwrap(),
        before
    );
}

#[test]
fn retry_executes_only_the_tests_that_it_was_asked_for() {
    let mut class = Class::new(&["acquire", "acquire-again"]);
    assert_eq!(
        class.execute(Provider::default()),
        Ok(RunOutcome::Completed)
    );
    assert_eq!(class.count("create"), 5);
    let now = Utc::now();
    let retries = serde_json::json!({"schema_version":"thot.retries/v1", "retries":[{
        "started_at":now, "run_finished_at":now, "steps":[{
            "student":"student-01", "test":"acquire", "after":1, "reason":{"kind":"requested"}
        }]
    }]});
    let file = class.run().join("retries.yaml");
    fs::write(file, serde_yaml::to_string(&retries).unwrap()).unwrap();

    // The good result is kept when the new attempt gives none.
    let result = class.execute(Provider {
        unavailable: Some("student-01"),
        ..Provider::default()
    });
    assert_eq!(result, Ok(RunOutcome::Completed));
    assert_eq!(class.count("create"), 6);
    let repeated: Vec<_> = class
        .outcomes()
        .into_iter()
        .filter(|outcome| (outcome.0.as_str(), outcome.1.as_str()) == ("student-01", "acquire"))
        .map(|outcome| outcome.2)
        .collect();
    assert_eq!(repeated, ["completed", "platform_error"]);
    assert_eq!(class.outcomes().len(), 11);
    let attention = control::final_state(result, &class.run()).2.unwrap();
    assert_eq!(attention.students, 0);
}
