//! Sequential execution of a frozen on-demand plan.
//! Author: Carlos; created 2026-12-12; last edited by Codex on 2026-12-16.
use crate::{
    control::{self, Active, AgentOwnership, Command},
    grading::saved_text,
    sandbox_repository::on_demand::{
        ArtifactCommit, AttemptCommit, Expedient, NodeProgress, Stream,
    },
    sandbox_requirements::infrastructure_outcome,
};
use chrono::Utc;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek},
    os::fd::AsRawFd,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use thot_core::run_files::{FileReference, ReasonCode, legacy_reason_code};
use thot_core::{
    native_test::{
        AttemptKey, CHILD_RESULT_ROLE, CaptureOptions, ChildResult, RESERVED_EXIT_CODES,
        TestRequest, standalone_exit_meaning,
    },
    sandbox_contracts::{PlatformCapability, provider::*},
    sandbox_protocol::*,
};
type Result<T> = std::result::Result<T, String>;
pub struct Running {
    pub cancel: Arc<AtomicBool>,
    pub channel: Arc<Mutex<Option<File>>>,
}
impl Running {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(channel) = self.channel.lock().unwrap().as_ref() {
            unsafe {
                libc::shutdown(channel.as_raw_fd(), libc::SHUT_RDWR);
            }
        }
    }
}
/// How a run ended when the class could be processed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// Every student was visited. Some may still need attention.
    Completed,
    /// The professor stopped the run.
    Cancelled,
}
#[allow(clippy::too_many_arguments)] // Immutable worker inputs cross the async/blocking boundary together.
/// Execute a frozen run using its selected provider and previously committed history.
///
/// # Parameters
/// - `plan`: immutable frozen plan snapshot.
/// - `provider`: provider registry used for the selected platform lifecycle.
/// - `configuration`: resolved provider configuration from the frozen plan.
/// - `catalog`: folder with the installed programs.
/// - `active`: run identity and repository paths.
/// - `runtime`: private host runtime directory.
/// - `cache`: shared immutable provider cache directory.
/// - `running`: cancellation and execution state shared with the supervisor.
/// - `history`: previously committed student and test results for recovery.
/// - `progress`: callback invoked after each committed unit of work.
///
/// An error means that the class could not be processed. A problem that affects one
/// student is saved in that student's results and the run continues.
pub fn execute(
    plan: Value,
    provider: Arc<dyn SandboxProvider>,
    configuration: ProviderConfiguration,
    catalog: PathBuf,
    active: Active,
    runtime: PathBuf,
    cache: PathBuf,
    running: Arc<Running>,
    history: crate::recovery::History,
    progress: impl Fn(usize),
) -> Result<RunOutcome> {
    let source = &plan["plan"];
    crate::planning::require_dispatchable_interfaces(source)?;
    let transfer_timeout = source["settings"]["runtime"]["transfer_timeout_seconds"]
        .as_u64()
        .ok_or("transfer timeout missing")?;
    let mut completed = history.committed;
    let mut ownership = AgentOwnership {
        runtime: runtime.clone(),
        run_id: active.run_id.clone(),
    };
    if running.cancel.load(Ordering::SeqCst) {
        return Ok(RunOutcome::Cancelled);
    }
    // Prepared before the first student, so that no test pays for this time.
    let baseline = if needs_guest(source, &history)? {
        let prepared = provider.prepare(
            &configuration,
            &cache,
            &PreparationContext {
                run_id: active.run_id.clone(),
                project_id: source["project_id"].as_str().unwrap_or_default().into(),
                platform_id: source["platform_id"].as_str().unwrap_or_default().into(),
                run_runtime: active.run.join("runtime"),
                cancel: running.cancel.clone(),
            },
            &mut ownership,
        );
        if running.cancel.load(Ordering::SeqCst) {
            return Ok(RunOutcome::Cancelled);
        }
        Some(prepared.map_err(|error| format!("cannot prepare the platform: {error}"))?)
    } else {
        None
    };
    for student in source["students"]
        .as_array()
        .ok_or("frozen students missing")?
    {
        if running.cancel.load(Ordering::SeqCst) {
            return Ok(RunOutcome::Cancelled);
        }
        let id = student["student_id"].as_str().ok_or("student ID missing")?;
        let previous = history.students.get(id);
        let mut prior_observations = committed_observations(&active.run, previous)?;
        let resume = previous
            .map(|student| crate::recovery::resume_steps(source, student))
            .transpose()?
            .unwrap_or_else(|| {
                vec![
                    crate::recovery::ResumeStep::Execute;
                    source["nodes"].as_array().map_or(0, Vec::len)
                ]
            });
        let mut guest: Option<Box<dyn Guest>> = None;
        let mut results: BTreeMap<String, bool> = BTreeMap::new();
        // Tests without a result because of the infrastructure.
        let mut lost: BTreeSet<String> = BTreeSet::new();
        let mut available = previous
            .map(|student| crate::recovery::retained(&active.run, student))
            .transpose()?
            .unwrap_or_default();
        let mut transferred: BTreeMap<String, String> = BTreeMap::new();
        let mut modules_ready = false;
        let mut offered_modules = BTreeMap::new();
        let mut rebuild_mismatch = None;
        let student_result: Result<()> = (|| {
            let nodes = source["nodes"].as_array().ok_or("nodes missing")?;
            let import_node_id = nodes
                .iter()
                .find(|node| node["operation"] == "libvirt/import_ova")
                .and_then(|node| node["id"].as_str());
            for (node_index, node) in nodes.iter().enumerate() {
                if running.cancel.load(Ordering::SeqCst) {
                    return Ok(());
                }
                let test = node["id"].as_str().ok_or("node ID missing")?;
                let operation = node["operation"].as_str().ok_or("operation missing")?;
                let prerequisites = node["requires"].as_array().ok_or("prerequisites missing")?;
                let prior =
                    previous.and_then(|student| crate::recovery::latest_attempt(student, test));
                let recovery_blocked = rebuild_mismatch.as_ref().and_then(|error| {
                    import_node_id
                        .is_some_and(|import_id| {
                            operation != "libvirt/destroy_vm"
                                && crate::recovery::depends_on_node(nodes, test, import_id)
                        })
                        .then(|| format!("reconstructed import identity is unverified: {error}"))
                });
                let unverified_import = recovery_blocked.is_some();
                if let Some(prior) = prior
                    && resume.get(node_index) == Some(&crate::recovery::ResumeStep::Reuse)
                    && recovery_blocked.is_none()
                {
                    if crate::grading::reports_infrastructure(prior)
                        || prior.outcome == "blocked"
                            && sources(nodes, node).any(|source| lost.contains(source))
                    {
                        lost.insert(test.into());
                    }
                    results.insert(
                        test.into(),
                        prior.signal.is_none()
                            && crate::sandbox_requirements::successful(
                                &prior.outcome,
                                prior.exit_code,
                            ),
                    );
                    continue;
                }
                let start_attempt = prior.map(|a| a.number + 1).unwrap_or(1);
                // A crash between durable release and the attempt commit leaves
                // only the receipt. Admit it solely to the final release node.
                if operation == "delivery/release"
                    && let Some(delivery) = node["parameters"]["delivery"]["delivery_id"].as_str()
                    && let Some(receipt) =
                        previous.and_then(|student| student.availability.get(delivery))
                    && receipt.available
                    && (receipt.released
                        || receipt.release_error.as_deref() == Some("release_pending"))
                {
                    available.entry(delivery.into()).or_insert_with(
                        || serde_json::json!({"available":true,"attempt":receipt.attempt}),
                    );
                }
                let inputs = student_bindings(
                    &node["parameters"],
                    &source["operations"][operation],
                    student,
                );
                let blocked_reason = recovery_blocked
                    .or_else(|| inputs.as_ref().err().cloned())
                    .or_else(|| {
                        if matches!(
                            operation,
                            "stats/regex_extract"
                                | "stats/yaml_extract"
                                | "aggr/select"
                                | "aggr/join"
                        ) {
                            prerequisite_failure_for_results(
                                prerequisites,
                                &results,
                                &available,
                                &prior_observations,
                            )
                        } else {
                            prerequisite_failure(prerequisites, &results, &available)
                        }
                    })
                    .or_else(|| {
                        value_sources(node)
                            .find(|source| lost.contains(*source))
                            .map(|source| {
                                format!(
                                    "test {source} has no result because of the infrastructure, and this test needs a value from it"
                                )
                            })
                    });
                let blocked = blocked_reason.is_some();
                let retries = node["settings"]["retries"]
                    .as_u64()
                    .ok_or("retry budget missing")? as u32;
                let mut success = false;
                let failures = previous
                    .and_then(|s| s.tests.get(test))
                    .map(|attempts| {
                        attempts
                            .iter()
                            .filter(|attempt| {
                                attempt.reason_code.or_else(|| {
                                    legacy_reason_code(
                                        &attempt.outcome,
                                        attempt.process_diagnostic.as_deref(),
                                    )
                                }) == Some(ReasonCode::RetryableTransport)
                            })
                            .count() as u32
                    })
                    .unwrap_or(0);
                let retries = retries.saturating_sub(failures);
                for attempt in start_attempt..=start_attempt + retries {
                    let started_at = Utc::now();
                    let step_limit = Duration::from_secs(
                        node["settings"]["timeout_seconds"]
                            .as_u64()
                            .ok_or("test timeout missing")?,
                    );
                    // Until the VM is ready, only the VM start limit applies. Then `deadline`
                    // limits each step in turn: the copies, and the test itself.
                    let mut deadline = Instant::now()
                        + Duration::from_secs(configuration.guest_boot_timeout_seconds.into());
                    let mut vm_ready = false;
                    let mut missing_values = Vec::new();
                    control::durable_rpc(
                        &runtime,
                        &Command::Node {
                            run_id: active.run_id.clone(),
                            student: id.into(),
                            test: test.into(),
                            progress: NodeProgress {
                                started_at: Some(started_at),
                                attempt,
                                eligible: !blocked,
                                reason: blocked_reason.clone(),
                            },
                        },
                    )?;
                    let mut observation = Observation {
                        standalone: !source["operations"][operation]["interface"].is_null(),
                        process_diagnostic: blocked_reason.clone(),
                        reason_code: inputs
                            .is_err()
                            .then_some(ReasonCode::StudentInputUnavailable),
                        ..Observation::default()
                    };
                    let mut outcome = if blocked {
                        if inputs.is_err() {
                            "invalid_input".to_owned()
                        } else {
                            "blocked".to_owned()
                        }
                    } else {
                        let action = (|| -> Result<()> {
                            let native_bindings = if matches!(
                                source["operations"][operation]["implementation"].as_str(),
                                Some("native" | "external")
                            ) {
                                let bindings = resolve_result_bindings(
                                    inputs.as_ref().expect("eligible inputs"),
                                    &source["operations"][operation],
                                    &prior_observations,
                                )?;
                                missing_values.clone_from(&bindings.missing);
                                Some(bindings)
                            } else {
                                None
                            };
                            if operation == "delivery/release" {
                                deadline = Instant::now() + step_limit;
                                vm_ready = true;
                                let delivery = node["parameters"]["delivery"]["delivery_id"]
                                    .as_str()
                                    .ok_or("logical delivery missing")?;
                                let acquired =
                                    available.get(delivery).ok_or("delivery unavailable")?;
                                let acquisition_attempt = acquired["attempt"]
                                    .as_u64()
                                    .ok_or("acquisition attempt missing")?
                                    as u32;
                                if let Some(mut final_guest) = guest.take() {
                                    let warning = close_guest_for_release(
                                        final_guest.as_mut(),
                                        deadline,
                                        &mut ownership,
                                    )?;
                                    if let Some(warning) = warning {
                                        observation.stderr = warning.into_bytes();
                                    }
                                }
                                *running.channel.lock().unwrap() = None;
                                if running.cancel.load(Ordering::SeqCst) {
                                    return Err("cancelled".into());
                                }
                                control::durable_rpc(
                                    &runtime,
                                    &Command::Release {
                                        run_id: active.run_id.clone(),
                                        student: id.into(),
                                        test: test.into(),
                                        delivery: delivery.into(),
                                        attempt,
                                        acquisition_attempt,
                                    },
                                )?;
                                available.remove(delivery);
                                return Ok(());
                            }
                            if running.cancel.load(Ordering::SeqCst) {
                                return Err("cancelled".into());
                            }
                            if guest.is_none() {
                                let mut config = configuration.clone();
                                config.guest_boot_timeout_seconds =
                                    config.guest_boot_timeout_seconds.min(remaining(deadline)?);
                                guest = Some(
                                    provider.create_student(
                                        &config,
                                        baseline
                                            .as_ref()
                                            .ok_or("platform baseline was not prepared")?,
                                        &StudentEnvironment {
                                            cancel: running.cancel.clone(),
                                            run_id: active.run_id.clone(),
                                            project_id: source["project_id"]
                                                .as_str()
                                                .unwrap_or_default()
                                                .into(),
                                            platform_id: source["platform_id"]
                                                .as_str()
                                                .unwrap_or_default()
                                                .into(),
                                            student_id: id.into(),
                                            runtime: active.run.join("runtime"),
                                        },
                                        &mut ownership,
                                    )?,
                                );
                                *running.channel.lock().unwrap() = Some(
                                    guest
                                        .as_mut()
                                        .unwrap()
                                        .channel()
                                        .try_clone()
                                        .map_err(|error| error.to_string())?,
                                );
                            }
                            deadline = Instant::now()
                                + if operation.starts_with("delivery/") {
                                    step_limit
                                } else {
                                    preparation_limit(node, transfer_timeout)
                                };
                            vm_ready = true;
                            let session = guest.as_mut().unwrap().as_mut();
                            socket_deadline(session.channel(), remaining(deadline)?)?;
                            match operation {
                                "delivery/acquire" => {
                                    let delivery = node["parameters"]["delivery"]["delivery_id"]
                                        .as_str()
                                        .ok_or("logical delivery missing")?;
                                    let assignment = &student["assignments"][delivery];
                                    if assignment.is_null() {
                                        observation.outcome = Some("missing".into());
                                        return Ok(());
                                    }
                                    let source_id = assignment["source"]
                                        .as_str()
                                        .ok_or("source identity missing")?;
                                    write_frame(
                                        session.channel(),
                                        &AgentRequest::AcquireDelivery {
                                            task_id: format!("{test}-attempt-{attempt}"),
                                            delivery: delivery.into(),
                                            source: source_id.into(),
                                        },
                                    )
                                    .map_err(|error| error.to_string())?;
                                    match read_frame::<_, AgentResponse>(session.channel())
                                        .map_err(|error| error.to_string())?
                                    {
                                        AgentResponse::AcquisitionRequested {
                                            task_id,
                                            run_id,
                                            student_id,
                                            delivery: requested,
                                            source: requested_source,
                                        } if task_id == format!("{test}-attempt-{attempt}")
                                            && run_id == active.run_id
                                            && student_id == id
                                            && requested == delivery
                                            && requested_source == source_id => {}
                                        _ => {
                                            return Err(
                                                "guest acquisition identity mismatch".into()
                                            );
                                        }
                                    }
                                    let mut result = if let Some(retained) =
                                        available.get(delivery).filter(|v| {
                                            v["available"] == true
                                                && previous.is_some_and(|student| {
                                                    student
                                                        .availability
                                                        .get(delivery)
                                                        .is_some_and(|a| a.available)
                                                })
                                        }) {
                                        verify_retained_delivery(retained, deadline)?;
                                        retained.clone()
                                    } else {
                                        control::durable_rpc(
                                            &runtime,
                                            &Command::Acquire {
                                                run_id: active.run_id.clone(),
                                                student: id.into(),
                                                test: test.into(),
                                                delivery: delivery.into(),
                                                source: source_id.into(),
                                                attempt,
                                                timeout_ms: deadline
                                                    .saturating_duration_since(Instant::now())
                                                    .as_millis()
                                                    .max(1)
                                                    as u64,
                                            },
                                        )?
                                    };
                                    if result["available"] == true
                                        && configuration.input_mode == "share"
                                    {
                                        let guest_path = publish_acquired_delivery(
                                            session,
                                            &result,
                                            delivery,
                                            deadline,
                                            transfer_timeout,
                                        )?;
                                        transferred.insert(delivery.into(), guest_path.clone());
                                        result["guest_path"] =
                                            serde_json::Value::String(guest_path);
                                    }
                                    observation.stdout = saved_acquisition(&result, &active.run)?;
                                    observation.exit_code =
                                        Some(if result["available"] == true { 0 } else { 1 });
                                    if result["available"] != true {
                                        observation.outcome = Some(
                                            result["outcome"]
                                                .as_str()
                                                .unwrap_or("platform_error")
                                                .into(),
                                        );
                                        observation.stderr = result["reason"]
                                            .as_str()
                                            .unwrap_or("delivery source is unavailable")
                                            .as_bytes()
                                            .to_vec();
                                    }
                                    if result["reason"] == "acquisition timed out" {
                                        observation.outcome = Some("timed_out".into());
                                    }
                                    observation.retryable = result["reason"]
                                        .as_str()
                                        .is_some_and(retryable_transport_diagnostic);
                                    if observation.retryable {
                                        observation.reason_code =
                                            Some(ReasonCode::RetryableTransport);
                                    }
                                    available.insert(delivery.into(), result);
                                }
                                "delivery/transfer" => {
                                    let delivery = node["parameters"]["delivery"]["delivery_id"]
                                        .as_str()
                                        .ok_or("logical delivery missing")?;
                                    let acquired =
                                        available.get(delivery).ok_or("delivery unavailable")?;
                                    let destination = stage_delivery(
                                        session,
                                        acquired,
                                        delivery,
                                        deadline,
                                        transfer_timeout,
                                        source["deliveries"][delivery]["kind"] == "directory",
                                        source["settings"]["delivery"]["max_bytes"]
                                            .as_u64()
                                            .ok_or("delivery byte limit missing")?,
                                        source["settings"]["delivery"]["max_files"]
                                            .as_u64()
                                            .ok_or("delivery file limit missing")?,
                                    )?;
                                    transferred.insert(delivery.into(), destination);
                                }
                                "bash/run"
                                    if source["operations"][operation]["interface"].is_null() =>
                                {
                                    let delivery = node["parameters"]["script"]["file_delivery"]
                                        .as_str()
                                        .ok_or("script binding missing")?;
                                    // A replacement session restores only the retained verified assignment.
                                    if !transferred.contains_key(delivery) {
                                        let acquired = available
                                            .get(delivery)
                                            .ok_or("retained delivery unavailable")?;
                                        let destination = stage_delivery(
                                            session,
                                            acquired,
                                            delivery,
                                            deadline,
                                            transfer_timeout,
                                            false,
                                            source["settings"]["delivery"]["max_bytes"]
                                                .as_u64()
                                                .ok_or("delivery byte limit missing")?,
                                            source["settings"]["delivery"]["max_files"]
                                                .as_u64()
                                                .ok_or("delivery file limit missing")?,
                                        )?;
                                        transferred.insert(delivery.into(), destination);
                                    }
                                    let script = transferred
                                        .get(delivery)
                                        .ok_or("script has no verified guest handle")?;
                                    let module = &source["operations"]["bash/run"]["binary"];
                                    let module_path = catalog.join(
                                        module["package"]
                                            .as_str()
                                            .ok_or("module package missing")?,
                                    );
                                    let blob =
                                        fs::read(module_path).map_err(|error| error.to_string())?;
                                    let digest =
                                        module["sha256"].as_str().ok_or("module SHA missing")?;
                                    if format!("{:x}", Sha256::digest(&blob)) != digest {
                                        return Err("native Bash binary digest mismatch".into());
                                    }
                                    if !modules_ready {
                                        let bundle = native_module_offer(
                                            source,
                                            &catalog,
                                            &active.run,
                                            &active.run_id,
                                            id,
                                        )?;
                                        session.negotiate_modules(
                                            bundle.offer,
                                            &bundle.blobs,
                                            deadline,
                                        )?;
                                        offered_modules = bundle.by_test;
                                        modules_ready = true;
                                    }
                                    let offered = offered_modules
                                        .get(test)
                                        .ok_or("Bash operation was not frozen in module offer")?;
                                    let module_path = offered.guest_path();
                                    let stdout_limit = node["settings"]["stdout_bytes"]
                                        .as_u64()
                                        .ok_or("stdout limit missing")?
                                        as usize;
                                    let stderr_limit = node["settings"]["stderr_bytes"]
                                        .as_u64()
                                        .ok_or("stderr limit missing")?
                                        as usize;
                                    let limits =
                                        test_limits(step_limit.as_secs(), configuration.cpus);
                                    let request = TestRequest {
                                        capture: Some(CaptureOptions {
                                            stdout_bytes: stdout_limit,
                                            stderr_bytes: stderr_limit,
                                            timeout_ms: limits.wall.as_millis() as u64,
                                            directory: None,
                                        }),
                                        schema_version: 1,
                                        key: AttemptKey {
                                            run_id: active.run_id.clone(), unit_id: id.into(),
                                            platform_id: source["platform_id"].as_str().unwrap().into(),
                                            test_id: test.into(), repetition: 1, attempt,
                                        },
                                        operation: operation.into(),
                                        parameters: serde_json::json!({"script":script,"args":node["parameters"]["args"]["text"]}).as_object().unwrap().clone(),
                                        prior_results: vec![], output_dir: None, output_specs: vec![],
                                    };
                                    let task = ExecuteTaskRequest {
                                        task_id: test.into(),
                                        run_id: active.run_id.clone(),
                                        student_unit_id: id.into(),
                                        working_dir: "/work/student".into(),
                                        argv: vec![
                                            serde_json::to_string(&request)
                                                .map_err(|error| error.to_string())?,
                                        ],
                                        limits: ExecutionLimits {
                                            cpu_time_limit: limits.cpu_seconds,
                                            memory_limit: u64::from(configuration.memory_mib)
                                                * 1024
                                                * 1024,
                                            output_limits: StreamOutputLimits {
                                                stdout: stdout_limit,
                                                stderr: stderr_limit,
                                            },
                                        },
                                        // The test program stops the script itself; this
                                        // later limit applies only if it does not.
                                        timeout: limits.agent_seconds().saturating_add(2),
                                        stdout_limit,
                                        stderr_limit,
                                        is_preparation: false,
                                        standalone: None,
                                        module: Some(ModuleLaunch {
                                            module_id: offered.module_id.clone(),
                                            version: offered.version.clone(),
                                            package_sha256: offered.executable_sha256.clone(),
                                            package_path: module_path,
                                            capabilities: offered.capabilities.clone(),
                                        }),
                                    };
                                    write_frame(
                                        session.channel(),
                                        &AgentRequest::ExecuteTaskWithProgress(task),
                                    )
                                    .map_err(|error| error.to_string())?;
                                    deadline = answer_deadline(&limits);
                                    let result = loop {
                                        socket_deadline(session.channel(), remaining(deadline)?)?;
                                        match read_frame::<_, AgentResponse>(session.channel())
                                            .map_err(|error| error.to_string())?
                                        {
                                            AgentResponse::TaskProgress { .. } => {}
                                            AgentResponse::ExecuteTaskResult(result) => {
                                                break result;
                                            }
                                            _ => return Err("unexpected Bash result".into()),
                                        }
                                    };
                                    if result.run_id != active.run_id
                                        || result.student_unit_id != id
                                        || result.task_id != test
                                    {
                                        return Err("Bash observation identity mismatch".into());
                                    }
                                    observation.exit_code = result.exit_code;
                                    observation.outcome = Some(
                                        if result.timed_out {
                                            "timed_out"
                                        } else if result.platform_error {
                                            "platform_error"
                                        } else {
                                            "completed"
                                        }
                                        .into(),
                                    );
                                    if result.timed_out {
                                        observation.reason_code = Some(ReasonCode::TestTimeout);
                                    }
                                    deadline = output_collection_deadline();
                                    if let Some(capture) = result.capture {
                                        if capture.stdout_bytes > stdout_limit as u64
                                            || capture.stderr_bytes > stderr_limit as u64
                                        {
                                            return Err(
                                                "raw capture exceeds frozen stream limits".into()
                                            );
                                        }
                                        observation.stdout =
                                            pull_capture(session, &capture, false, deadline)?;
                                        observation.stderr =
                                            pull_capture(session, &capture, true, deadline)?;
                                        observation.stdout_truncated = capture.stdout_truncated;
                                        observation.stderr_truncated = capture.stderr_truncated;
                                    } else if !result.platform_error {
                                        return Err("Bash result has no raw capture".into());
                                    }
                                    if result.platform_error {
                                        observation.retryable =
                                            retryable_transport_diagnostic(&result.diagnostics);
                                        if observation.retryable {
                                            observation.reason_code =
                                                Some(ReasonCode::RetryableTransport);
                                        }
                                        observation.stderr = result.diagnostics.into_bytes();
                                    }
                                }
                                operation
                                    if matches!(
                                        source["operations"][operation]["implementation"].as_str(),
                                        Some("native" | "external")
                                    ) =>
                                {
                                    if !modules_ready {
                                        let bundle = native_module_offer(
                                            source,
                                            &catalog,
                                            &active.run,
                                            &active.run_id,
                                            id,
                                        )?;
                                        session.negotiate_modules(
                                            bundle.offer,
                                            &bundle.blobs,
                                            deadline,
                                        )?;
                                        offered_modules = bundle.by_test;
                                        modules_ready = true;
                                    }
                                    let offered = offered_modules
                                        .get(test)
                                        .ok_or("native operation was not frozen in module offer")?;
                                    let bindings = native_bindings
                                        .as_ref()
                                        .ok_or("native parameter bindings missing")?;
                                    let mut parameters = native_parameters(
                                        &bindings.parameters,
                                        &source["operations"][operation],
                                        NativeParameterContext {
                                            available: &available,
                                            transferred: &mut transferred,
                                            session,
                                            deadline,
                                            transfer_timeout,
                                            input_mode: &configuration.input_mode,
                                            max_delivery_bytes:
                                                source["settings"]["delivery"]["max_bytes"]
                                                    .as_u64()
                                                    .ok_or("delivery byte limit missing")?,
                                            max_delivery_files:
                                                source["settings"]["delivery"]["max_files"]
                                                    .as_u64()
                                                    .ok_or("delivery file limit missing")?,
                                        },
                                    )?;
                                    if matches!(
                                        operation,
                                        "rest/request"
                                            | "rest/collect"
                                            | "rest/request_from_result"
                                    ) && let Some(key) = parameters
                                        .get_mut("idempotency_key")
                                        .and_then(|value| value.as_str())
                                        .map(str::to_owned)
                                    {
                                        parameters.insert(
                                            "idempotency_key".into(),
                                            Value::String(scope_idempotency_key(
                                                &key,
                                                source["project_id"].as_str().unwrap_or_default(),
                                                id,
                                                source["platform_id"].as_str().unwrap_or_default(),
                                            )),
                                        );
                                    }
                                    if matches!(
                                        operation,
                                        "stats/regex_extract"
                                            | "stats/yaml_extract"
                                            | "aggr/select"
                                            | "aggr/join"
                                    ) {
                                        let fixture = selected_results_fixture(
                                            source,
                                            node,
                                            test,
                                            &parameters,
                                            &prior_observations,
                                        )?;
                                        let fixture_path = format!(
                                            "/work/.thot/results/{}-{}.json",
                                            crate::sandbox_repository::on_demand::encode_id(test),
                                            attempt
                                        );
                                        let digest = format!("{:x}", Sha256::digest(&fixture));
                                        thot_core::sandbox_transfer::stage_stream(
                                            session.channel(),
                                            fixture.as_slice(),
                                            &fixture_path,
                                            fixture.len() as u64,
                                            &digest,
                                            deadline,
                                        )?;
                                        parameters.insert(
                                            "results_file".into(),
                                            Value::String(fixture_path),
                                        );
                                    }
                                    let stdout_limit = node["settings"]["stdout_bytes"]
                                        .as_u64()
                                        .ok_or("stdout limit missing")?
                                        as usize;
                                    let stderr_limit = node["settings"]["stderr_bytes"]
                                        .as_u64()
                                        .ok_or("stderr limit missing")?
                                        as usize;
                                    let has_outputs = !offered.output_specs.is_empty()
                                        || !offered.standalone_outputs.is_empty();
                                    let output_dir = has_outputs.then(|| {
                                        format!(
                                            "/run/thot/outputs/attempts/{}",
                                            output_attempt_id(&active.run_id, id, test, attempt)
                                        )
                                    });
                                    let standalone_argv =
                                        if source["operations"][operation]["interface"].is_null() {
                                            None
                                        } else {
                                            Some(standalone_arguments(
                                                &source["operations"][operation],
                                                node,
                                                &parameters,
                                                &bindings.repeated,
                                                output_dir.as_deref(),
                                            )?)
                                        };
                                    let request = TestRequest {
                                        capture: None,
                                        schema_version: if offered.output_specs.is_empty() {
                                            thot_core::native_test::VERSION
                                        } else {
                                            thot_core::native_test::OUTPUT_ABI_VERSION
                                        },
                                        key: AttemptKey {
                                            run_id: active.run_id.clone(),
                                            unit_id: id.into(),
                                            platform_id: source["platform_id"]
                                                .as_str()
                                                .unwrap_or_default()
                                                .into(),
                                            test_id: test.into(),
                                            repetition: 1,
                                            attempt,
                                        },
                                        operation: operation.into(),
                                        parameters,
                                        prior_results: vec![],
                                        output_dir,
                                        output_specs: offered.output_specs.clone(),
                                    };
                                    let limits =
                                        test_limits(step_limit.as_secs(), configuration.cpus);
                                    let task = ExecuteTaskRequest {
                                        task_id: test.into(),
                                        run_id: active.run_id.clone(),
                                        student_unit_id: id.into(),
                                        working_dir: "/work/student".into(),
                                        argv: match standalone_argv {
                                            Some(argv) => argv,
                                            None => vec![
                                                serde_json::to_string(&request)
                                                    .map_err(|error| error.to_string())?,
                                            ],
                                        },
                                        limits: ExecutionLimits {
                                            cpu_time_limit: limits.cpu_seconds,
                                            memory_limit: u64::from(configuration.memory_mib)
                                                * 1024
                                                * 1024,
                                            output_limits: StreamOutputLimits {
                                                stdout: stdout_limit,
                                                stderr: stderr_limit,
                                            },
                                        },
                                        timeout: limits.agent_seconds(),
                                        stdout_limit,
                                        stderr_limit,
                                        is_preparation: false,
                                        standalone: offered.interface.map(|interface| {
                                            StandaloneLaunch {
                                                timeout_ms: limits.wall.as_millis() as u64,
                                                interface,
                                                operation: operation.into(),
                                                attempt,
                                            }
                                        }),
                                        module: Some(ModuleLaunch {
                                            module_id: offered.module_id.clone(),
                                            version: offered.version.clone(),
                                            package_sha256: offered.executable_sha256.clone(),
                                            package_path: offered.guest_path(),
                                            capabilities: offered.capabilities.clone(),
                                        }),
                                    };
                                    write_frame(
                                        session.channel(),
                                        &AgentRequest::ExecuteTaskWithProgress(task),
                                    )
                                    .map_err(|error| error.to_string())?;
                                    deadline = answer_deadline(&limits);
                                    let result = loop {
                                        socket_deadline(session.channel(), remaining(deadline)?)?;
                                        match read_frame::<_, AgentResponse>(session.channel())
                                            .map_err(|error| error.to_string())?
                                        {
                                            AgentResponse::TaskProgress { task_id, .. }
                                                if task_id == test => {}
                                            AgentResponse::ExecuteTaskResult(result) => {
                                                break result;
                                            }
                                            _ => {
                                                return Err(
                                                    "unexpected native operation result".into()
                                                );
                                            }
                                        }
                                    };
                                    if result.run_id != active.run_id
                                        || result.student_unit_id != id
                                        || result.task_id != test
                                    {
                                        return Err("native observation identity mismatch".into());
                                    }
                                    deadline = output_collection_deadline();
                                    observation.exit_code = result.exit_code;
                                    observation.signal =
                                        result.signal.filter(|_| offered.interface.is_some());
                                    let (mut outcome, mut diagnostic, mut reason_code) =
                                        standalone_outcome(&result, offered.interface.is_some());
                                    if offered.interface.is_some()
                                        && outcome == "completed"
                                        && !operation.starts_with("extern/")
                                        && let Some(code) = result.exit_code
                                        && code != 0
                                        && let Some(meaning) = standalone_exit_meaning(code)
                                    {
                                        diagnostic = Some(format!("test exit {code}: {meaning}"));
                                        if code == INTERNAL_TIMEOUT_EXIT_CODE {
                                            outcome = "timed_out";
                                            reason_code = Some(ReasonCode::TestTimeout);
                                        }
                                    }
                                    observation.outcome = Some(outcome.into());
                                    observation.process_diagnostic = diagnostic;
                                    observation.reason_code = reason_code;
                                    observation.retryable = result.platform_error
                                        && retryable_transport_diagnostic(&result.diagnostics);
                                    if observation.retryable {
                                        observation.reason_code =
                                            Some(ReasonCode::RetryableTransport);
                                    }
                                    if offered.interface.is_some() {
                                        observation.runner_exit_code = result.exit_code;
                                        observation.runner_signal = result.signal;
                                        if operation == "bash/run" {
                                            observation.exit_code = None;
                                            observation.signal = None;
                                        }
                                    }
                                    if let Some(capture) = result.capture {
                                        if capture.stdout_bytes > stdout_limit as u64
                                            || capture.stderr_bytes > stderr_limit as u64
                                        {
                                            return Err(
                                                "raw capture exceeds frozen stream limits".into()
                                            );
                                        }
                                        observation.stdout =
                                            pull_capture(session, &capture, false, deadline)?;
                                        observation.stderr =
                                            pull_capture(session, &capture, true, deadline)?;
                                        observation.stdout_truncated = capture.stdout_truncated;
                                        observation.stderr_truncated = capture.stderr_truncated;
                                    } else {
                                        if offered.interface.is_some()
                                            && result.status == ExecutionStatus::Completed
                                        {
                                            return Err(
                                                "standalone result omitted its raw streams".into(),
                                            );
                                        }
                                        observation.stdout = result.stdout.into_bytes();
                                        observation.stderr = if result.platform_error {
                                            result.diagnostics.as_bytes().to_vec()
                                        } else {
                                            result.stderr.into_bytes()
                                        };
                                        observation.stdout_truncated = result.truncated;
                                        observation.stderr_truncated = result.truncated;
                                    }
                                    let specs = if offered.standalone_outputs.is_empty() {
                                        offered.output_specs.clone()
                                    } else {
                                        thot_core::native_test::standalone_transfer_specs(
                                            &offered.standalone_outputs,
                                        )?
                                    };
                                    if let Some(manifest) = result.output_manifest.as_ref() {
                                        observation.artifacts = pull_native_outputs(
                                            session,
                                            &output_attempt_id(&active.run_id, id, test, attempt),
                                            manifest,
                                            &specs,
                                            deadline,
                                            offered.interface.is_some(),
                                        )?;
                                    } else if specs.iter().any(|spec| spec.required)
                                        && result.status == ExecutionStatus::Completed
                                        && (offered.interface.is_none()
                                            || result.exit_code == Some(0))
                                    {
                                        return Err(
                                            "native result omitted its required output manifest"
                                                .into(),
                                        );
                                    }
                                    if operation == "bash/run"
                                        && offered.interface.is_some()
                                        && observation.outcome.as_deref() == Some("completed")
                                    {
                                        let record = observation
                                            .artifacts
                                            .iter()
                                            .find(|artifact| artifact.role == CHILD_RESULT_ROLE)
                                            .ok_or(
                                                "successful Bash runner omitted its child result",
                                            )?;
                                        let child = ChildResult::decode(&record.bytes)?;
                                        observation.exit_code = child.exit_code;
                                        observation.signal = child.signal;
                                        observation.child_result = Some(child);
                                    }
                                }
                                _ => return Err("unsupported frozen operation".into()),
                            }
                            Ok(())
                        })();
                        match action {
                            Ok(())
                                if operation.starts_with("delivery/")
                                    && Instant::now() >= deadline =>
                            {
                                observation.reason_code = Some(ReasonCode::InfrastructureTimeout);
                                "timed_out".into()
                            }
                            Ok(()) => observation.outcome.clone().unwrap_or("completed".into()),
                            Err(error) => {
                                observation.retryable = retryable_transport_diagnostic(&error);
                                if observation.retryable {
                                    observation.reason_code = Some(ReasonCode::RetryableTransport);
                                }
                                let timed_out = vm_ready && Instant::now() >= deadline
                                    || error.starts_with("input transfer deadline exceeded");
                                // Without the whole answer there is no result to judge.
                                observation.exit_code = None;
                                observation.signal = None;
                                observation.runner_exit_code = None;
                                observation.runner_signal = None;
                                if observation.standalone {
                                    observation.artifacts.clear();
                                    observation.process_diagnostic = Some(error);
                                } else {
                                    observation.stderr = error.into_bytes();
                                }
                                if running.cancel.load(Ordering::SeqCst) {
                                    "cancelled".into()
                                } else if timed_out {
                                    observation.reason_code =
                                        Some(ReasonCode::InfrastructureTimeout);
                                    "timed_out".into()
                                } else {
                                    observation.reason_code =
                                        Some(ReasonCode::InfrastructureFailure);
                                    "platform_error".into()
                                }
                            }
                        }
                    };
                    if !missing_values.is_empty() {
                        let mut notes = std::mem::take(&mut missing_values);
                        notes.extend(observation.process_diagnostic.take());
                        observation.process_diagnostic = Some(notes.join("; "));
                    }
                    let import_rebuild = operation == "libvirt/import_ova"
                        && resume.get(node_index)
                            == Some(&crate::recovery::ResumeStep::RebuildWorkspace)
                        && outcome == "completed";
                    if import_rebuild {
                        match verify_rebuilt_import(&observation.stdout, &prior_observations) {
                            Ok(()) => {}
                            Err(error) => {
                                rebuild_mismatch = Some(error.clone());
                                observation.outcome = Some("platform_error".into());
                                observation.retryable = false;
                                observation.reason_code = Some(ReasonCode::InfrastructureFailure);
                                observation.stderr = error.into_bytes();
                                outcome = "platform_error".into();
                            }
                        }
                    }
                    let retry = outcome == "platform_error"
                        && observation.retryable
                        && attempt - start_attempt < retries
                        && !running.cancel.load(Ordering::SeqCst);
                    success = if import_rebuild && rebuild_mismatch.is_some() {
                        // Keep the import prerequisite satisfied so its mandatory destroy node runs.
                        true
                    } else {
                        observation.signal.is_none()
                            && crate::sandbox_requirements::successful(
                                &outcome,
                                observation.exit_code,
                            )
                    };
                    let output_record = serde_json::json!({
                        "test_id": test,
                        "status": outcome,
                        "outcome": outcome,
                        "exit_code": observation.exit_code,
                        "stdout": saved_text(&observation.stdout, observation.stdout_truncated).ok(),
                        "stderr": saved_text(&observation.stderr, observation.stderr_truncated).ok(),
                        "stdout_truncated": observation.stdout_truncated,
                        "stderr_truncated": observation.stderr_truncated
                    });
                    let reason_code = observation.reason_code.or_else(|| match outcome.as_str() {
                        "missing" | "not_delivered" => Some(ReasonCode::ConfirmedNotDelivered),
                        "timed_out" => Some(ReasonCode::InfrastructureTimeout),
                        "cancelled" => Some(ReasonCode::Cancelled),
                        "interrupted" => Some(ReasonCode::Interrupted),
                        "platform_error" | "contract_error" | "inaccessible" => {
                            Some(ReasonCode::InfrastructureFailure)
                        }
                        "completed" if observation.exit_code.is_some_and(|code| code != 0) => {
                            Some(ReasonCode::TestFailure)
                        }
                        _ => None,
                    });
                    let has_no_result = if outcome == "blocked" {
                        unverified_import
                            || sources(nodes, node).any(|source| lost.contains(source))
                    } else {
                        infrastructure_outcome(&outcome, reason_code)
                    };
                    if has_no_result {
                        lost.insert(test.into());
                    } else {
                        lost.remove(test);
                    }
                    control::durable_rpc(
                        &runtime,
                        &Command::Attempt {
                            run_id: active.run_id.clone(),
                            attempt: AttemptCommit {
                                student: id.into(),
                                test: test.into(),
                                number: attempt,
                                prerequisites: prerequisites
                                    .iter()
                                    .map(|value| serde_yaml::to_value(value).unwrap())
                                    .collect(),
                                started_at,
                                finished_at: Utc::now(),
                                outcome: outcome.clone(),
                                reason_code,
                                exit_code: observation.exit_code,
                                signal: observation.signal,
                                standalone: observation.standalone,
                                process_diagnostic: observation.process_diagnostic,
                                runner_exit_code: observation.runner_exit_code,
                                runner_signal: observation.runner_signal,
                                child_result: observation.child_result,
                                stdout: observation.stdout,
                                stderr: observation.stderr,
                                stdout_truncated: observation.stdout_truncated,
                                stderr_truncated: observation.stderr_truncated,
                                artifacts: observation.artifacts,
                                evaluation: serde_yaml::Value::Null,
                            },
                        },
                    )?;
                    prior_observations.insert(test.into(), output_record);
                    if retry && operation != "delivery/acquire" {
                        running.channel.lock().unwrap().take();
                        if let Some(mut old) = guest.take() {
                            old.close(&mut ownership)?;
                        }
                        transferred.clear();
                        modules_ready = false;
                    }
                    completed += 1;
                    progress(completed);
                    if !retry {
                        break;
                    }
                }
                results.insert(test.into(), success);
            }
            Ok(())
        })();
        running.channel.lock().unwrap().take();
        if let Some(mut guest) = guest {
            guest.close(&mut ownership)?;
        }
        student_result?;
    }
    if running.cancel.load(Ordering::SeqCst) {
        return Ok(RunOutcome::Cancelled);
    }
    Ok(RunOutcome::Completed)
}

/// Tell whether any remaining test needs a guest. When none does, nothing is prepared.
///
/// # Parameters
/// - `plan`: frozen plan containing the ordered nodes and the students of this run.
/// - `history`: results already saved, for a resumed run.
fn needs_guest(plan: &Value, history: &crate::recovery::History) -> Result<bool> {
    let nodes = plan["nodes"].as_array().ok_or("nodes missing")?;
    let uses_guest = |node: &Value| node["operation"] != "delivery/release";
    for student in plan["students"]
        .as_array()
        .ok_or("frozen students missing")?
    {
        let id = student["student_id"].as_str().ok_or("student ID missing")?;
        let Some(previous) = history.students.get(id) else {
            if nodes.iter().any(uses_guest) {
                return Ok(true);
            }
            continue;
        };
        let steps = crate::recovery::resume_steps(plan, previous)?;
        if nodes
            .iter()
            .zip(steps)
            .any(|(node, step)| uses_guest(node) && step != crate::recovery::ResumeStep::Reuse)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn scope_idempotency_key(key: &str, project: &str, student: &str, platform: &str) -> String {
    let scope = format!("{project}:{student}:{platform}");
    let digest = format!("{:x}", Sha256::digest(scope.as_bytes()));
    format!("{key}-{}", &digest[..16])
}

/// Close the owned `guest` before releasing its staged delivery.
///
/// A disconnected agent may prevent detach before `deadline`. Verified removal
/// through the `ownership` journal still makes the staged file safe to release.
fn close_guest_for_release(
    guest: &mut dyn Guest,
    deadline: Instant,
    ownership: &mut dyn Ownership,
) -> Result<Option<String>> {
    let detach_error = guest.detach_inputs(deadline).err();
    if let Err(close_error) = guest.close(ownership) {
        return Err(match detach_error {
            Some(error) => format!(
                "guest input detach failed: {error}; verified guest removal failed: {close_error}"
            ),
            None => close_error,
        });
    }
    Ok(detach_error
        .map(|error| format!("guest input detach failed before verified guest removal: {error}")))
}

/// Write the output of an acquisition with the location of the copy relative to the run.
///
/// # Parameters
/// - `result`: answer of the local agent, with the present location of the copy.
/// - `run`: run folder that contains the copy.
fn saved_acquisition(result: &Value, run: &Path) -> Result<Vec<u8>> {
    let mut saved = result.clone();
    if let Some(path) = result["path"].as_str() {
        let path = thot_core::on_demand::RelativePath::below(run, Path::new(path))?;
        saved["path"] = path.as_str().into();
    }
    serde_json::to_vec(&saved).map_err(|error| error.to_string())
}

/// A byte-verified package set offered to one authenticated guest session.
struct NativeModuleBundle {
    offer: ModuleOffer,
    blobs: BTreeMap<String, Vec<u8>>,
    by_test: BTreeMap<String, OfferedOperation>,
}

/// Freeze and verify the native modules needed by every native node in this run plan.
///
/// # Parameters
/// - `plan`: immutable run plan containing nodes and verified catalog operations.
/// - `catalog`: folder with the installed programs.
/// - `run`: run folder, which contains the programs of the project.
/// - `run_id`: active run identity bound into the guest module offer.
/// - `unit_id`: student unit identity bound into the guest module offer.
fn native_module_offer(
    plan: &Value,
    catalog: &Path,
    run: &Path,
    run_id: &str,
    unit_id: &str,
) -> Result<NativeModuleBundle> {
    let mut blobs = BTreeMap::new();
    let mut by_test = BTreeMap::new();
    for node in plan["nodes"].as_array().ok_or("nodes missing")? {
        let test_id = node["id"].as_str().ok_or("test ID missing")?;
        let operation_id = node["operation"].as_str().ok_or("operation ID missing")?;
        let operation = &plan["operations"][operation_id];
        if !matches!(
            operation["implementation"].as_str(),
            Some("native" | "external")
        ) {
            continue;
        }
        let binary = &operation["binary"];
        let package = binary["package"].as_str().ok_or("module package missing")?;
        let build = binary["build"].as_str().ok_or("module build missing")?;
        let digest = binary["sha256"].as_str().ok_or("module digest missing")?;
        let external = operation["implementation"] == "external";
        let blob: Vec<u8> = if external {
            serde_json::from_value::<FileReference>(operation["project_executable"].clone())
                .map_err(|error| error.to_string())?
                .read_verified(run, MAX_NATIVE_MODULE_BYTES)?
        } else {
            let path = catalog.join(package);
            let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.len() > MAX_NATIVE_MODULE_BYTES
            {
                return Err(format!(
                    "native module {package} is not a bounded regular file"
                ));
            }
            fs::read(&path).map_err(|error| error.to_string())?
        };
        if format!("{:x}", Sha256::digest(&blob)) != digest {
            return Err(format!("native module {package} digest mismatch"));
        }
        if let Some(previous) = blobs.insert(digest.to_owned(), blob.clone())
            && previous != blob
        {
            return Err(format!("conflicting native module bytes for {package}"));
        }
        let (capability_id, version) = operation["capability"]
            .as_str()
            .and_then(|capability| capability.rsplit_once("/v"))
            .ok_or("native module capability is malformed")?;
        let version = version
            .parse::<u16>()
            .map_err(|_| "native module capability version is malformed")?;
        let output_specs = if operation["output_specs"].is_null() {
            Vec::new()
        } else {
            serde_json::from_value(operation["output_specs"].clone())
                .map_err(|error| format!("invalid frozen native output declarations: {error}"))?
        };
        if !output_specs.is_empty()
            && thot_core::native_test::validate_output_specs(&output_specs).is_err()
        {
            return Err("invalid frozen native output declarations".into());
        }
        let interface = serde_json::from_value(operation["interface"].clone())
            .map_err(|error| error.to_string())?;
        let standalone_outputs = if operation["standalone_outputs"].is_null() {
            BTreeMap::new()
        } else {
            serde_json::from_value(operation["standalone_outputs"].clone())
                .map_err(|error| error.to_string())?
        };
        let offered = OfferedOperation {
            test_id: test_id.into(),
            operation: operation_id.into(),
            module_id: package.into(),
            version: build.into(),
            manifest_sha256: digest.into(),
            executable_sha256: digest.into(),
            length: blob.len() as u64,
            capabilities: vec![
                PlatformCapability {
                    id: if external && !blob.starts_with(b"\x7fELF") {
                        "module.posix-shell"
                    } else {
                        "module.linux-x86_64-elf"
                    }
                    .into(),
                    version: 1,
                },
                PlatformCapability {
                    id: capability_id.into(),
                    version,
                },
            ],
            output_specs,
            interface,
            standalone_outputs,
        };
        if by_test.insert(test_id.into(), offered).is_some() {
            return Err(format!("duplicate native module test ID {test_id}"));
        }
    }
    if by_test.is_empty() {
        return Err("run plan has no native operations to offer".into());
    }
    Ok(NativeModuleBundle {
        offer: ModuleOffer {
            run_id: run_id.into(),
            unit_id: unit_id.into(),
            target: ALPINE_NATIVE_TARGET.into(),
            process_abi: thot_core::native_test::PROCESS_ABI,
            operations: by_test.values().cloned().collect(),
        },
        blobs,
        by_test,
    })
}

/// Verify a guest output manifest and retrieve each declared file over authenticated VSOCK.
///
/// # Parameters
/// - `session`: authenticated guest session used to fetch output bytes.
/// - `output_id`: frozen attempt output directory identity.
/// - `manifest`: module-produced manifest validated by the guest agent.
/// - `specs`: frozen output declarations from the installed operation catalog.
/// - `deadline`: bounded collection deadline for all declared output bytes.
fn pull_native_outputs(
    session: &mut dyn Guest,
    output_id: &str,
    manifest: &thot_core::native_test::OutputManifest,
    specs: &[thot_core::native_test::OutputSpec],
    deadline: Instant,
    standalone: bool,
) -> Result<Vec<ArtifactCommit>> {
    manifest
        .validate()
        .map_err(|error| format!("invalid native output manifest: {error}"))?;
    let mut roles = BTreeSet::new();
    let mut artifacts = Vec::new();
    for output in &manifest.files {
        let spec = specs
            .iter()
            .find(|spec| spec.role == output.role && spec.path == output.path)
            .ok_or("native module returned an undeclared output")?;
        if output.size_bytes > spec.max_bytes || !roles.insert(output.role.as_str()) {
            return Err("native output exceeds its declared size or duplicates a role".into());
        }
        let mut bytes = Vec::with_capacity(output.size_bytes as usize);
        loop {
            socket_deadline(session.channel(), remaining(deadline)?)?;
            write_frame(
                session.channel(),
                &AgentRequest::ReadOutput {
                    output_id: output_id.into(),
                    path: output.path.clone(),
                    offset: bytes.len() as u64,
                    max_bytes: if standalone {
                        output.size_bytes.max(1)
                    } else {
                        spec.max_bytes
                    },
                },
            )
            .map_err(|error| error.to_string())?;
            match read_frame::<_, AgentResponse>(session.channel())
                .map_err(|error| error.to_string())?
            {
                AgentResponse::OutputChunk {
                    output_id: response_id,
                    path,
                    offset,
                    bytes: chunk,
                    complete,
                } if response_id == output_id
                    && path == output.path
                    && offset == bytes.len() as u64 =>
                {
                    if chunk.is_empty() && !complete
                        || bytes.len() as u64 + chunk.len() as u64 > output.size_bytes
                        || chunk.len() > 64 * 1024
                    {
                        return Err("invalid native output chunk".into());
                    }
                    bytes.extend(chunk);
                    if complete != (bytes.len() as u64 == output.size_bytes) {
                        return Err("native output completion length mismatch".into());
                    }
                    if complete {
                        break;
                    }
                }
                AgentResponse::ProtocolError(error) => return Err(error.error_message),
                _ => return Err("unexpected native output response".into()),
            }
        }
        if bytes.len() as u64 != output.size_bytes
            || format!("{:x}", Sha256::digest(&bytes)) != output.sha256
        {
            return Err("native output size or digest mismatch".into());
        }
        artifacts.push(ArtifactCommit {
            role: output.role.clone(),
            source_path: output.path.clone(),
            bytes,
        });
    }
    if specs
        .iter()
        .any(|spec| spec.required && !roles.contains(spec.role.as_str()))
    {
        return Err("native module omitted a required output".into());
    }
    Ok(artifacts)
}

/// Borrowed execution inputs needed to resolve one operation's typed parameters.
struct NativeParameterContext<'a> {
    available: &'a BTreeMap<String, Value>,
    transferred: &'a mut BTreeMap<String, String>,
    session: &'a mut dyn Guest,
    deadline: Instant,
    transfer_timeout: u64,
    input_mode: &'a str,
    max_delivery_bytes: u64,
    max_delivery_files: u64,
}

/// Resolve one node's frozen catalog bindings into native module JSON parameters.
///
/// # Parameters
/// - `bindings`: serialized typed parameter bindings from the immutable node.
/// - `operation`: resolved operation contract containing parameter cardinalities.
/// - `context`: guest session, verified acquisitions, transfer state, and frozen input policy.
fn native_parameters(
    bindings: &Value,
    operation: &Value,
    context: NativeParameterContext<'_>,
) -> Result<serde_json::Map<String, Value>> {
    let object = bindings.as_object().ok_or("node parameters are missing")?;
    let mut parameters = serde_json::Map::new();
    for (name, binding) in object {
        let values = binding
            .as_object()
            .filter(|values| values.len() == 1)
            .ok_or_else(|| format!("native parameter {name} has an invalid binding"))?;
        let (kind, value) = values.iter().next().unwrap();
        let resolved = match kind.as_str() {
            "text" => {
                let values = value
                    .as_array()
                    .ok_or_else(|| format!("native text parameter {name} is malformed"))?;
                if operation["parameters"][name]["cardinality"] != "many" && values.len() == 1 {
                    values[0].clone()
                } else {
                    // Several values of a single parameter are passed too: the test decides.
                    Value::Array(values.clone())
                }
            }
            "integer" | "boolean" | "scalar" | "json" | "list" => value.clone(),
            "student_property" => serde_json::json!({"student_property": value}),
            "file_delivery" => {
                let delivery = value
                    .as_str()
                    .ok_or("file delivery binding has no logical ID")?;
                let acquired = context
                    .available
                    .get(delivery)
                    .filter(|result| result["available"] == true)
                    .ok_or_else(|| format!("file delivery {delivery} is unavailable"))?;
                if let Some(limit) = operation["parameters"][name]["max_bytes"].as_u64()
                    && acquired["bytes"].as_u64().is_some_and(|size| size > limit)
                {
                    return Err(format!(
                        "file delivery {delivery} exceeds the limit for {name}"
                    ));
                }
                if operation["id"] == "bash/run" && context.transferred.contains_key(delivery) {
                    verify_retained_delivery(
                        acquired,
                        context
                            .deadline
                            .min(Instant::now() + Duration::from_secs(context.transfer_timeout)),
                    )?;
                }
                let path = if let Some(path) = context.transferred.get(delivery) {
                    path.clone()
                } else {
                    let path = if context.input_mode == "share" {
                        publish_acquired_delivery(
                            context.session,
                            acquired,
                            delivery,
                            context.deadline,
                            context.transfer_timeout,
                        )?
                    } else {
                        stage_delivery(
                            context.session,
                            acquired,
                            delivery,
                            context.deadline,
                            context.transfer_timeout,
                            false,
                            context.max_delivery_bytes,
                            context.max_delivery_files,
                        )?
                    };
                    context.transferred.insert(delivery.into(), path.clone());
                    path
                };
                Value::String(path)
            }
            "directory_delivery" => {
                if context.input_mode == "share" {
                    return Err("directory deliveries require transfer input mode".into());
                }
                let delivery = value
                    .as_str()
                    .ok_or("directory delivery binding has no logical ID")?;
                let acquired = context
                    .available
                    .get(delivery)
                    .filter(|result| result["available"] == true)
                    .ok_or_else(|| format!("directory delivery {delivery} is unavailable"))?;
                let limit = operation["parameters"][name]["max_bytes"]
                    .as_u64()
                    .unwrap_or(context.max_delivery_bytes)
                    .min(context.max_delivery_bytes);
                verify_retained_delivery(
                    acquired,
                    context
                        .deadline
                        .min(Instant::now() + Duration::from_secs(context.transfer_timeout)),
                )?;
                let path = if let Some(path) = context.transferred.get(delivery) {
                    path.clone()
                } else {
                    let path = stage_delivery(
                        context.session,
                        acquired,
                        delivery,
                        context.deadline,
                        context.transfer_timeout,
                        true,
                        limit,
                        context.max_delivery_files,
                    )?;
                    context.transferred.insert(delivery.into(), path.clone());
                    path
                };
                Value::String(path)
            }
            _ => {
                return Err(format!(
                    "native parameter {name} uses unsupported binding {kind}"
                ));
            }
        };
        parameters.insert(name.clone(), resolved);
    }
    Ok(parameters)
}

/// Encode only after the staging layer has supplied attempt-local paths.
pub(crate) fn standalone_arguments(
    operation: &Value,
    node: &Value,
    parameters: &serde_json::Map<String, Value>,
    repeated: &BTreeSet<String>,
    output_dir: Option<&str>,
) -> Result<Vec<String>> {
    let many = |name: &str| {
        operation["parameters"][name]["cardinality"] == "many" || repeated.contains(name)
    };
    let interface = serde_json::from_value(operation["interface"].clone())
        .map_err(|error| error.to_string())?;
    let flags: Vec<String> = node
        .get("flags")
        .map(|flags| serde_json::from_value(flags.clone()))
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    for flag in &flags {
        if !operation["flags"]
            .as_array()
            .is_some_and(|allowed| allowed.iter().any(|value| value.as_str() == Some(flag)))
        {
            return Err(format!("undeclared standalone switch {flag:?}"));
        }
    }
    for (name, value) in parameters {
        let spec = operation["parameters"]
            .get(name)
            .ok_or_else(|| format!("unknown standalone parameter {name:?}"))?;
        let runtime_limit = if name == "idempotency_key"
            && matches!(
                operation["id"].as_str(),
                Some("rest/request" | "rest/collect" | "rest/request_from_result")
            ) {
            Some(127)
        } else {
            spec["max_bytes"].as_u64()
        };
        if let Some(limit) = runtime_limit
            && !matches!(spec["kind"].as_str(), Some("file" | "directory"))
        {
            let exceeds = |value: &Value| {
                value
                    .as_str()
                    .map_or_else(|| value.to_string().len(), str::len) as u64
                    > limit
            };
            let too_large = if many(name) {
                value
                    .as_array()
                    .is_some_and(|values| values.iter().any(exceeds))
            } else {
                exceeds(value)
            };
            if too_large {
                return Err(format!(
                    "{name}: standalone value exceeds declared byte limit"
                ));
            }
        }
    }
    let artifacts = operation["output_specs"]
        .as_array()
        .is_some_and(|outputs| !outputs.is_empty())
        || operation["standalone_outputs"]
            .as_object()
            .is_some_and(|outputs| !outputs.is_empty());
    let mut argv = thot_core::on_demand::standalone::argv(
        interface,
        operation["id"]
            .as_str()
            .ok_or("standalone operation ID missing")?,
        &flags,
        parameters
            .iter()
            .map(|(name, value)| (name.as_str(), (value, many(name))))
            .collect(),
        if artifacts {
            Some(output_dir.ok_or("attempt output directory missing")?)
        } else {
            None
        },
    )?;
    if matches!(
        operation["id"].as_str(),
        Some(
            "http/request"
                | "http/collect"
                | "rest/request"
                | "rest/collect"
                | "rest/request_from_result"
        )
    ) && parameters.contains_key("session")
    {
        // The guest clone is private to one student and platform. Keep cookie
        // state in its workspace, outside attempt artifacts, so named sessions
        // can be shared by later HTTP nodes and disappear with the clone.
        let insertion = if artifacts {
            argv.len().saturating_sub(2)
        } else {
            argv.len()
        };
        argv.splice(
            insertion..insertion,
            [
                "--session_dir".to_owned(),
                "/work/student/.thot/http-sessions".to_owned(),
            ],
        );
    }
    Ok(argv)
}

/// Publish one verified `acquired` file to this guest `session`.
///
/// The `delivery` binds the export to its logical ID. Publication honors both the
/// node `deadline` and the configured `transfer_timeout` in seconds.
fn publish_acquired_delivery(
    session: &mut dyn Guest,
    acquired: &Value,
    delivery: &str,
    deadline: Instant,
    transfer_timeout: u64,
) -> Result<String> {
    let input = VerifiedInput {
        staged_path: PathBuf::from(
            acquired["path"]
                .as_str()
                .ok_or("host staging handle missing")?,
        ),
        delivery_id: delivery.into(),
        sha256: acquired["sha256"]
            .as_str()
            .ok_or("verified intake digest missing")?
            .into(),
        bytes: acquired["bytes"]
            .as_u64()
            .ok_or("verified intake size missing")?,
    };
    let published = session.publish_input(
        &input,
        deadline.min(Instant::now() + Duration::from_secs(transfer_timeout)),
    )?;
    if published.sha256 != input.sha256 || !published.path.is_absolute() {
        return Err("published delivery path or digest mismatch".into());
    }
    published
        .path
        .into_os_string()
        .into_string()
        .map_err(|_| "published path is not UTF-8".into())
}

/// Build the verified observation view used by result selectors during recovery.
///
/// # Parameters
/// - `run`: durable run directory containing committed stream files.
/// - `student`: optional prior committed student history.
fn committed_observations(
    run: &Path,
    student: Option<&Expedient>,
) -> Result<BTreeMap<String, Value>> {
    let mut observations = BTreeMap::new();
    let Some(student) = student else {
        return Ok(observations);
    };
    for (test, attempts) in &student.tests {
        let Some(attempt) = attempts.iter().max_by_key(|attempt| attempt.number) else {
            continue;
        };
        let stdout = read_verified_stream(run, &attempt.stdout)?;
        let stderr = read_verified_stream(run, &attempt.stderr)?;
        observations.insert(
            test.clone(),
            serde_json::json!({
                "test_id": test,
                "status": attempt.outcome,
                "outcome": attempt.outcome,
                "exit_code": attempt.exit_code,
                "stdout": saved_text(&stdout, attempt.stdout.truncated).ok(),
                "stderr": saved_text(&stderr, attempt.stderr.truncated).ok(),
                "stdout_truncated": attempt.stdout.truncated,
                "stderr_truncated": attempt.stderr.truncated
            }),
        );
    }
    Ok(observations)
}

const MAX_RESULTS_FIXTURE_BYTES: usize = 16 * 1024 * 1024;

fn selected_results_fixture(
    plan: &Value,
    node: &Value,
    current_test: &str,
    parameters: &serde_json::Map<String, Value>,
    committed: &BTreeMap<String, Value>,
) -> Result<Vec<u8>> {
    let selectors = parameters
        .get("tests")
        .and_then(Value::as_array)
        .ok_or("data operation requires repeated --tests selectors")?;
    if selectors.is_empty()
        || selectors
            .iter()
            .any(|value| value.as_str().is_none_or(str::is_empty))
    {
        return Err("data operation requires nonempty test selectors".into());
    }
    let nodes = plan["nodes"]
        .as_array()
        .ok_or("frozen plan nodes missing")?;
    let current_index = nodes
        .iter()
        .position(|candidate| candidate["id"] == current_test)
        .ok_or("current data operation is not in the frozen plan")?;
    let required = node["requires"]
        .as_array()
        .ok_or("data operation requirements missing")?;
    let mut rows = Vec::new();
    for (index, source) in nodes.iter().enumerate() {
        if index >= current_index {
            break;
        }
        let Some(test_id) = source["id"].as_str() else {
            continue;
        };
        let selected = selectors.iter().filter_map(Value::as_str).any(|selector| {
            test_id == selector
                || test_id
                    .strip_prefix(selector)
                    .and_then(|tail| tail.strip_prefix('_'))
                    .is_some_and(|digits| {
                        digits.len() >= 2 && digits.bytes().all(|byte| byte.is_ascii_digit())
                    })
        });
        if !selected {
            continue;
        }
        if !required.iter().any(|value| {
            value.as_str() == Some(test_id)
                || value.get("test").and_then(Value::as_str) == Some(test_id)
        }) {
            return Err(format!(
                "selected source {test_id} must be a declared predecessor"
            ));
        }
        let result = committed
            .get(test_id)
            .ok_or_else(|| format!("selected source {test_id} has no committed observation"))?;
        rows.push(result.clone());
    }
    for selector in selectors.iter().filter_map(Value::as_str) {
        if !rows.iter().any(|row| {
            let id = row["test_id"].as_str().unwrap_or_default();
            id == selector
                || id
                    .strip_prefix(selector)
                    .and_then(|tail| tail.strip_prefix('_'))
                    .is_some_and(|digits| {
                        digits.len() >= 2 && digits.bytes().all(|byte| byte.is_ascii_digit())
                    })
        }) {
            return Err(format!(
                "selected source {selector} is missing, future, or uncommitted"
            ));
        }
    }
    let bytes = serde_json::to_vec(&serde_json::json!({"schema_version":1,"observations":rows}))
        .map_err(|error| error.to_string())?;
    if bytes.len() > MAX_RESULTS_FIXTURE_BYTES {
        return Err("selected results exceed the 16 MiB fixture limit".into());
    }
    Ok(bytes)
}

/// Verify that a rebuilt nested VM preserves the committed OVA and disk identities.
///
/// # Parameters
/// - `rebuilt_stdout`: JSON observation emitted by the newly executed OVA import.
/// - `previous`: verified committed observations for the same student and run.
fn verify_rebuilt_import(rebuilt_stdout: &[u8], previous: &BTreeMap<String, Value>) -> Result<()> {
    let rebuilt: Value =
        serde_json::from_slice(rebuilt_stdout).map_err(|error| error.to_string())?;
    let old_import = observed_json(previous, "import")?;
    let old_inventory = observed_json(previous, "inventory")?;
    let rebuilt_digest = source_digest(&rebuilt)?;
    if source_digest(&old_import)? != rebuilt_digest {
        return Err("reconstructed OVA source digest differs from committed import".into());
    }
    let rebuilt_disks = disk_identity(&rebuilt, "/summary/disks", "capacity_bytes")?;
    let old_import_disks = disk_identity(&old_import, "/summary/disks", "capacity_bytes")?;
    let inventory_disks = disk_identity(&old_inventory, "/disks", "virtual_size_bytes")?;
    if rebuilt_disks != old_import_disks || rebuilt_disks != inventory_disks {
        return Err(
            "reconstructed disk IDs, order, or capacities differ from committed inventory".into(),
        );
    }
    Ok(())
}

/// Parse one committed observation's complete JSON stdout.
///
/// # Parameters
/// - `observations`: verified observation map built from persisted attempt streams.
/// - `node_id`: workflow node whose JSON stdout is required.
fn observed_json(observations: &BTreeMap<String, Value>, node_id: &str) -> Result<Value> {
    let observation = observations
        .get(node_id)
        .ok_or_else(|| format!("committed {node_id} observation is missing"))?;
    if observation["stdout_truncated"] == true {
        return Err(format!("committed {node_id} stdout was truncated"));
    }
    let stdout = observation["stdout"]
        .as_str()
        .ok_or_else(|| format!("committed {node_id} stdout is not UTF-8"))?;
    serde_json::from_str(stdout).map_err(|error| format!("committed {node_id} JSON: {error}"))
}

/// Return a validated source OVA digest from an import observation.
///
/// # Parameters
/// - `observation`: parsed JSON output of `libvirt/import_ova`.
fn source_digest(observation: &Value) -> Result<&str> {
    let digest = observation["summary"]["ova_sha256"]
        .as_str()
        .ok_or("import observation has no OVA source digest")?;
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("import observation has an invalid OVA source digest".into());
    }
    Ok(digest)
}

/// Extract ordered disk IDs and capacities from import or inspection output.
///
/// # Parameters
/// - `observation`: parsed JSON output containing a disk array.
/// - `pointer`: JSON pointer to the disk array in that output.
/// - `capacity_field`: field naming each disk's virtual capacity.
fn disk_identity(
    observation: &Value,
    pointer: &str,
    capacity_field: &str,
) -> Result<Vec<(String, u64)>> {
    let disks = observation
        .pointer(pointer)
        .and_then(Value::as_array)
        .ok_or("disk identity array is missing")?;
    if disks.is_empty() {
        return Err("disk identity array is empty".into());
    }
    disks
        .iter()
        .map(|disk| {
            let id = disk["disk_id"]
                .as_str()
                .ok_or("disk identity is missing disk_id")?;
            let capacity = disk[capacity_field]
                .as_u64()
                .ok_or("disk identity is missing a valid capacity")?;
            Ok((id.to_owned(), capacity))
        })
        .collect()
}

/// Read a committed stream after checking its path, size, and SHA-256 identity.
///
/// # Parameters
/// - `run`: durable run directory that owns the stream.
/// - `stream`: committed stream identity and integrity metadata.
fn read_verified_stream(run: &Path, stream: &Stream) -> Result<Vec<u8>> {
    let relative = Path::new(&stream.path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err("committed observation stream has an unsafe path".into());
    }
    let path = run.join(relative);
    let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    let canonical_root = run.canonicalize().map_err(|error| error.to_string())?;
    let canonical_path = path.canonicalize().map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() != stream.bytes
        || !canonical_path.starts_with(canonical_root)
    {
        return Err("committed observation stream metadata is invalid".into());
    }
    let bytes = fs::read(&canonical_path).map_err(|error| error.to_string())?;
    if format!("{:x}", Sha256::digest(&bytes)) != stream.sha256 {
        return Err("committed observation stream digest mismatch".into());
    }
    Ok(bytes)
}

/// Resolve only compiled student bindings before scheduling a guest operation.
pub fn student_bindings(bindings: &Value, operation: &Value, student: &Value) -> Result<Value> {
    let mut resolved = bindings.clone();
    for (name, binding) in bindings.as_object().into_iter().flatten() {
        let Some(key) = binding["student_property"].as_str() else {
            continue;
        };
        let spec = &operation["parameters"][name];
        let invalid = || format!("invalid student input {key} for {name}");
        let Some(raw) = student["properties"][key].as_str() else {
            if !spec["default"].is_null() {
                let default = &spec["default"];
                resolved[name] = if spec["kind"] == "text" && !default.is_array() {
                    serde_json::json!({"text":[default]})
                } else {
                    serde_json::json!({"json":default})
                };
                continue;
            }
            if spec["required"] == false {
                resolved
                    .as_object_mut()
                    .expect("parameter mapping")
                    .remove(name);
                continue;
            }
            return Err(format!("missing student input {key} for {name}"));
        };
        if spec["max_bytes"]
            .as_u64()
            .is_some_and(|max| raw.len() as u64 > max)
        {
            return Err(invalid());
        }
        resolved[name] = serde_json::json!({"text":[raw]});
    }
    Ok(resolved)
}

/// Parameters of a test after adding the values found in earlier tests.
#[derive(Debug)]
struct ResolvedBindings {
    parameters: Value,
    /// Parameters that accept one value but received several.
    repeated: BTreeSet<String>,
    /// One sentence for each parameter without a value.
    missing: Vec<String>,
}

/// Longest text that earlier tests can pass to one test. The guest accepts 128 KiB in total.
const MAX_SELECTED_BYTES: usize = 64 * 1024;

/// Add the values found in earlier tests. How those tests ended does not matter.
///
/// All values found are passed. Without a usable value the parameter is left out, and the
/// test decides what to do.
///
/// # Parameters
/// - `bindings`: serialized typed bindings from one immutable workflow node.
/// - `operation`: resolved operation contract containing parameter types and bounds.
/// - `observations`: saved results of the earlier tests of the same student.
fn resolve_result_bindings(
    bindings: &Value,
    operation: &Value,
    observations: &BTreeMap<String, Value>,
) -> Result<ResolvedBindings> {
    let mut resolved = ResolvedBindings {
        parameters: bindings.clone(),
        repeated: BTreeSet::new(),
        missing: Vec::new(),
    };
    let mut available_bytes = MAX_SELECTED_BYTES;
    for (name, binding) in bindings.as_object().ok_or("node bindings are missing")? {
        let Some(selector) = result_selector(Some(binding)) else {
            continue;
        };
        let test = selector["test"]
            .as_str()
            .ok_or("result source test missing")?;
        let spec = &operation["parameters"][name];
        let limit = spec["max_bytes"].as_u64().unwrap_or(u64::MAX);
        let found = selected_texts(selector, observations.get(test))?;
        let bytes: usize = found
            .iter()
            .map(|value| value.len() + name.len() + 32)
            .sum();
        let unusable = bytes > available_bytes
            || found
                .iter()
                .any(|value| value.contains('\0') || value.len() as u64 > limit);
        if found.is_empty() || unusable {
            resolved
                .parameters
                .as_object_mut()
                .expect("parameter mapping")
                .remove(name);
            resolved.missing.push(if unusable {
                format!("the value for {name} found in test {test} cannot be passed")
            } else {
                format!("test {test} produced no value for {name}")
            });
            continue;
        }
        available_bytes -= bytes;
        if found.len() > 1 && spec["cardinality"] != "many" {
            resolved.repeated.insert(name.clone());
        }
        resolved.parameters[name] = serde_json::json!({"text":found});
    }
    Ok(resolved)
}

/// Return the values that one selector finds in the result of an earlier test.
///
/// # Parameters
/// - `selector`: frozen `from_result` mapping.
/// - `observation`: saved result of the source test, if there is one.
fn selected_texts(selector: &Value, observation: Option<&Value>) -> Result<Vec<String>> {
    let field = selector["field"].as_str().ok_or("result field missing")?;
    let path = field
        .strip_prefix("$.")
        .ok_or("result field path is invalid")?;
    let Some(value) = observation
        .and_then(|observation| {
            path.split('.')
                .try_fold(observation, |value, component| value.get(component))
        })
        .filter(|value| !value.is_null())
    else {
        return Ok(Vec::new());
    };
    if let Some(pattern) = selector["regex"].as_str() {
        let expression = regex::Regex::new(pattern).map_err(|error| error.to_string())?;
        let group = selector["group"].as_u64().unwrap_or(0) as usize;
        return Ok(expression
            .captures_iter(&selector_value_text(value))
            .filter_map(|captures| Some(captures.get(group)?.as_str().to_owned()))
            .collect());
    }
    let parsed;
    let document = match value.as_str().filter(|_| field == "$.stdout") {
        None => value,
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(document) => {
                parsed = document;
                &parsed
            }
            Err(_) => return Ok(Vec::new()),
        },
    };
    let jsonpath = selector["jsonpath"]
        .as_str()
        .ok_or("result JSONPath missing")?;
    Ok(select_values(document, jsonpath)?
        .iter()
        .map(selector_value_text)
        .collect())
}

/// Write a JSON value as the text of a command argument.
fn selector_value_text(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        value => value.to_string(),
    }
}

/// Borrow the result selector mapping from a serialized tagged binding.
///
/// # Parameters
/// - `binding`: optional serialized binding value.
fn result_selector(binding: Option<&Value>) -> Option<&Value> {
    binding?.get("from_result")
}

/// Parse and apply a supported JSONPath filter to return matching inventory rows.
///
/// # Parameters
/// - `document`: parsed structured output selected from a committed observation.
/// - `path`: validated JSONPath expression containing equality filters.
fn matching_rows<'a>(document: &'a Value, path: &str) -> Result<Vec<&'a Value>> {
    let (root, suffix) = path
        .strip_prefix("$.")
        .and_then(|path| path.split_once("[?(@."))
        .ok_or("unsupported result JSONPath root")?;
    let (filter, suffix) = suffix
        .split_once(")]")
        .ok_or("malformed result JSONPath filter")?;
    let _ = suffix
        .strip_prefix('.')
        .filter(|property| !property.is_empty())
        .ok_or("malformed result JSONPath property")?;
    let Some(rows) = document[root].as_array() else {
        return Ok(Vec::new());
    };
    let mut conditions = Vec::new();
    for condition in filter.split(" && ") {
        let condition = condition.strip_prefix("@.").unwrap_or(condition);
        let (key, literal) = condition
            .split_once(" == ")
            .ok_or("malformed result JSONPath condition")?;
        let expected = serde_json::from_str::<Value>(literal)
            .map_err(|_| "malformed result JSONPath literal")?;
        conditions.push((key.to_owned(), expected));
    }
    Ok(rows
        .iter()
        .filter(|row| {
            conditions.iter().all(|(key, expected)| {
                row.get(key.as_str())
                    .is_some_and(|actual| actual == expected)
            })
        })
        .collect())
}

/// Return all selected property values for one JSONPath filter.
///
/// # Parameters
/// - `document`: parsed structured output selected from a committed observation.
/// - `path`: validated JSONPath expression containing equality filters.
fn select_values(document: &Value, path: &str) -> Result<Vec<Value>> {
    if !path.contains("[?(") {
        let path = path.strip_prefix("$.").ok_or("invalid result path")?;
        let mut current = document;
        let mut index = 0;
        while index < path.len() {
            let start = index;
            while index < path.len()
                && (path.as_bytes()[index].is_ascii_alphanumeric()
                    || path.as_bytes()[index] == b'_')
            {
                index += 1;
            }
            if start == index {
                return Err("invalid result path".into());
            }
            current = match current.get(&path[start..index]) {
                Some(value) => value,
                None => return Ok(Vec::new()),
            };
            while index < path.len() && path.as_bytes()[index] == b'[' {
                index += 1;
                let start = index;
                while index < path.len() && path.as_bytes()[index].is_ascii_digit() {
                    index += 1;
                }
                if start == index || index >= path.len() || path.as_bytes()[index] != b']' {
                    return Err("invalid result array index".into());
                }
                let item = path[start..index]
                    .parse::<usize>()
                    .map_err(|_| "invalid result array index")?;
                index += 1;
                current = match current.as_array().and_then(|values| values.get(item)) {
                    Some(value) => value,
                    None => return Ok(Vec::new()),
                };
            }
            if index < path.len() {
                if path.as_bytes()[index] != b'.' {
                    return Err("invalid result path".into());
                }
                index += 1;
            }
        }
        let value = Some(current);
        return Ok(value.into_iter().cloned().collect());
    }
    let property = result_property(path)?;
    Ok(matching_rows(document, path)?
        .into_iter()
        .filter_map(|row| row.get(&property).cloned())
        .collect())
}

/// Return the output property selected by a validated JSONPath expression.
///
/// # Parameters
/// - `path`: validated JSONPath expression containing an equality filter.
fn result_property(path: &str) -> Result<String> {
    path.rsplit_once("].")
        .map(|(_, property)| property.to_owned())
        .ok_or_else(|| "malformed result JSONPath property".into())
}

#[cfg(test)]
mod native_dispatch_tests {
    use super::*;

    #[test]
    fn idempotency_keys_are_stable_but_scoped_to_student_and_platform() {
        let first = scope_idempotency_key("order", "handtime", "student-01", "alpine");
        assert_eq!(
            first,
            scope_idempotency_key("order", "handtime", "student-01", "alpine")
        );
        assert_ne!(
            first,
            scope_idempotency_key("order", "handtime", "student-02", "alpine")
        );
        assert_ne!(
            first,
            scope_idempotency_key("order", "handtime", "student-01", "debian")
        );
        assert!(first.len() <= 127);
    }

    /// Resolve a unique complete disk identity pair from one earlier committed inventory row.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn result_bindings_are_passed_as_text_without_typed_conversion() {
        let binding = |property: &str| {
            serde_json::json!({"from_result":{
                "test":"inventory",
                "field":"$.stdout",
                "jsonpath":format!("$.partitions[?(@.os_hint == \"arch\")].{property}")
            }})
        };
        let bindings = serde_json::json!({
            "disk_id":binding("disk_id"),
            "partition_number":binding("partition_number")
        });
        let operation = serde_json::json!({"parameters":{
            "disk_id":{"kind":"text"},
            "partition_number":{"kind":"integer","minimum":1,"maximum":128}
        }});
        let observations = BTreeMap::from([(
            "inventory".into(),
            serde_json::json!({
                "outcome":"completed", "exit_code":0, "stdout":r#"{"partitions":[{"os_hint":"arch","disk_id":"disk-0","partition_number":3}]}"#, "stdout_truncated":false
            }),
        )]);

        let resolved = resolve_result_bindings(&bindings, &operation, &observations)
            .unwrap()
            .parameters;

        assert_eq!(resolved["disk_id"], serde_json::json!({"text":["disk-0"]}));
        assert_eq!(
            resolved["partition_number"],
            serde_json::json!({"text":["3"]})
        );
    }

    #[test]
    fn regex_result_selector_returns_capture_text_and_preserves_leading_zeroes() {
        let binding = serde_json::json!({"count":{"from_result":{
            "test":"probe", "field":"$.stdout", "regex":"partition=([0-9]+)", "group":1
        }}});
        let operation =
            serde_json::json!({"parameters":{"count":{"kind":"integer","cardinality":"one"}}});
        let observations = BTreeMap::from([(
            "probe".into(),
            serde_json::json!({
                "outcome":"completed", "exit_code":0, "stdout":"found partition=007 and partition=009", "stdout_truncated":false
            }),
        )]);
        let several = resolve_result_bindings(&binding, &operation, &observations).unwrap();
        assert_eq!(
            several.parameters["count"],
            serde_json::json!({"text":["007","009"]})
        );
        assert!(several.repeated.contains("count"));
        let binding = serde_json::json!({"count":{"from_result":{
            "test":"probe", "field":"$.stdout", "regex":"partition=([0-9]+)", "group":1
        }}});
        let observations = BTreeMap::from([(
            "probe".into(),
            serde_json::json!({
                "outcome":"completed", "exit_code":0, "stdout":"found partition=007", "stdout_truncated":false
            }),
        )]);
        assert_eq!(
            resolve_result_bindings(&binding, &operation, &observations)
                .unwrap()
                .parameters["count"],
            serde_json::json!({"text":["007"]})
        );
    }

    #[test]
    fn repeated_result_selector_preserves_match_order_as_text() {
        let binding = serde_json::json!({"values":{"from_result":{
            "test":"probe", "field":"$.stdout", "jsonpath":"$.items[?(@.ok == true)].value"
        }}});
        let operation =
            serde_json::json!({"parameters":{"values":{"kind":"integer","cardinality":"many"}}});
        let observations = BTreeMap::from([(
            "probe".into(),
            serde_json::json!({
                "outcome":"completed", "exit_code":0, "stdout":"{\"items\":[{\"ok\":true,\"value\":\"007\"},{\"ok\":true,\"value\":8}]}", "stdout_truncated":false
            }),
        )]);
        assert_eq!(
            resolve_result_bindings(&binding, &operation, &observations)
                .unwrap()
                .parameters["values"],
            serde_json::json!({"text":["007", "8"]})
        );
    }

    #[test]
    fn rest_result_bindings_select_indexed_json_values_and_reject_dot_segments() {
        let binding = serde_json::json!({"result_value":{"from_result":{
            "test":"catalog","field":"$.stdout","jsonpath":"$.json.items[0].id"
        }}});
        let operation = serde_json::json!({"id":"rest/request_from_result","parameters":{"result_value":{"kind":"text"}}});
        let observations = BTreeMap::from([(
            "catalog".into(),
            serde_json::json!({
                "outcome":"completed","exit_code":0,"stdout":r#"{"json":{"items":[{"id":"watch-1"}]}}"#,"stdout_truncated":false
            }),
        )]);
        let resolved = resolve_result_bindings(&binding, &operation, &observations)
            .unwrap()
            .parameters;
        assert_eq!(
            resolved["result_value"],
            serde_json::json!({"text":["watch-1"]})
        );
        let operation = serde_json::json!({"id":"rest/request_from_result","parameters":{"result_value":{"kind":"text"}}});
        let dot_segment = serde_json::json!({"result_value":{"from_result":{
            "test":"catalog","field":"$.stdout","jsonpath":"$.json.items[0].dot"
        }}});
        let dot_observation = BTreeMap::from([(
            "catalog".into(),
            serde_json::json!({
                "outcome":"completed","exit_code":0,"stdout":r#"{"json":{"items":[{"dot":".."}]}}"#,"stdout_truncated":false
            }),
        )]);
        assert_eq!(
            resolve_result_bindings(&dot_segment, &operation, &dot_observation)
                .unwrap()
                .parameters["result_value"],
            serde_json::json!({"text":[".."]})
        );
    }

    #[test]
    fn unusable_output_leaves_the_value_out_and_names_its_test() {
        let bindings = serde_json::json!({"disk_id":{"from_result":{
            "test":"inventory", "field":"$.stdout",
            "jsonpath":"$.partitions[?(@.os_hint == \"alpine\")].disk_id"
        }}});
        let operation = serde_json::json!({"parameters":{"disk_id":{"kind":"text","max_bytes":8}}});
        let missing = "test inventory produced no value for disk_id";
        for (stdout, expected) in [
            (r#"{"partitions":[]}"#, missing),
            (r#"{"partitions":3}"#, missing),
            (r#"{"partitions":[{"os_hint":"alpine"}]}"#, missing),
            (r#"{"partitions":[{"os_hint":"alp"#, missing),
            (
                r#"{"partitions":[{"os_hint":"alpine","disk_id":"longer than allowed"}]}"#,
                "the value for disk_id found in test inventory cannot be passed",
            ),
        ] {
            let observations = BTreeMap::from([(
                "inventory".into(),
                serde_json::json!({"outcome":"completed","exit_code":4,"stdout":stdout}),
            )]);
            let resolved = resolve_result_bindings(&bindings, &operation, &observations).unwrap();
            assert_eq!(resolved.parameters, serde_json::json!({}));
            assert_eq!(resolved.missing, [expected], "{stdout}");
        }
    }

    /// Ensure native negotiation deduplicates package bytes but binds each node identity.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn native_offer_groups_packages_and_keeps_operation_node_ids() {
        let directory =
            std::env::temp_dir().join(format!("thot-native-offer-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let bash = b"bash module";
        let disk = b"disk module";
        fs::write(directory.join("thot-test-bash"), bash).unwrap();
        fs::write(directory.join("thot-test-disk"), disk).unwrap();
        let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
        let binary = |package: &str, bytes: &[u8]| serde_json::json!({"package":package,"build":"0.2.1","sha256":digest(bytes)});
        let plan = serde_json::json!({
            "operations":{
                "bash/run":{"implementation":"native","capability":"module.native-args-context/v1","binary":binary("thot-test-bash",bash)},
                "ova/inspect_disks":{"implementation":"native","capability":"module.native-args-context/v1","binary":binary("thot-test-disk",disk)}
            },
            "nodes":[
                {"id":"script-one","operation":"bash/run"},
                {"id":"script-two","operation":"bash/run"},
                {"id":"inventory","operation":"ova/inspect_disks"}
            ]
        });

        let bundle =
            native_module_offer(&plan, &directory, &directory, "run-1", "student-1").unwrap();

        assert_eq!(bundle.offer.operations.len(), 3);
        assert_eq!(bundle.blobs.len(), 2);
        assert_eq!(bundle.by_test["script-one"].executable_sha256, digest(bash));
        assert_eq!(bundle.by_test["script-two"].module_id, "thot-test-bash");
        assert_eq!(bundle.by_test["inventory"].module_id, "thot-test-disk");
        let _ = fs::remove_dir_all(directory);
    }

    /// Reject recovery reuse when the rebuilt import changes source or ordered disk identity.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn rebuilt_import_must_match_source_digest_and_committed_disk_inventory() {
        let import = serde_json::json!({"summary":{
            "ova_sha256":"a".repeat(64),
            "disks":[
                {"disk_id":"disk-0","capacity_bytes":1024},
                {"disk_id":"disk-1","capacity_bytes":2048}
            ]
        }});
        let inventory = serde_json::json!({"disks":[
            {"disk_id":"disk-0","virtual_size_bytes":1024},
            {"disk_id":"disk-1","virtual_size_bytes":2048}
        ]});
        let observations = BTreeMap::from([
            (
                "import".into(),
                serde_json::json!({"stdout":import.to_string(),"stdout_truncated":false}),
            ),
            (
                "inventory".into(),
                serde_json::json!({"stdout":inventory.to_string(),"stdout_truncated":false}),
            ),
        ]);
        assert!(verify_rebuilt_import(import.to_string().as_bytes(), &observations).is_ok());

        let mut changed_source = import.clone();
        changed_source["summary"]["ova_sha256"] = serde_json::json!("b".repeat(64));
        assert!(
            verify_rebuilt_import(changed_source.to_string().as_bytes(), &observations)
                .unwrap_err()
                .contains("source digest")
        );

        let mut reordered = import.clone();
        reordered["summary"]["disks"]
            .as_array_mut()
            .unwrap()
            .swap(0, 1);
        assert!(
            verify_rebuilt_import(reordered.to_string().as_bytes(), &observations)
                .unwrap_err()
                .contains("disk IDs")
        );

        let mut changed_capacity = import;
        changed_capacity["summary"]["disks"][0]["capacity_bytes"] = serde_json::json!(4096);
        assert!(
            verify_rebuilt_import(changed_capacity.to_string().as_bytes(), &observations)
                .unwrap_err()
                .contains("capacities")
        );
    }
}

#[derive(Default)]
struct Observation {
    runner_exit_code: Option<i32>,
    runner_signal: Option<i32>,
    child_result: Option<ChildResult>,
    process_diagnostic: Option<String>,
    reason_code: Option<ReasonCode>,
    signal: Option<i32>,
    standalone: bool,
    retryable: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    artifacts: Vec<ArtifactCommit>,
    exit_code: Option<i32>,
    stdout_truncated: bool,
    stderr_truncated: bool,
    outcome: Option<String>,
}
fn remaining(deadline: Instant) -> Result<u32> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("node deadline exceeded".into());
    }
    Ok(remaining
        .as_millis()
        .div_ceil(1000)
        .max(1)
        .min(u128::from(u32::MAX)) as u32)
}
fn socket_deadline(file: &File, seconds: u32) -> Result<()> {
    let timeout = libc::timeval {
        tv_sec: seconds.into(),
        tv_usec: 0,
    };
    for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
        if unsafe {
            libc::setsockopt(
                file.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                (&timeout as *const libc::timeval).cast(),
                std::mem::size_of_val(&timeout) as _,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}
fn pull_capture(
    session: &mut dyn Guest,
    capture: &CaptureReference,
    stderr: bool,
    deadline: Instant,
) -> Result<Vec<u8>> {
    let expected = if stderr {
        capture.stderr_bytes
    } else {
        capture.stdout_bytes
    };
    let mut bytes = Vec::new();
    loop {
        socket_deadline(session.channel(), remaining(deadline)?)?;
        write_frame(
            session.channel(),
            &AgentRequest::ReadCapture {
                capture_id: capture.id.clone(),
                stderr,
                offset: bytes.len() as u64,
            },
        )
        .map_err(|error| error.to_string())?;
        match read_frame::<_, AgentResponse>(session.channel())
            .map_err(|error| error.to_string())?
        {
            AgentResponse::CaptureChunk {
                bytes: chunk,
                complete,
            } => {
                if chunk.is_empty() && !complete
                    || bytes.len() as u64 + chunk.len() as u64 > expected
                {
                    return Err("invalid raw capture chunk".into());
                }
                bytes.extend(chunk);
                if complete {
                    break;
                }
            }
            _ => return Err("unexpected raw capture response".into()),
        }
    }
    let digest = if stderr {
        &capture.stderr_sha256
    } else {
        &capture.stdout_sha256
    };
    if bytes.len() as u64 != expected || format!("{:x}", Sha256::digest(&bytes)) != *digest {
        return Err("raw capture digest mismatch".into());
    }
    Ok(bytes)
}

fn retryable_transport_diagnostic(error: &str) -> bool {
    legacy_reason_code("platform_error", Some(error)) == Some(ReasonCode::RetryableTransport)
}

#[cfg(test)]
fn retryable(error: &str) -> bool {
    retryable_transport_diagnostic(error)
}

/// Code with which an internal test says that its own time limit expired.
const INTERNAL_TIMEOUT_EXIT_CODE: i32 = 6;

/// Classify how a test ended. Thot does not judge the result: an ordinary exit code is a
/// result like any other. Only a reserved code or a crash means that there is no result.
fn standalone_outcome(
    result: &ExecuteTaskResult,
    standalone: bool,
) -> (&'static str, Option<String>, Option<ReasonCode>) {
    let diagnostic =
        (standalone && !result.diagnostics.is_empty()).then(|| result.diagnostics.clone());
    if result.cancelled || result.status == ExecutionStatus::Cancelled {
        return ("cancelled", diagnostic, Some(ReasonCode::Cancelled));
    }
    if result.interrupted || result.status == ExecutionStatus::Interrupted {
        return ("interrupted", diagnostic, Some(ReasonCode::Interrupted));
    }
    if result.timed_out || result.status == ExecutionStatus::TimedOut {
        return (
            "timed_out",
            standalone.then(|| "test timed out".into()),
            Some(ReasonCode::TestTimeout),
        );
    }
    if result.platform_error || result.status != ExecutionStatus::Completed {
        return (
            "platform_error",
            diagnostic,
            Some(ReasonCode::InfrastructureFailure),
        );
    }
    if !standalone {
        return ("completed", diagnostic, None);
    }
    if let Some(signal) = result.signal {
        return (
            "platform_error",
            Some(format!("the test crashed: stopped by signal {signal}")),
            Some(ReasonCode::InfrastructureFailure),
        );
    }
    let Some(code) = result.exit_code else {
        return (
            "contract_error",
            Some("missing standalone process status".into()),
            Some(ReasonCode::InfrastructureFailure),
        );
    };
    if RESERVED_EXIT_CODES.contains(&code) {
        let cause = standalone_exit_meaning(code).unwrap_or("reserved code");
        return (
            "platform_error",
            Some(format!("probable infrastructure error ({code}): {cause}")),
            Some(ReasonCode::InfrastructureFailure),
        );
    }
    ("completed", diagnostic, None)
}

/// Earlier tests whose values `node` receives with `from_result`.
pub(crate) fn value_sources(node: &Value) -> impl Iterator<Item = &str> {
    node["parameters"]
        .as_object()
        .into_iter()
        .flat_map(|parameters| parameters.values())
        .filter_map(|binding| binding["from_result"]["test"].as_str())
}

/// Earlier tests named in the `requires` of `node`. A delivery means its download.
pub(crate) fn required_tests<'a>(
    nodes: &'a [Value],
    node: &'a Value,
) -> impl Iterator<Item = &'a str> {
    node["requires"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(move |requirement| {
            requirement["test"].as_str().or_else(|| {
                let delivery = requirement["delivery"].as_str()?;
                nodes.iter().find(|node| {
                    node["operation"] == "delivery/acquire"
                        && node["parameters"]["delivery"]["delivery_id"] == delivery
                })?["id"]
                    .as_str()
            })
        })
}

/// Every earlier test that can prevent `node` from running.
fn sources<'a>(nodes: &'a [Value], node: &'a Value) -> impl Iterator<Item = &'a str> {
    required_tests(nodes, node).chain(value_sources(node))
}

/// Limits of one attempt of a test.
struct TestLimits {
    wall: Duration,
    cpu_seconds: u64,
}

impl TestLimits {
    fn agent_seconds(&self) -> u32 {
        u32::try_from(self.wall.as_secs()).unwrap_or(u32::MAX)
    }
}

/// Full limits for one attempt. Elapsed time always ends first.
///
/// # Parameters
/// - `timeout_seconds`: configured time of the test, in full for each attempt.
/// - `cpus`: virtual processors, which a program may use at the same time.
fn test_limits(timeout_seconds: u64, cpus: u32) -> TestLimits {
    TestLimits {
        wall: Duration::from_secs(timeout_seconds),
        cpu_seconds: timeout_seconds
            .saturating_mul(u64::from(cpus.max(1)))
            .saturating_add(10),
    }
}

/// When to stop waiting for the guest, whose own clock stops the test before.
///
/// The margin covers the start of the process and the sealing of its files.
fn answer_deadline(limits: &TestLimits) -> Instant {
    Instant::now() + limits.wall + Duration::from_secs(10)
}

/// Time to copy the test programs and the files of a test, before its own time starts.
///
/// # Parameters
/// - `node`: frozen test, whose delivery parameters may be copied.
/// - `transfer_timeout`: configured seconds for each file.
fn preparation_limit(node: &Value, transfer_timeout: u64) -> Duration {
    let files = node["parameters"]
        .as_object()
        .into_iter()
        .flat_map(|parameters| parameters.values())
        .filter(|binding| {
            !binding["file_delivery"].is_null() || !binding["directory_delivery"].is_null()
        })
        .count() as u64;
    Duration::from_secs(120 + files * transfer_timeout)
}

fn prerequisite_failure(
    prerequisites: &[Value],
    results: &BTreeMap<String, bool>,
    available: &BTreeMap<String, Value>,
) -> Option<String> {
    prerequisites.iter().find_map(|requirement| {
        if let Some(test) = requirement["test"].as_str() {
            (!results.get(test).copied().unwrap_or(false))
                .then(|| format!("required test {test} did not complete successfully"))
        } else {
            let delivery = requirement["delivery"].as_str().unwrap_or("unknown");
            (!available
                .get(delivery)
                .is_some_and(|value| value["available"] == true))
            .then(|| format!("required delivery {delivery} is unavailable"))
        }
    })
}

fn prerequisite_failure_for_results(
    prerequisites: &[Value],
    results: &BTreeMap<String, bool>,
    available: &BTreeMap<String, Value>,
    observations: &BTreeMap<String, Value>,
) -> Option<String> {
    prerequisites.iter().find_map(|requirement| {
        if let Some(test) = requirement["test"].as_str() {
            let completed_observation = observations
                .get(test)
                .is_some_and(|value| value["status"] == "completed");
            (!(completed_observation || results.get(test).copied().unwrap_or(false)))
                .then(|| format!("required test {test} has no completed observation"))
        } else {
            let delivery = requirement["delivery"].as_str().unwrap_or("unknown");
            (!available
                .get(delivery)
                .is_some_and(|value| value["available"] == true))
            .then(|| format!("required delivery {delivery} is unavailable"))
        }
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_named_sessions_receive_a_private_workspace_path_before_artifact_output() {
        let operation = serde_json::json!({
            "id":"http/collect", "interface":"multi_v1", "flags":[],
            "parameters":{"session":{"kind":"text","cardinality":"one"}},
            "output_specs":[{"path":"response.body"}], "standalone_outputs":{}
        });
        let node = serde_json::json!({"flags":[]});
        let parameters =
            serde_json::Map::from_iter([("session".into(), Value::String("shopping".into()))]);
        let argv = standalone_arguments(
            &operation,
            &node,
            &parameters,
            &BTreeSet::new(),
            Some("/run/thot/outputs/attempts/abc"),
        )
        .unwrap();
        let session = argv
            .windows(2)
            .position(|pair| pair == ["--session_dir", "/work/student/.thot/http-sessions"])
            .unwrap();
        let output = argv
            .windows(2)
            .position(|pair| pair == ["--output_dir", "/run/thot/outputs/attempts/abc"])
            .unwrap();
        assert!(session < output);

        let parameters = serde_json::Map::new();
        let argv = standalone_arguments(
            &operation,
            &node,
            &parameters,
            &BTreeSet::new(),
            Some("/run/thot/outputs/attempts/abc"),
        )
        .unwrap();
        assert!(!argv.iter().any(|arg| arg == "--session_dir"));
    }

    #[test]
    fn nonzero_child_does_not_block_independent_bash_nodes() {
        let results = BTreeMap::from([
            ("transfer-script".into(), true),
            ("divide-by-zero".into(), false),
        ]);
        assert_eq!(
            prerequisite_failure(
                &[serde_json::json!({"test":"transfer-script"})],
                &results,
                &BTreeMap::new()
            ),
            None
        );
        assert!(
            prerequisite_failure(
                &[serde_json::json!({"test":"divide-by-zero"})],
                &results,
                &BTreeMap::new()
            )
            .unwrap()
            .contains("divide-by-zero")
        );
    }
    #[test]
    fn availability_and_node_success_have_separate_gates() {
        let available = BTreeMap::from([("script".into(), serde_json::json!({"available":true}))]);
        assert_eq!(
            prerequisite_failure(
                &[serde_json::json!({"delivery":"script"})],
                &BTreeMap::new(),
                &available
            ),
            None
        );
        assert!(
            prerequisite_failure(
                &[serde_json::json!({"test":"acquire-script"})],
                &BTreeMap::new(),
                &available
            )
            .is_some()
        );
    }

    #[test]
    fn data_operations_accept_completed_nonzero_sources_but_not_runner_failures() {
        let prerequisites = [serde_json::json!({"test":"source"})];
        let results = BTreeMap::from([("source".into(), false)]);
        let observations = BTreeMap::from([(
            "source".into(),
            serde_json::json!({"status":"completed","exit_code":101}),
        )]);
        assert_eq!(
            prerequisite_failure_for_results(
                &prerequisites,
                &results,
                &BTreeMap::new(),
                &observations
            ),
            None
        );
        let observations = BTreeMap::from([(
            "source".into(),
            serde_json::json!({"status":"platform_error","exit_code":101}),
        )]);
        assert!(
            prerequisite_failure_for_results(
                &prerequisites,
                &results,
                &BTreeMap::new(),
                &observations
            )
            .is_some()
        );
    }
    #[test]
    fn retry_only_transport_failures_and_never_student_status_or_integrity_errors() {
        assert!(retryable("agent transport: Connection reset"));
        for reason in [
            "exit 75",
            "exit 99",
            "retained delivery digest mismatch",
            "missing",
            "invalid input",
            "permission denied",
        ] {
            assert!(!retryable(reason));
        }
    }
}

fn verify_retained_delivery(acquired: &Value, deadline: Instant) -> Result<File> {
    let path = acquired["path"].as_str().ok_or("staging handle missing")?;
    let bytes = acquired["bytes"].as_u64().ok_or("staged size missing")?;
    let hash = acquired["sha256"].as_str().ok_or("staged digest missing")?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() != bytes {
        return Err("retained delivery type or size mismatch".into());
    }
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut size = 0u64;
    loop {
        if Instant::now() >= deadline {
            return Err(
                "input transfer deadline exceeded while verifying retained delivery".into(),
            );
        }
        let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        size += count as u64;
        if size > bytes {
            break;
        }
        digest.update(&buffer[..count]);
    }
    if size != bytes || format!("{:x}", digest.finalize()) != hash {
        return Err("retained delivery digest mismatch".into());
    }
    Ok(file)
}

#[allow(clippy::too_many_arguments)] // Transfer policy and identity are frozen at each caller.
fn stage_delivery(
    session: &mut dyn Guest,
    acquired: &Value,
    delivery: &str,
    deadline: Instant,
    transfer_timeout_seconds: u64,
    is_directory: bool,
    max_bytes: u64,
    max_files: u64,
) -> Result<String> {
    let deadline = deadline.min(Instant::now() + Duration::from_secs(transfer_timeout_seconds));
    let mut file = verify_retained_delivery(acquired, deadline)?;
    file.rewind().map_err(|error| error.to_string())?;
    let bytes = acquired["bytes"].as_u64().ok_or("staged size missing")?;
    let hash = acquired["sha256"].as_str().ok_or("staged digest missing")?;
    let target = format!(
        "/work/.thot/inputs/{}",
        crate::sandbox_repository::on_demand::encode_id(delivery)
    );
    let destination = if is_directory {
        format!("{target}.tar")
    } else {
        target.clone()
    };
    thot_core::sandbox_transfer::stage_stream(
        session.channel(),
        file,
        &destination,
        bytes,
        hash,
        deadline,
    )?;
    if is_directory {
        let request = AgentRequest::ExtractDirectoryInput(ExtractDirectoryInputRequest {
            archive_path: destination,
            target_path: target.clone(),
            expected_sha256: hash.into(),
            max_bytes,
            max_files,
        });
        write_frame(session.channel(), &request).map_err(|error| error.to_string())?;
        match read_frame::<_, AgentResponse>(session.channel())
            .map_err(|error| error.to_string())?
        {
            AgentResponse::DirectoryInputStaged { path, sha256 }
                if path == target && sha256 == hash => {}
            _ => return Err("guest did not acknowledge the verified directory input".into()),
        }
    }
    Ok(target)
}

#[cfg(test)]
mod scheduler_tests;

/// Limit the copy of the output and files of a test that has ended.
fn output_collection_deadline() -> Instant {
    // The catalog caps one attempt's declared transfer at 64 MiB.
    Instant::now() + Duration::from_secs(120)
}

#[cfg(test)]
mod selected_results_tests {
    use super::*;

    #[test]
    fn selected_fixture_is_ordered_limited_and_versioned() {
        let plan = serde_json::json!({"nodes":[{"id":"first"},{"id":"other"},{"id":"second"},{"id":"aggregate"}]});
        let node =
            serde_json::json!({"id":"aggregate","requires":[{"test":"second"},{"test":"first"}]});
        let parameters = serde_json::json!({"tests":["second","first"]});
        let committed = BTreeMap::from([
            (
                "first".into(),
                serde_json::json!({"test_id":"first","status":"completed","exit_code":101,"stdout":"observed","stderr":"","stdout_truncated":false,"stderr_truncated":false}),
            ),
            (
                "other".into(),
                serde_json::json!({"test_id":"other","status":"completed","exit_code":0,"stdout":"unrelated","stderr":"","stdout_truncated":false,"stderr_truncated":false}),
            ),
            (
                "second".into(),
                serde_json::json!({"test_id":"second","status":"completed","exit_code":0,"stdout":"later","stderr":"","stdout_truncated":false,"stderr_truncated":false}),
            ),
        ]);
        let result = selected_results_fixture(
            &plan,
            &node,
            "aggregate",
            parameters.as_object().unwrap(),
            &committed,
        )
        .unwrap();
        let fixture: Value = serde_json::from_slice(&result).unwrap();
        assert_eq!(fixture["schema_version"], 1);
        assert_eq!(fixture["observations"][0]["test_id"], "first");
        assert_eq!(fixture["observations"][0]["exit_code"], 101);
        assert_eq!(fixture["observations"][1]["test_id"], "second");
        assert_eq!(fixture["observations"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn selected_fixture_rejects_missing_future_and_unrequired_sources() {
        let plan = serde_json::json!({"nodes":[{"id":"first"},{"id":"aggregate"},{"id":"future"}]});
        let parameters = serde_json::json!({"tests":["future"]});
        let node = serde_json::json!({"id":"aggregate","requires":[{"test":"future"}]});
        assert!(
            selected_results_fixture(
                &plan,
                &node,
                "aggregate",
                parameters.as_object().unwrap(),
                &BTreeMap::new()
            )
            .unwrap_err()
            .contains("missing, future, or uncommitted")
        );
        let parameters = serde_json::json!({"tests":["first"]});
        let node = serde_json::json!({"id":"aggregate","requires":[]});
        let committed = BTreeMap::from([("first".into(), serde_json::json!({"test_id":"first"}))]);
        assert!(
            selected_results_fixture(
                &plan,
                &node,
                "aggregate",
                parameters.as_object().unwrap(),
                &committed
            )
            .unwrap_err()
            .contains("declared predecessor")
        );
    }
}

#[cfg(test)]
mod student_input_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn standalone_student_inputs_remain_text_until_the_test_parses_them() {
        let bindings = json!({"base_url":{"student_property":"api"},"limit":{"student_property":"n"},"flag":{"student_property":"b"}});
        let operation = json!({"interface":"single_v1","parameters":{"base_url":{"kind":"text","required":true},"limit":{"kind":"integer","minimum":1,"maximum":10},"flag":{"kind":"boolean"}}});
        let mut student =
            json!({"properties":{"api":"https://demo.example.invalid/prod","n":"007","b":"false"}});
        let resolved = student_bindings(&bindings, &operation, &student).unwrap();
        assert_eq!(resolved["limit"]["text"][0], "007");
        assert_eq!(resolved["flag"]["text"][0], "false");
        assert_eq!(
            resolved["base_url"]["text"][0],
            "https://demo.example.invalid/prod"
        );
        for (field, value) in [("api", "ftp://example.invalid"), ("n", "11"), ("b", "no")] {
            let mut invalid = student.clone();
            invalid["properties"][field] = json!(value);
            assert!(student_bindings(&bindings, &operation, &invalid).is_ok());
        }
        student["properties"]["api"] = json!("  malformed URL/  ");
        assert_eq!(
            student_bindings(&bindings, &operation, &student).unwrap()["base_url"]["text"][0],
            "  malformed URL/  "
        );
        student["properties"]["api"] = Value::Null;
        assert!(
            student_bindings(&bindings, &operation, &student)
                .unwrap_err()
                .contains("missing student input api")
        );

        let optional = json!({"url":{"student_property":"optional_url"}});
        let operation = json!({"parameters":{"url":{"kind":"text","required":false}}});
        assert_eq!(
            student_bindings(&optional, &operation, &json!({"properties":{}})).unwrap(),
            json!({})
        );
    }
}
