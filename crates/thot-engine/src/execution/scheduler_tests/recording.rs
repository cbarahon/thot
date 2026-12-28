//! Record what a run does and saves, for every operation and type of failure.
//!
//! Each scenario executes real plans with the real run writer. Only the guest is simulated.
//! The messages sent to the guest, the saved results and the grades are compared with
//! `recorded.txt`, so a change of the internal structure cannot change them unnoticed.
//!
//! When a change of behaviour is intended, write the file again and review the difference:
//! `THOT_RECORD=1 cargo test -p thot-engine recorded_behaviour`.
use super::*;
use crate::sandbox_repository::on_demand::{AcquireRequest, expedients};
use serde_json::json;
use std::fmt::Write as _;
use thot_core::{
    native_test::{OutputFile, OutputManifest},
    run_files::FileReference,
    sandbox_contracts::planning::standalone_contracts,
};

const PROGRAM: &[u8] = b"#!/bin/sh\nexit 0\n";
const SCRIPT: &[u8] = b"#!/bin/bash\necho $(( $1 / $2 ))\n";

/// How the guest answers one test.
#[derive(Clone)]
struct Reply {
    code: Option<i32>,
    signal: Option<i32>,
    status: ExecutionStatus,
    failure: Option<FailureKind>,
    diagnostics: &'static str,
    stdout: Vec<u8>,
    stderr: &'static [u8],
    cut: bool,
    /// Without it, the text travels in the answer.
    captured: bool,
    /// Role, path and content of each file produced.
    files: Vec<(&'static str, &'static str, Vec<u8>)>,
    /// Content sent instead of the announced one.
    tampered: Option<&'static [u8]>,
    /// The VM stops before the answer.
    lost: bool,
    /// The professor cancels the run before the answer.
    cancel: bool,
}
impl Default for Reply {
    fn default() -> Self {
        Self {
            code: Some(0),
            signal: None,
            status: ExecutionStatus::Completed,
            failure: None,
            diagnostics: "",
            stdout: b"output\n".to_vec(),
            stderr: b"",
            cut: false,
            captured: true,
            files: Vec::new(),
            tampered: None,
            lost: false,
            cancel: false,
        }
    }
}
impl Reply {
    fn exits(code: i32) -> Self {
        Self {
            code: Some(code),
            ..Self::default()
        }
    }
    fn prints(text: impl Into<Vec<u8>>) -> Self {
        Self {
            stdout: text.into(),
            ..Self::default()
        }
    }
    fn fails(status: ExecutionStatus, failure: Option<FailureKind>) -> Self {
        Self {
            code: None,
            status,
            failure,
            diagnostics: "what the guest says",
            ..Self::default()
        }
    }
    fn lost() -> Self {
        Self {
            lost: true,
            ..Self::default()
        }
    }
    /// The Bash test program ran a script that ended in this way.
    fn script(code: Option<i32>, signal: Option<i32>) -> Self {
        let child = json!({"schema_version":1,"exit_code":code,"signal":signal});
        Self {
            files: vec![(
                "child_result",
                "child-result.json",
                child.to_string().into_bytes(),
            )],
            ..Self::default()
        }
    }
    fn result(&self, task: &ExecuteTaskRequest) -> ExecuteTaskResult {
        let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
        let text = |bytes: &[u8]| {
            if self.captured {
                String::new()
            } else {
                String::from_utf8(bytes.to_vec()).unwrap()
            }
        };
        let manifest = (!self.files.is_empty()).then(|| {
            let files = self
                .files
                .iter()
                .map(|(role, path, bytes)| OutputFile {
                    role: (*role).into(),
                    path: (*path).into(),
                    size_bytes: bytes.len() as u64,
                    sha256: digest(bytes),
                })
                .collect::<Vec<_>>();
            OutputManifest::from_files(files).unwrap()
        });
        ExecuteTaskResult {
            capture: self.captured.then(|| CaptureReference {
                id: "capture".into(),
                stdout_bytes: self.stdout.len() as u64,
                stderr_bytes: self.stderr.len() as u64,
                stdout_sha256: digest(&self.stdout),
                stderr_sha256: digest(self.stderr),
                stdout_truncated: self.cut,
                stderr_truncated: false,
            }),
            task_id: task.task_id.clone(),
            run_id: task.run_id.clone(),
            student_unit_id: task.student_unit_id.clone(),
            exit_code: self.code,
            signal: self.signal,
            stdout: text(&self.stdout),
            stderr: text(self.stderr),
            diagnostics: self.diagnostics.into(),
            elapsed_ms: 1,
            timed_out: self.status == ExecutionStatus::TimedOut,
            resource_exceeded: self.status == ExecutionStatus::ResourceExceeded,
            platform_error: self.status == ExecutionStatus::PlatformError,
            cancelled: self.status == ExecutionStatus::Cancelled,
            interrupted: self.status == ExecutionStatus::Interrupted,
            status: self.status,
            truncated: self.cut,
            output_manifest: manifest,
            failure: self.failure,
        }
    }
}

type Replies = fn(run: usize, test: &str, call: usize) -> Reply;

/// One recorded case: what is executed, and what goes wrong.
struct Scenario {
    name: &'static str,
    nodes: Vec<Value>,
    checks: Value,
    /// Changes to the compiled plan.
    plan: fn(&mut Value),
    settings: fn(&mut ProviderConfiguration),
    reply: Replies,
    /// Answers given by the local agent instead of downloading.
    acquire: fn(attempt: u32) -> Option<Value>,
    /// Starts of the VM that fail, from the first one.
    failed_starts: Vec<StepError>,
    detach_fails: bool,
    /// Number of times that the engine starts.
    runs: usize,
}
fn scenario(name: &'static str, nodes: Vec<Value>) -> Scenario {
    let checks = nodes
        .iter()
        .filter(|node| !node["operation"].as_str().unwrap().starts_with("delivery/"))
        .map(|node| {
            let id = node["id"].as_str().unwrap().to_owned();
            let check = json!({"tests":[id],"predicate":{"exit_code":{"equals":0}}});
            (format!("{id}-zero"), check)
        })
        .collect::<serde_json::Map<_, _>>();
    Scenario {
        name,
        nodes,
        checks: checks.into(),
        plan: |_| {},
        settings: |_| {},
        reply: |_, _, _| Reply::default(),
        acquire: |_| None,
        failed_starts: Vec::new(),
        detach_fails: false,
        runs: 1,
    }
}

fn node(id: &str, operation: &str, requires: Value, parameters: Value) -> Value {
    json!({
        "id":id, "operation":operation, "requires":requires, "parameters":parameters,
        "settings":{"timeout_seconds":5,"retries":1,"stdout_bytes":64,"stderr_bytes":64},
        "origins":{}
    })
}
fn acquire() -> Value {
    node(
        "acquire",
        "delivery/acquire",
        json!([]),
        json!({"delivery":{"delivery_id":"script"}}),
    )
}
fn transfer() -> Value {
    node(
        "transfer",
        "delivery/transfer",
        json!([{"delivery":"script"}]),
        json!({"delivery":{"delivery_id":"script"}}),
    )
}
fn release() -> Value {
    node(
        "release",
        "delivery/release",
        json!([{"delivery":"script"}]),
        json!({"delivery":{"delivery_id":"script"}}),
    )
}
fn bash(id: &str) -> Value {
    node(
        id,
        "bash/run",
        json!([{"delivery":"script"}]),
        json!({"script":{"file_delivery":"script"},"args":{"text":["12","3"]}}),
    )
}
fn external(id: &str, requires: Value) -> Value {
    node(id, "extern/probe", requires, json!({}))
}
fn fixture_test(requires: Value) -> Value {
    node(
        "files",
        "test/output_fixture",
        requires,
        json!({"size_bytes":{"integer":3}}),
    )
}
fn import() -> Value {
    node(
        "import",
        "libvirt/import_ova",
        json!([{"delivery":"script"}]),
        json!({"ova":{"file_delivery":"script"},"name":{"text":["exam"]}}),
    )
}
fn imported(digest: char) -> Reply {
    Reply::prints(
        json!({"summary":{"ova_sha256":digest.to_string().repeat(64),
            "disks":[{"disk_id":"disk-0","capacity_bytes":1024}]}})
        .to_string(),
    )
}
fn wide(mut node: Value) -> Value {
    node["settings"]["stdout_bytes"] = 4096.into();
    node
}

/// Interfaces of the test programs before they had their own command line.
fn without_command_line(plan: &mut Value) {
    let bash = plan["plan"]["operations"]["bash/run"]
        .as_object_mut()
        .unwrap();
    bash.remove("interface");
    bash.insert("output_specs".into(), json!([]));
    bash.insert("capability".into(), "module.native-args-context/v1".into());
}
fn directory(plan: &mut Value) {
    plan["plan"]["deliveries"]["script"]["kind"] = "directory".into();
    plan["plan"]["students"][0]["assignments"]["script"]["locator"] = "file:student-01".into();
}
fn unavailable(outcome: &str, retryable: bool) -> Option<Value> {
    Some(json!({
        "available":false,"outcome":outcome,"reason":"why it is not available","retryable":retryable
    }))
}

fn scenarios() -> Vec<Scenario> {
    use ExecutionStatus as Status;
    let probe = || vec![external("probe", json!([]))];
    let dependent = |first: Value| {
        let id = first["id"].clone();
        vec![first, external("next", json!([{"test":id}]))]
    };
    let one = |name, reply| Scenario {
        reply,
        ..scenario(name, dependent(external("probe", json!([]))))
    };
    let bash_class = |name, reply| Scenario {
        reply,
        ..scenario(name, vec![acquire(), transfer(), bash("divide")])
    };
    let old_bash = |name, reply| Scenario {
        plan: without_command_line,
        ..bash_class(name, reply)
    };
    let delivery = |name, acquire_answer| Scenario {
        reply: |_, _, _| Reply::script(Some(0), None),
        acquire: acquire_answer,
        ..scenario(name, vec![acquire(), transfer(), bash("divide"), release()])
    };
    let starts = |name, errors: Vec<StepError>| Scenario {
        failed_starts: errors,
        ..scenario(name, probe())
    };
    vec![
        // Deliveries.
        Scenario {
            reply: |_, _, _| Reply::script(Some(0), None),
            ..scenario(
                "submission is acquired, transferred, used twice and released",
                vec![
                    acquire(),
                    transfer(),
                    bash("divide"),
                    bash("again"),
                    release(),
                ],
            )
        },
        delivery("submission is missing", |_| unavailable("missing", false)),
        delivery("submission source fails once", |attempt| {
            (attempt == 1)
                .then(|| unavailable("platform_error", true))
                .flatten()
        }),
        delivery("submission source is always inaccessible", |_| {
            unavailable("inaccessible", true)
        }),
        delivery("submission is refused", |_| unavailable("invalid", false)),
        Scenario {
            plan: |plan| plan["plan"]["students"][0]["assignments"] = json!({}),
            ..scenario("student without an assignment", vec![acquire(), transfer()])
        },
        Scenario {
            detach_fails: true,
            ..scenario("release without a clean detach", vec![acquire(), release()])
        },
        Scenario {
            plan: directory,
            ..scenario(
                "folder is transferred",
                vec![acquire(), transfer(), release()],
            )
        },
        Scenario {
            settings: |configuration| {
                configuration.input_mode = "share".into();
                configuration.allow_sharing = true;
            },
            reply: |_, _, _| Reply::script(Some(0), None),
            ..scenario(
                "submission is shared",
                vec![acquire(), bash("divide"), release()],
            )
        },
        // Bash scripts of the student.
        bash_class("script fails", |_, _, _| Reply::script(Some(7), None)),
        bash_class("script is stopped by a signal", |_, _, _| {
            Reply::script(None, Some(11))
        }),
        bash_class("script takes too long", |_, _, _| {
            Reply::fails(ExecutionStatus::TimedOut, None)
        }),
        bash_class("script result is not saved", |_, _, _| Reply::default()),
        bash_class("script result is not valid", |_, _, _| Reply {
            files: vec![("child_result", "child-result.json", b"{}".to_vec())],
            ..Reply::default()
        }),
        bash_class("guest is lost during a script", |_, _, call| {
            if call == 0 {
                Reply::lost()
            } else {
                Reply::script(Some(0), None)
            }
        }),
        // Bash without its own command line.
        old_bash("old script test completes", |_, _, _| Reply::default()),
        old_bash("old script test fails", |_, _, _| Reply {
            code: Some(9),
            stderr: b"error\n",
            cut: true,
            ..Reply::default()
        }),
        old_bash("old script test takes too long", |_, _, _| {
            Reply::fails(ExecutionStatus::TimedOut, None)
        }),
        old_bash("old script test has a guest failure", |_, _, _| Reply {
            captured: false,
            ..Reply::fails(ExecutionStatus::PlatformError, None)
        }),
        old_bash("old script test loses the connection", |_, _, _| Reply {
            captured: false,
            ..Reply::fails(ExecutionStatus::PlatformError, Some(FailureKind::Transport))
        }),
        old_bash("old script test has no output", |_, _, _| Reply {
            captured: false,
            ..Reply::default()
        }),
        old_bash("old script test sends too much output", |_, _, _| {
            Reply::prints(vec![b'a'; 65])
        }),
        // Tests of the project and tests included with Thot.
        one("test completes", |_, _, _| Reply::default()),
        one("test fails", |_, _, _| Reply {
            stderr: b"error\n",
            ..Reply::exits(3)
        }),
        one("test takes too long", |_, _, _| {
            Reply::fails(ExecutionStatus::TimedOut, None)
        }),
        one("test is stopped by a signal", |_, _, _| Reply {
            code: None,
            signal: Some(9),
            ..Reply::default()
        }),
        one("test says that it crashed", |_, _, _| Reply::exits(115)),
        one("test says that a program is missing", |_, _, _| {
            Reply::exits(101)
        }),
        one("test has no exit code", |_, _, _| Reply {
            code: None,
            ..Reply::default()
        }),
        one("test output is cut", |_, _, _| Reply {
            cut: true,
            ..Reply::default()
        }),
        one("test sends too much output", |_, _, _| {
            Reply::prints(vec![b'a'; 65])
        }),
        one("test has no output", |_, _, _| Reply {
            captured: false,
            ..Reply::default()
        }),
        one("guest has no resources", |_, _, _| {
            Reply::fails(
                ExecutionStatus::ResourceExceeded,
                Some(FailureKind::Resource),
            )
        }),
        one("guest failure is not repeated", |_, _, _| {
            Reply::fails(ExecutionStatus::PlatformError, Some(FailureKind::Internal))
        }),
        one("guest failure is repeated", |_, _, _| {
            Reply::fails(ExecutionStatus::PlatformError, Some(FailureKind::Transport))
        }),
        one("guest cancels the test", |_, _, _| {
            Reply::fails(ExecutionStatus::Cancelled, None)
        }),
        one("guest interrupts the test", |_, _, _| {
            Reply::fails(ExecutionStatus::Interrupted, None)
        }),
        one("guest is lost once", |_, _, call| {
            if call == 0 {
                Reply::lost()
            } else {
                Reply::default()
            }
        }),
        one("guest is lost twice", |_, _, _| Reply::lost()),
        one("professor cancels during a test", |_, _, _| Reply {
            cancel: true,
            ..Reply::lost()
        }),
        Scenario {
            reply: |_, _, _| Reply::exits(6),
            ..scenario(
                "included test reports its own time limit",
                vec![fixture_test(json!([]))],
            )
        },
        // Files produced by a test.
        Scenario {
            reply: |_, _, _| Reply {
                files: vec![("fixture", "fixture.bin", b"abc".to_vec())],
                ..Reply::default()
            },
            ..scenario("test produces a file", vec![fixture_test(json!([]))])
        },
        scenario("test omits its file", vec![fixture_test(json!([]))]),
        Scenario {
            reply: |_, _, _| Reply {
                files: vec![("other", "other.bin", b"abc".to_vec())],
                ..Reply::default()
            },
            ..scenario("test produces another file", vec![fixture_test(json!([]))])
        },
        Scenario {
            reply: |_, _, _| Reply {
                files: vec![("fixture", "fixture.bin", b"abc".to_vec())],
                tampered: Some(b"xyz"),
                ..Reply::default()
            },
            ..scenario("file changes on its way", vec![fixture_test(json!([]))])
        },
        // Start of the VM.
        starts(
            "VM does not start once",
            vec![StepError::new(FailureKind::Transport, "no answer")],
        ),
        starts(
            "VM never starts",
            vec![StepError::new(FailureKind::Transport, "no answer"); 2],
        ),
        starts(
            "VM is refused",
            vec![StepError::new(FailureKind::Internal, "no space")],
        ),
        starts(
            "VM takes too long to start",
            vec![StepError::new(FailureKind::Timeout, "too slow")],
        ),
        // Values and results of earlier tests.
        Scenario {
            reply: |_, test, _| match test {
                "source" => Reply {
                    code: Some(4),
                    ..Reply::prints("id=007 id=008")
                },
                _ => Reply::default(),
            },
            ..scenario(
                "values of an earlier test are passed",
                vec![
                    external("source", json!([])),
                    node(
                        "next",
                        "extern/probe",
                        json!([]),
                        json!({
                            "value":{"from_result":{"test":"source","field":"$.stdout","regex":"id=([0-9]+)","group":1}},
                            "other":{"from_result":{"test":"source","field":"$.stdout","jsonpath":"$.none"}}
                        }),
                    ),
                ],
            )
        },
        Scenario {
            reply: |_, test, _| match test {
                "source" => Reply::exits(101),
                _ => Reply::default(),
            },
            ..scenario(
                "value is lost with its test",
                vec![
                    external("source", json!([])),
                    node(
                        "next",
                        "extern/probe",
                        json!([]),
                        json!({
                            "value":{"from_result":{"test":"source","field":"$.stdout","jsonpath":"$.id"}}
                        }),
                    ),
                ],
            )
        },
        Scenario {
            reply: |_, test, _| {
                if test == "source" {
                    Reply::exits(5)
                } else {
                    Reply::default()
                }
            },
            ..scenario(
                "results of earlier tests are collected",
                vec![
                    external("source", json!([])),
                    node(
                        "collect",
                        "stats/regex_extract",
                        json!([{"test":"source"}]),
                        json!({
                            "tests":{"text":["source"]},"property":{"text":["stdout"]},"regex":{"text":["o.t"]}
                        }),
                    ),
                ],
            )
        },
        scenario(
            "results of a test that is not required",
            vec![
                external("source", json!([])),
                node(
                    "collect",
                    "aggr/select",
                    json!([]),
                    json!({"tests":{"text":["source"]}}),
                ),
            ],
        ),
        // Data of the student.
        Scenario {
            plan: |plan| {
                plan["plan"]["students"][0]["properties"] = json!({"site":"https://example.org"})
            },
            ..scenario(
                "student data and private keys are passed",
                vec![node(
                    "order",
                    "rest/request",
                    json!([]),
                    json!({
                        "base_url":{"student_property":"site"},"path":{"text":["/orders"]},
                        "session":{"text":["shop"]},"idempotency_key":{"text":["order"]},
                        "method":{"student_property":"verb"}
                    }),
                )],
            )
        },
        scenario(
            "student data is missing",
            dependent(node(
                "probe",
                "extern/probe",
                json!([]),
                json!({
                    "needed":{"student_property":"site"}
                }),
            )),
        ),
        // Recovery.
        Scenario {
            runs: 2,
            reply: |run, test, _| match (run, test) {
                (0, "second") => Reply {
                    cancel: true,
                    ..Reply::lost()
                },
                _ => Reply::default(),
            },
            ..scenario(
                "run continues after it was stopped",
                vec![
                    acquire(),
                    external("first", json!([])),
                    external("second", json!([{"test":"first"}])),
                    release(),
                ],
            )
        },
        Scenario {
            runs: 2,
            reply: |run, test, _| match (run, test) {
                (0, "inspect") => Reply {
                    cancel: true,
                    ..Reply::lost()
                },
                (_, "import") => imported('a'),
                _ => Reply::default(),
            },
            ..scenario("imported VM is the same after a stop", import_class())
        },
        Scenario {
            runs: 2,
            reply: |run, test, _| match (run, test) {
                (0, "inspect") => Reply {
                    cancel: true,
                    ..Reply::lost()
                },
                (0, "import") => imported('a'),
                (_, "import") => imported('b'),
                _ => Reply::default(),
            },
            ..scenario("imported VM is different after a stop", import_class())
        },
        // Two students share nothing.
        Scenario {
            plan: |plan| {
                let mut other = plan["plan"]["students"][0].clone();
                other["student_id"] = "student-02".into();
                other["assignments"]["script"]["locator"] = "file:student-02/divide.sh".into();
                plan["plan"]["students"].as_array_mut().unwrap().push(other);
            },
            reply: |_, _, _| Reply::script(Some(0), None),
            ..scenario("two students", vec![acquire(), bash("divide"), release()])
        },
        Scenario {
            settings: |configuration| configuration.cpus = 4,
            plan: |plan| plan["plan"]["nodes"][0]["settings"]["timeout_seconds"] = 90.into(),
            reply: |_, _, _| Reply::fails(Status::Unsupported, None),
            ..scenario("test limits are sent to the guest", probe())
        },
    ]
}
fn import_class() -> Vec<Value> {
    vec![
        acquire(),
        wide(import()),
        node(
            "inspect",
            "ova/inspect_disks",
            json!([{"test":"import"}]),
            json!({"imported_vm":{"text":["exam"]}}),
        ),
        node(
            "destroy",
            "libvirt/destroy_vm",
            json!([{"test":"import"}]),
            json!({"name":{"text":["exam"]}}),
        ),
    ]
}

/// Lines that describe a scenario, without the values that change each time.
#[derive(Clone)]
struct Log {
    lines: Arc<Mutex<Vec<String>>>,
    root: String,
}
impl Log {
    fn add(&self, line: impl AsRef<str>) {
        let variable = regex::Regex::new(concat!(
            r"(?P<run>run_\d{8}_\d{6}_\d{3})",
            r"|(?P<time>\d{4}-\d\d-\d\dT[\d:.]+(Z|\+00:00))",
            r#"|(?P<output>(attempts/|"output_id":")[0-9a-f]{64})"#,
            r"|(?P<transfer>[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12})",
        ))
        .unwrap();
        let line = line.as_ref().replace(&self.root, "PROJECT");
        let build = concat!("\"version\":\"", env!("CARGO_PKG_VERSION"), "\"");
        let line = line.replace(build, "\"version\":\"BUILD\"");
        let line = variable.replace_all(&line, |found: &regex::Captures| {
            if found.name("run").is_some() {
                "RUN"
            } else if found.name("time").is_some() {
                "TIME"
            } else if found.name("output").is_some() {
                "OUTPUT"
            } else {
                "TRANSFER"
            }
        });
        self.lines.lock().unwrap().push(line.into_owned());
    }
}

struct RecordedProvider {
    log: Log,
    running: Arc<Running>,
    reply: Replies,
    run: usize,
    calls: Arc<Mutex<BTreeMap<String, usize>>>,
    failed_starts: Mutex<Vec<StepError>>,
    detach_fails: bool,
}
struct RecordedGuest {
    log: Log,
    socket: File,
    peer: Option<std::thread::JoinHandle<()>>,
    detach_fails: bool,
}
impl SandboxProvider for RecordedProvider {
    fn preflight(&self, _: &ProviderConfiguration, _: &Path) -> Result<()> {
        Ok(())
    }
    fn prepare(
        &self,
        _: &ProviderConfiguration,
        _: &Path,
        context: &PreparationContext,
        _: &mut dyn Ownership,
    ) -> Result<Baseline> {
        self.log.add(format!(
            "prepare {} {} {}",
            context.run_id, context.project_id, context.platform_id
        ));
        Ok(baseline())
    }
    fn create_student(
        &self,
        configuration: &ProviderConfiguration,
        _: &Baseline,
        request: &StudentEnvironment,
        _: &mut dyn Ownership,
    ) -> StepResult<Box<dyn Guest>> {
        self.log.add(format!(
            "start {} {} {} {} {}s {}",
            request.student_id,
            request.run_id,
            request.project_id,
            request.platform_id,
            configuration.guest_boot_timeout_seconds,
            request.runtime.display()
        ));
        if let Some(error) = self.failed_starts.lock().unwrap().pop() {
            return Err(error);
        }
        let (socket, peer) = UnixStream::pair().unwrap();
        let guest = Peer {
            log: self.log.clone(),
            running: self.running.clone(),
            reply: self.reply,
            run: self.run,
            calls: self.calls.clone(),
            student: request.student_id.clone(),
            run_id: request.run_id.clone(),
            last: Reply::default(),
        };
        Ok(Box::new(RecordedGuest {
            log: self.log.clone(),
            socket: File::from(std::os::fd::OwnedFd::from(socket)),
            peer: Some(std::thread::spawn(move || guest.serve(peer))),
            detach_fails: self.detach_fails,
        }))
    }
}
fn baseline() -> Baseline {
    Baseline::new("baseline".into(), ())
}
impl Guest for RecordedGuest {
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
        self.log.add(format!(
            "offer {} with {} programs",
            serde_json::to_string(&offer).unwrap(),
            blobs.len()
        ));
        Ok(())
    }
    fn publish_input(&mut self, input: &VerifiedInput, _: Instant) -> StepResult<GuestInput> {
        self.log.add(format!("publish {input:?}"));
        Ok(GuestInput {
            path: Path::new("/shared").join(&input.delivery_id),
            sha256: input.sha256.clone(),
        })
    }
    fn detach_inputs(&mut self, _: Instant) -> Result<()> {
        self.log.add("detach");
        if self.detach_fails {
            return Err("Broken pipe".into());
        }
        Ok(())
    }
    fn close(&mut self, _: &mut dyn Ownership) -> Result<()> {
        unsafe { libc::shutdown(self.socket.as_raw_fd(), libc::SHUT_RDWR) };
        if let Some(peer) = self.peer.take() {
            peer.join().unwrap();
        }
        self.log.add("close");
        Ok(())
    }
}

/// The program that answers inside the simulated VM.
struct Peer {
    log: Log,
    running: Arc<Running>,
    reply: Replies,
    run: usize,
    calls: Arc<Mutex<BTreeMap<String, usize>>>,
    student: String,
    run_id: String,
    last: Reply,
}
impl Peer {
    fn serve(mut self, mut socket: UnixStream) {
        while let Ok(request) = read_frame::<_, AgentRequest>(&mut socket) {
            self.log.add(format!("to guest {}", shown(&request)));
            let Some(answer) = self.answer(request) else {
                return;
            };
            write_frame(&mut socket, &answer).unwrap();
        }
    }
    fn answer(&mut self, request: AgentRequest) -> Option<AgentResponse> {
        Some(match request {
            AgentRequest::AcquireDelivery {
                task_id,
                delivery,
                source,
            } => AgentResponse::AcquisitionRequested {
                task_id,
                run_id: self.run_id.clone(),
                student_id: self.student.clone(),
                delivery,
                source,
            },
            AgentRequest::StageFileChunk(chunk) => {
                AgentResponse::StageFileChunkResult(StageFileChunkResult {
                    task_id: chunk.task_id,
                    complete: chunk.final_chunk,
                    sha256: chunk.final_chunk.then_some(chunk.expected_sha256),
                })
            }
            AgentRequest::ExtractDirectoryInput(request) => AgentResponse::DirectoryInputStaged {
                path: request.target_path,
                sha256: request.expected_sha256,
            },
            AgentRequest::ExecuteTaskWithProgress(task) => {
                let mut calls = self.calls.lock().unwrap();
                let call = calls.entry(task.task_id.clone()).or_default();
                self.last = (self.reply)(self.run, &task.task_id, *call);
                *call += 1;
                if self.last.cancel {
                    self.running.cancel.store(true, Ordering::SeqCst);
                }
                if self.last.lost {
                    return None;
                }
                AgentResponse::ExecuteTaskResult(self.last.result(&task))
            }
            AgentRequest::ReadCapture { stderr, offset, .. } => {
                assert_eq!(offset, 0);
                AgentResponse::CaptureChunk {
                    bytes: if stderr {
                        self.last.stderr.to_vec()
                    } else {
                        self.last.stdout.clone()
                    },
                    complete: true,
                }
            }
            AgentRequest::ReadOutput {
                output_id,
                path,
                offset,
                ..
            } => {
                let file = self.last.files.iter().find(|file| file.1 == path).unwrap();
                AgentResponse::OutputChunk {
                    output_id,
                    path,
                    offset,
                    bytes: self.last.tampered.unwrap_or(&file.2).to_vec(),
                    complete: true,
                }
            }
            other => panic!("unexpected request {}", shown(&other)),
        })
    }
}
/// Write a request in one line, with the bytes of a file as text.
fn shown(request: &AgentRequest) -> String {
    let mut value = serde_json::to_value(request).unwrap();
    if let AgentRequest::StageFileChunk(chunk) = request {
        value["StageFileChunk"]["bytes"] = String::from_utf8_lossy(&chunk.bytes)
            .replace('\0', "")
            .into();
    }
    value.to_string()
}

/// Freeze the class of a scenario, whose operations have the contracts of the real tests.
fn frozen_class(scenario: &Scenario) -> Class {
    let fixture = crate::planning::tests::Fixture::new();
    fixture.configure_standalone_bash();
    for student in ["student-01", "student-02"] {
        let folder = fixture.root.join("instances/demo/deliveries").join(student);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("divide.sh"), SCRIPT).unwrap();
    }
    fs::write(fixture.catalog().join("probe"), PROGRAM).unwrap();
    let mut plan =
        serde_json::to_value(fixture.compile_for(&["student-01".into()]).unwrap()).unwrap();
    let file = "files/extern/probe";
    let program = FileReference::new(file.to_owned().try_into().unwrap(), PROGRAM);
    let binary = json!({"package":"probe","build":"1","sha256":program.sha256});
    let outputs = json!({"exit_code":"integer","stdout":"bytes","stderr":"bytes"});
    let text = |required| json!({"kind":"text","cardinality":"one","required":required});
    plan["plan"]["operations"]["extern/probe"] = json!({
        "id":"extern/probe", "implementation":"external", "platform":"kvm-alpine", "abi":1,
        "capability":"module.standalone-cli/v1", "interface":"single_v1", "binary":binary,
        "parameters":{"value":text(false),"other":text(false),"needed":text(true)},
        "outputs":outputs, "output_specs":[], "risks":[], "project_executable":program,
    });
    for (id, contract) in standalone_contracts().unwrap() {
        if id == "bash/run" {
            continue;
        }
        plan["plan"]["operations"][&id] = json!({
            "id":id, "implementation":"native", "platform":"kvm-alpine", "abi":1,
            "capability":contract.capability, "interface":contract.interface, "binary":binary,
            "parameters":contract.parameters, "outputs":outputs,
            "output_specs":contract.output_specs, "risks":contract.risks, "flags":contract.flags,
        });
    }
    let used: BTreeSet<_> = scenario
        .nodes
        .iter()
        .map(|node| node["operation"].as_str().unwrap().to_owned())
        .collect();
    plan["plan"]["operations"]
        .as_object_mut()
        .unwrap()
        .retain(|id, _| used.contains(id));
    plan["plan"]["nodes"] = scenario.nodes.clone().into();
    (scenario.plan)(&mut plan);
    let nodes = plan["plan"]["nodes"].as_array().unwrap().clone();
    let files: &[(&str, &[u8])] = if used.contains("extern/probe") {
        &[(file, PROGRAM)]
    } else {
        &[]
    };
    Class::with(fixture, plan, nodes, scenario.checks.clone(), files)
}

/// Save the results as the local agent does, and write down what it is asked.
fn local_agent(
    listener: UnixListener,
    mut writer: crate::sandbox_repository::on_demand::RunWriter,
    log: Log,
    acquire: fn(u32) -> Option<Value>,
) -> crate::sandbox_repository::on_demand::RunWriter {
    loop {
        let (mut socket, _) = listener.accept().unwrap();
        let mut answer = json!({"acknowledged":true});
        let mut finished = false;
        let result: Result<()> = match serde_json::from_reader(&mut socket).unwrap() {
            Command::Node {
                student,
                test,
                progress,
                ..
            } => {
                log.add(format!(
                    "attempt {} of {test} for {student}{}",
                    progress.attempt,
                    progress
                        .reason
                        .as_ref()
                        .map(|reason| format!(", not executed: {reason}"))
                        .unwrap_or_default()
                ));
                writer.node(&student, &test, progress).map(|_| ())
            }
            Command::Acquire {
                student,
                test,
                delivery,
                source,
                attempt,
                timeout_ms,
                ..
            } => {
                log.add(format!("download {delivery} of {student} from {source}"));
                let request = AcquireRequest {
                    student: &student,
                    test: &test,
                    delivery: &delivery,
                    source: &source,
                    attempt,
                    timeout_ms,
                    cancel: Arc::default(),
                };
                acquire(attempt)
                    .map_or_else(|| writer.acquire(&request), Ok)
                    .map(|found| answer = found)
            }
            Command::Release {
                student,
                test,
                delivery,
                attempt,
                acquisition_attempt,
                ..
            } => {
                log.add(format!(
                    "release {delivery} of {student}, download {acquisition_attempt}"
                ));
                writer
                    .release(&student, &test, &delivery, attempt, acquisition_attempt)
                    .map(|_| ())
            }
            Command::Attempt { attempt, .. } => writer.commit_attempt(attempt).map(|_| ()),
            Command::Ready { .. } => {
                finished = true;
                Ok(())
            }
            _ => panic!("unexpected agent command"),
        };
        if let Err(error) = result {
            log.add(format!("refused: {error}"));
            answer = json!({"error":error});
        }
        serde_json::to_writer(socket, &answer).unwrap();
        if finished {
            return writer;
        }
    }
}

fn record(scenario: Scenario) -> String {
    let mut class = frozen_class(&scenario);
    let root = class.fixture.root.clone();
    let log = Log {
        lines: Arc::default(),
        root: root.to_str().unwrap().into(),
    };
    let mut configuration = configuration(&root);
    (scenario.settings)(&mut configuration);
    let run = class.run();
    let calls = Arc::new(Mutex::new(BTreeMap::new()));
    let mut failed_starts = scenario.failed_starts;
    failed_starts.reverse();
    let mut outcome = Ok(RunOutcome::Completed);
    for number in 0..scenario.runs {
        let socket = root.join("agent.sock");
        let _ = fs::remove_file(&socket);
        let listener = UnixListener::bind(socket).unwrap();
        let writer = class.writer.take().unwrap();
        let run_id = writer.status().run_id.clone();
        let agent = {
            let (log, acquire) = (log.clone(), scenario.acquire);
            std::thread::spawn(move || local_agent(listener, writer, log, acquire))
        };
        let running = Arc::new(Running::default());
        let provider = Arc::new(RecordedProvider {
            log: log.clone(),
            running: running.clone(),
            reply: scenario.reply,
            run: number,
            calls: calls.clone(),
            failed_starts: Mutex::new(std::mem::take(&mut failed_starts)),
            detach_fails: scenario.detach_fails,
        });
        let history = crate::recovery::history(&run).unwrap();
        let run = Run {
            plan: class.saved().plan,
            provider,
            configuration: configuration.clone(),
            catalog: class.fixture.catalog().to_owned(),
            active: active(&run, &run_id),
            runtime: root.clone(),
            cache: root.clone(),
            running,
        };
        outcome = execute(&run, &history, |_| {});
        log.add(format!("engine ended: {outcome:?}"));
        let endpoint = String::new();
        control::rpc(&root, &Command::Ready { run_id, endpoint }).unwrap();
        class.writer = Some(agent.join().unwrap());
    }
    describe_results(&class, &log, outcome);
    let lines = log.lines.lock().unwrap().join("\n");
    fs::remove_dir_all(root).unwrap();
    format!("## {}\n{lines}\n", scenario.name)
}

/// Add what a professor finds after the run.
fn describe_results(class: &Class, log: &Log, outcome: Result<RunOutcome>) {
    let run = class.run();
    for student in expedients(&run).unwrap() {
        let id = &student.student_id;
        for (test, attempts) in &student.tests {
            for attempt in attempts {
                let streams = [&attempt.stdout, &attempt.stderr]
                    .into_iter()
                    .chain(attempt.artifacts.iter().map(|artifact| &artifact.stream))
                    .map(|stream| {
                        let bytes = fs::read(run.join(&stream.path)).unwrap();
                        String::from_utf8_lossy(&bytes).replace('\0', "")
                    })
                    .collect::<Vec<_>>();
                log.add(format!(
                    "saved {id} {test} {} {streams:?}",
                    serde_json::to_string(attempt).unwrap()
                ));
            }
        }
        log.add(format!(
            "deliveries of {id} {}",
            serde_json::to_string(&student.availability).unwrap()
        ));
        let file: Value =
            serde_yaml::from_slice(&fs::read(run.join(format!("{id}.yaml"))).unwrap()).unwrap();
        for test in file["tests"].as_array().into_iter().flatten() {
            log.add(format!("file of {id} {test}"));
        }
    }
    for student in crate::grading::evaluate_run(&run).unwrap() {
        let mut line = format!("grade of {}", student.student_id);
        for (check, result) in student.checks {
            write!(line, " {check}={:?} {:?}", result.value, result.state).unwrap();
        }
        log.add(line);
    }
    let (state, error, attention) = control::final_state(outcome, &run);
    log.add(format!(
        "ended {state:?} {error:?} {}",
        serde_json::to_string(&attention).unwrap()
    ));
}

#[test]
fn recorded_behaviour_does_not_change() {
    let scenarios = scenarios();
    let names: BTreeSet<_> = scenarios.iter().map(|scenario| scenario.name).collect();
    assert_eq!(names.len(), scenarios.len(), "two scenarios have one name");
    // The scenarios wait for files and sockets, so several can run at the same time.
    let pending = Mutex::new(scenarios.into_iter().enumerate());
    let texts = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                loop {
                    let next = pending.lock().unwrap().next();
                    let Some((index, scenario)) = next else {
                        return;
                    };
                    let text = record(scenario);
                    texts.lock().unwrap().insert(index, text);
                }
            });
        }
    });
    let actual = texts
        .into_inner()
        .unwrap()
        .into_values()
        .collect::<Vec<_>>()
        .join("\n");
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/execution/scheduler_tests/recorded.txt");
    if std::env::var_os("THOT_RECORD").is_some() {
        fs::write(&file, &actual).unwrap();
        return;
    }
    let expected = fs::read_to_string(&file).unwrap();
    let mut heading = "";
    for (number, (found, saved)) in actual.lines().zip(expected.lines()).enumerate() {
        if saved.starts_with("## ") {
            heading = saved;
        }
        assert_eq!(
            found,
            saved,
            "line {} of recorded.txt, {heading}",
            number + 1
        );
    }
    assert_eq!(actual.lines().count(), expected.lines().count());
}
