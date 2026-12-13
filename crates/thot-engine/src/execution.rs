//! Sequential execution of a frozen on-demand plan.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
use crate::{
    control::{self, Active, AgentOwnership, Command},
    sandbox_repository::on_demand::{AttemptCommit, NodeProgress},
};
use chrono::Utc;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use thot_core::{
    native_test::{AttemptKey, CaptureOptions, TestRequest},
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
#[allow(clippy::too_many_arguments)] // Immutable worker inputs cross the async/blocking boundary together.
/// Execute a frozen run using its selected provider and previously committed history.
///
/// # Parameters
/// - `plan`: immutable frozen plan snapshot.
/// - `provider`: provider registry used for the selected platform lifecycle.
/// - `configuration`: resolved provider configuration from the frozen plan.
/// - `active`: run identity and repository paths.
/// - `runtime`: private host runtime directory.
/// - `cache`: shared immutable provider cache directory.
/// - `running`: cancellation and execution state shared with the supervisor.
/// - `history`: previously committed student and test results for recovery.
/// - `progress`: callback invoked after each committed unit of work.
pub fn execute(
    plan: Value,
    provider: Arc<dyn SandboxProvider>,
    configuration: ProviderConfiguration,
    active: Active,
    runtime: PathBuf,
    cache: PathBuf,
    running: Arc<Running>,
    history: crate::recovery::History,
    progress: impl Fn(usize),
) -> Result<bool> {
    let source = &plan["plan"];
    let transfer_timeout = source["settings"]["runtime"]["transfer_timeout_seconds"]
        .as_u64()
        .ok_or("transfer timeout missing")?;
    let mut baseline = None;
    let mut completed = history.committed;
    let mut infrastructure = Vec::new();
    let mut ownership = AgentOwnership {
        runtime: runtime.clone(),
        run_id: active.run_id.clone(),
    };
    for student in source["students"]
        .as_array()
        .ok_or("frozen students missing")?
    {
        if running.cancel.load(Ordering::SeqCst) {
            return Ok(false);
        }
        let id = student["student_id"].as_str().ok_or("student ID missing")?;
        let previous = history.students.get(id);
        let resume = previous
            .map(|student| crate::recovery::resume_steps(source, student))
            .transpose()?
            .unwrap_or_else(|| {
                vec![
                    crate::recovery::ResumeStep::Execute;
                    source["nodes"].as_array().map_or(0, Vec::len)
                ]
            });
        let elapsed = previous
            .and_then(|student| student.tests.values().flatten().map(|a| a.started_at).min())
            .map(|start| Utc::now().signed_duration_since(start).num_seconds().max(0) as u64)
            .unwrap_or(0);
        let student_deadline = Instant::now()
            + Duration::from_secs(
                source["settings"]["platform"]["student_timeout_seconds"]
                    .as_u64()
                    .ok_or("student timeout missing")?
                    .saturating_sub(elapsed),
            );
        let mut guest: Option<Box<dyn Guest>> = None;
        let mut results: BTreeMap<String, bool> = BTreeMap::new();
        let mut available = previous
            .map(|student| crate::recovery::retained(&active.run, student))
            .transpose()?
            .unwrap_or_default();
        let mut transferred: BTreeMap<String, String> = BTreeMap::new();
        let mut modules_ready = false;
        let student_result: Result<()> = (|| {
            for (node_index, node) in source["nodes"]
                .as_array()
                .ok_or("nodes missing")?
                .iter()
                .enumerate()
            {
                if running.cancel.load(Ordering::SeqCst) {
                    return Ok(());
                }
                let test = node["id"].as_str().ok_or("node ID missing")?;
                let operation = node["operation"].as_str().ok_or("operation missing")?;
                let prerequisites = node["requires"].as_array().ok_or("prerequisites missing")?;
                let prior =
                    previous.and_then(|student| crate::recovery::latest_attempt(student, test));
                if let Some(prior) = prior
                    && resume.get(node_index) == Some(&crate::recovery::ResumeStep::Reuse)
                {
                    results.insert(
                        test.into(),
                        crate::sandbox_requirements::successful(&prior.outcome, prior.exit_code),
                    );
                    if matches!(
                        prior.outcome.as_str(),
                        "platform_error" | "timed_out" | "inaccessible" | "invalid_input"
                    ) {
                        infrastructure.push(format!("{id}/{test}: {}", prior.outcome));
                    }
                    continue;
                }
                let start_attempt = prior.map(|a| a.number + 1).unwrap_or(1);
                let blocked_reason = prerequisite_failure(prerequisites, &results, &available);
                let blocked = blocked_reason.is_some();
                let retries = node["settings"]["retries"]
                    .as_u64()
                    .ok_or("retry budget missing")? as u32;
                let mut success = false;
                let mut node_deadline = None;
                let failures = previous
                    .and_then(|s| s.tests.get(test))
                    .map(|a| a.iter().filter(|a| a.outcome == "platform_error").count() as u32)
                    .unwrap_or(0);
                let retries = retries.saturating_sub(failures);
                for attempt in start_attempt..=start_attempt + retries {
                    let started_at = Utc::now();
                    let mut deadline = node_deadline.unwrap_or(student_deadline);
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
                    let mut observation = Observation::default();
                    let outcome = if blocked {
                        "blocked".to_owned()
                    } else {
                        let action = (|| -> Result<()> {
                            if Instant::now() >= deadline {
                                return Err("node deadline exceeded".into());
                            }
                            if baseline.is_none() {
                                let mut config = configuration.clone();
                                config.preparation_timeout_seconds = config
                                    .preparation_timeout_seconds
                                    .min(remaining(student_deadline)?);
                                baseline = Some(
                                    provider.prepare(
                                        &config,
                                        &cache,
                                        &PreparationContext {
                                            run_id: active.run_id.clone(),
                                            project_id: source["project_id"]
                                                .as_str()
                                                .unwrap_or_default()
                                                .into(),
                                            platform_id: source["platform_id"]
                                                .as_str()
                                                .unwrap_or_default()
                                                .into(),
                                            run_runtime: active.run.join("runtime"),
                                            cancel: running.cancel.clone(),
                                        },
                                        &mut ownership,
                                    )?,
                                );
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
                                        baseline.as_ref().unwrap(),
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
                            deadline = *node_deadline.get_or_insert_with(|| {
                                (Instant::now()
                                    + Duration::from_secs(
                                        node["settings"]["timeout_seconds"].as_u64().unwrap(),
                                    ))
                                .min(student_deadline)
                            });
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
                                        let staged_path = PathBuf::from(
                                            result["path"]
                                                .as_str()
                                                .ok_or("host staging handle missing")?,
                                        );
                                        let input =
                                            thot_core::sandbox_contracts::provider::VerifiedInput {
                                                staged_path,
                                                delivery_id: delivery.into(),
                                                sha256: result["sha256"]
                                                    .as_str()
                                                    .ok_or("verified intake digest missing")?
                                                    .into(),
                                                bytes: result["bytes"]
                                                    .as_u64()
                                                    .ok_or("verified intake size missing")?,
                                            };
                                        let guest_input = session.publish_input(
                                            &input,
                                            deadline.min(
                                                Instant::now()
                                                    + Duration::from_secs(transfer_timeout),
                                            ),
                                        )?;
                                        result["guest_path"] = serde_json::Value::String(
                                            guest_input.path.to_string_lossy().into_owned(),
                                        );
                                    }
                                    observation.stdout = serde_json::to_vec(&result)
                                        .map_err(|error| error.to_string())?;
                                    if result["available"] != true {
                                        observation.outcome = Some(
                                            result["outcome"]
                                                .as_str()
                                                .unwrap_or("platform_error")
                                                .into(),
                                        );
                                    }
                                    if result["reason"] == "acquisition timed out" {
                                        observation.outcome = Some("timed_out".into());
                                    }
                                    observation.retryable =
                                        result["reason"].as_str().is_some_and(retryable);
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
                                    )?;
                                    transferred.insert(delivery.into(), destination);
                                }
                                "delivery/release" => {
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
                                        final_guest.detach_inputs(deadline)?;
                                        final_guest.close(&mut ownership)?;
                                    }
                                    *running.channel.lock().unwrap() = None;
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
                                }
                                "bash/run" => {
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
                                        )?;
                                        transferred.insert(delivery.into(), destination);
                                    }
                                    let script = transferred
                                        .get(delivery)
                                        .ok_or("script has no verified guest handle")?;
                                    let module = &source["operations"]["bash/run"]["binary"];
                                    let module_path = PathBuf::from(
                                        source["catalog_root"]
                                            .as_str()
                                            .ok_or("installed catalog root missing")?,
                                    )
                                    .join(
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
                                    let capabilities = vec![
                                        PlatformCapability {
                                            id: "module.linux-x86_64-elf".into(),
                                            version: 1,
                                        },
                                        PlatformCapability {
                                            id: "module.native-args-context".into(),
                                            version: 1,
                                        },
                                    ];
                                    let offer = OfferedOperation {
                                        test_id: test.into(),
                                        operation: operation.into(),
                                        module_id: "thot-test-bash".into(),
                                        version: configuration.build.clone(),
                                        manifest_sha256: digest.into(),
                                        executable_sha256: digest.into(),
                                        length: blob.len() as u64,
                                        capabilities: capabilities.clone(),
                                        output_specs: vec![],
                                    };
                                    let module_path = offer.guest_path();
                                    if !modules_ready {
                                        session.negotiate_modules(
                                            ModuleOffer {
                                                run_id: active.run_id.clone(),
                                                unit_id: id.into(),
                                                target: ALPINE_NATIVE_TARGET.into(),
                                                process_abi: thot_core::native_test::PROCESS_ABI,
                                                operations: source["nodes"]
                                                    .as_array()
                                                    .unwrap()
                                                    .iter()
                                                    .filter(|node| node["operation"] == "bash/run")
                                                    .map(|node| {
                                                        let mut offered = offer.clone();
                                                        offered.test_id =
                                                            node["id"].as_str().unwrap().into();
                                                        offered
                                                    })
                                                    .collect(),
                                            },
                                            &BTreeMap::from([(digest.into(), blob)]),
                                            deadline,
                                        )?;
                                        modules_ready = true;
                                    }
                                    let stdout_limit = node["settings"]["stdout_bytes"]
                                        .as_u64()
                                        .ok_or("stdout limit missing")?
                                        as usize;
                                    let stderr_limit = node["settings"]["stderr_bytes"]
                                        .as_u64()
                                        .ok_or("stderr limit missing")?
                                        as usize;
                                    let request = TestRequest {
                                        capture: Some(CaptureOptions {
                                            stdout_bytes: stdout_limit,
                                            stderr_bytes: stderr_limit,
                                            timeout_ms: deadline.saturating_duration_since(Instant::now()).as_millis().saturating_sub(100).max(1) as u64,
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
                                            cpu_time_limit: remaining(deadline)? as u64,
                                            memory_limit: u64::from(configuration.memory_mib)
                                                * 1024
                                                * 1024,
                                            output_limits: StreamOutputLimits {
                                                stdout: stdout_limit,
                                                stderr: stderr_limit,
                                            },
                                        },
                                        timeout: remaining(deadline)?.saturating_add(2),
                                        stdout_limit,
                                        stderr_limit,
                                        is_preparation: false,
                                        module: Some(ModuleLaunch {
                                            module_id: "thot-test-bash".into(),
                                            version: configuration.build.clone(),
                                            package_sha256: digest.into(),
                                            package_path: module_path,
                                            capabilities,
                                        }),
                                    };
                                    write_frame(
                                        session.channel(),
                                        &AgentRequest::ExecuteTaskWithProgress(task),
                                    )
                                    .map_err(|error| error.to_string())?;
                                    // Execution keeps its original deadline. Allow bounded collection
                                    // after the module has killed the child and sealed its streams.
                                    let collection_deadline = collection_deadline(deadline);
                                    let result = loop {
                                        socket_deadline(
                                            session.channel(),
                                            remaining(collection_deadline)?,
                                        )?;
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
                                    if let Some(capture) = result.capture {
                                        if capture.stdout_bytes > stdout_limit as u64
                                            || capture.stderr_bytes > stderr_limit as u64
                                        {
                                            return Err(
                                                "raw capture exceeds frozen stream limits".into()
                                            );
                                        }
                                        observation.stdout = pull_capture(
                                            session,
                                            &capture,
                                            false,
                                            collection_deadline,
                                        )?;
                                        observation.stderr = pull_capture(
                                            session,
                                            &capture,
                                            true,
                                            collection_deadline,
                                        )?;
                                        observation.stdout_truncated = capture.stdout_truncated;
                                        observation.stderr_truncated = capture.stderr_truncated;
                                    } else if !result.platform_error {
                                        return Err("Bash result has no raw capture".into());
                                    }
                                    if result.platform_error {
                                        observation.retryable = retryable(&result.diagnostics);
                                        observation.stderr = result.diagnostics.into_bytes();
                                    }
                                }
                                _ => return Err("unsupported frozen operation".into()),
                            }
                            Ok(())
                        })();
                        match action {
                            Ok(()) if Instant::now() >= deadline => "timed_out".into(),
                            Ok(()) => observation.outcome.clone().unwrap_or("completed".into()),
                            Err(error) => {
                                observation.retryable = retryable(&error);
                                let timed_out = Instant::now() >= deadline
                                    || error.starts_with("input transfer deadline exceeded");
                                observation.stderr = error.into_bytes();
                                if running.cancel.load(Ordering::SeqCst) {
                                    "cancelled".into()
                                } else if timed_out {
                                    "timed_out".into()
                                } else {
                                    "platform_error".into()
                                }
                            }
                        }
                    };
                    let retry = outcome == "platform_error"
                        && observation.retryable
                        && attempt - start_attempt < retries
                        && !running.cancel.load(Ordering::SeqCst);
                    success =
                        crate::sandbox_requirements::successful(&outcome, observation.exit_code);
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
                                exit_code: observation.exit_code,
                                stdout: observation.stdout,
                                stderr: observation.stderr,
                                stdout_truncated: observation.stdout_truncated,
                                stderr_truncated: observation.stderr_truncated,
                                evaluation: serde_yaml::Value::Null,
                            },
                        },
                    )?;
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
                        if matches!(
                            outcome.as_str(),
                            "platform_error" | "inaccessible" | "invalid_input" | "timed_out"
                        ) {
                            infrastructure.push(format!("{id}/{test}: {outcome}"));
                        }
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
        return Ok(false);
    }
    if !infrastructure.is_empty() {
        return Err(infrastructure.join("\n"));
    }
    Ok(true)
}
#[derive(Default)]
struct Observation {
    retryable: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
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

fn retryable(error: &str) -> bool {
    [
        "agent transport:",
        "Resource temporarily unavailable",
        "Connection reset",
        "Connection refused",
        "Broken pipe",
        "Input/output error",
        "guest agent did not connect over VSOCK",
        "502 Bad Gateway",
        "503 Service Unavailable",
    ]
    .iter()
    .any(|cause| error.contains(cause))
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
#[cfg(test)]
mod tests {
    use super::*;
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

fn stage_delivery(
    session: &mut dyn Guest,
    acquired: &Value,
    delivery: &str,
    deadline: Instant,
    transfer_timeout_seconds: u64,
) -> Result<String> {
    let deadline = deadline.min(Instant::now() + Duration::from_secs(transfer_timeout_seconds));
    let path = Path::new(acquired["path"].as_str().ok_or("staging handle missing")?);
    let bytes = acquired["bytes"].as_u64().ok_or("staged size missing")?;
    let hash = acquired["sha256"].as_str().ok_or("staged digest missing")?;
    let mut digest = Sha256::new();
    let size = std::io::copy(
        &mut File::open(path).map_err(|error| error.to_string())?,
        &mut digest,
    )
    .map_err(|error| error.to_string())?;
    if size != bytes || format!("{:x}", digest.finalize()) != hash {
        return Err("retained delivery digest mismatch".into());
    }
    let destination = format!(
        "/work/.thot/inputs/{}",
        crate::sandbox_repository::on_demand::encode_id(delivery)
    );
    thot_core::sandbox_transfer::stage_stream(
        session.channel(),
        File::open(path).map_err(|error| error.to_string())?,
        &destination,
        bytes,
        hash,
        deadline,
    )?;
    Ok(destination)
}

#[cfg(test)]
mod scheduler_tests;

fn collection_deadline(execution_deadline: Instant) -> Instant {
    execution_deadline + Duration::from_secs(2)
}
