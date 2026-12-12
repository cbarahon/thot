use std::{env, fs, process};
use thot_core::sandbox_protocol::{
    ALPINE_LEGACY_PROTOCOL_VERSION, ALPINE_NATIVE_TARGET, ALPINE_PROTOCOL_VERSION,
    ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION, ALPINE_VIRTIOFS_PROTOCOL_VERSION, AcknowledgeResult,
    AgentRequest, AgentResponse, HandshakeResponse, read_frame, write_frame,
};

mod capture;
mod executor;
mod native_plan;
mod virtiofs;
mod vsock;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    if args.get(1).is_some_and(|arg| arg == "--version") {
        println!(
            "{} protocol={}",
            env!("CARGO_PKG_VERSION"),
            ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION
        );
        return Ok(());
    }
    if args.len() != 6 {
        eprintln!(
            "Usage: {} <host-cid> <port> <token> <run-id> <student-unit-id>",
            args[0]
        );
        process::exit(64);
    }
    let host_cid: u32 = args[1].parse()?;
    let port: u32 = args[2].parse()?;
    let token_path = &args[3];
    let token_metadata = fs::metadata(token_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if token_metadata.permissions().mode() & 0o077 != 0 {
            return Err("agent session secret must be readable only by its owner".into());
        }
    }
    let token = fs::read_to_string(token_path)?.trim().to_owned();
    let run_id = args[4].clone();
    let unit_id = args[5].clone();
    let mut stream = vsock::connect_to_vsock(host_cid, port)?;
    let mut staging = executor::StageStore::new();
    let mut exchange_ready = false;
    let mut negotiated = None;
    let mut plan = native_plan::NativePlan::default();
    let mut pending_ack: Option<(String, Option<String>)> = None;
    let mut last_ack: Option<(String, Option<String>)> = None;

    loop {
        let request: AgentRequest = read_frame(&mut stream)?;
        if negotiated.is_none() && !matches!(&request, AgentRequest::Handshake(_)) {
            return Err("agent request before authentication".into());
        }
        if negotiated == Some(ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION)
            && !exchange_ready
            && matches!(
                &request,
                AgentRequest::OfferModules(_)
                    | AgentRequest::ExecuteTask(_)
                    | AgentRequest::ExecuteTaskWithProgress(_)
            )
        {
            return Err("verified virtiofs exchange required before launch".into());
        }
        if pending_ack.is_some() && !matches!(&request, AgentRequest::Acknowledge(_)) {
            return Err(
                "protocol v5 requires durable host acknowledgement before the next task".into(),
            );
        }
        let v3 = negotiated.is_some_and(|version| version >= ALPINE_PROTOCOL_VERSION);
        let response = match request {
            AgentRequest::AcquireDelivery {
                task_id,
                delivery,
                source,
            } => AgentResponse::AcquisitionRequested {
                task_id,
                delivery,
                source,
                run_id: run_id.clone(),
                student_id: unit_id.clone(),
            },
            AgentRequest::ReadCapture {
                capture_id,
                stderr,
                offset,
            } => capture::read(&capture_id, stderr, offset)?,

            AgentRequest::Handshake(handshake) => {
                if negotiated.is_some()
                    || !matches!(
                        handshake.protocol_version,
                        ALPINE_LEGACY_PROTOCOL_VERSION
                            | ALPINE_PROTOCOL_VERSION
                            | ALPINE_VIRTIOFS_PROTOCOL_VERSION
                            | ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION
                    )
                    || handshake.run_id != run_id
                    || handshake.student_unit_id != unit_id
                    || handshake.expected_peer_cid != "2"
                    || !constant_time_eq(handshake.secret.as_bytes(), token.as_bytes())
                {
                    return Err("invalid or out-of-scope handshake".into());
                }
                negotiated = Some(handshake.protocol_version);
                AgentResponse::Handshake(HandshakeResponse {
                    protocol_version: handshake.protocol_version,
                    supported_versions: vec![
                        ALPINE_LEGACY_PROTOCOL_VERSION,
                        ALPINE_PROTOCOL_VERSION,
                        ALPINE_VIRTIOFS_PROTOCOL_VERSION,
                        ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION,
                    ],
                    nonce: handshake.nonce,
                    secret: String::new(),
                    capabilities: executor::capabilities(),
                    native_target: (handshake.protocol_version >= ALPINE_PROTOCOL_VERSION)
                        .then(|| ALPINE_NATIVE_TARGET.into()),
                })
            }
            AgentRequest::PrepareExchange(descriptor)
                if negotiated
                    .is_some_and(|version| version >= ALPINE_VIRTIOFS_PROTOCOL_VERSION) =>
            {
                match virtiofs::mount_exchange(descriptor, &run_id, &unit_id) {
                    Ok(ready) => {
                        exchange_ready = true;
                        AgentResponse::ExchangeReady(ready)
                    }
                    Err(message) => protocol_error(&message),
                }
            }
            AgentRequest::PrepareExchange(_) => {
                return Err("virtiofs exchange requires protocol 4".into());
            }
            AgentRequest::OfferModules(offer) if v3 => {
                match plan.offer(offer, &run_id, &unit_id, &executor::capabilities()) {
                    Ok((digest, missing)) => AgentResponse::ModuleNeed {
                        plan_sha256: digest.into(),
                        missing,
                    },
                    Err(message) => protocol_error(message),
                }
            }
            AgentRequest::SealModules { plan_sha256 } if v3 => match plan.seal(&plan_sha256) {
                Ok(()) => AgentResponse::ModulesReady { plan_sha256 },
                Err(message) => protocol_error(message),
            },
            AgentRequest::OfferModules(_) | AgentRequest::SealModules { .. } => {
                return Err("native module offers require protocol 3".into());
            }
            AgentRequest::ExecuteTaskWithProgress(task) => {
                if task.run_id != run_id || task.student_unit_id != unit_id {
                    return Err("test task is outside the authenticated clone".into());
                }
                if v3 {
                    plan.check_task(&task)?;
                }
                let id = task.task_id.clone();
                let started = std::time::Instant::now();
                let execution = executor::execute_task(task);
                tokio::pin!(execution);
                loop {
                    tokio::select! {
                        result=&mut execution => break AgentResponse::ExecuteTaskResult(result?),
                        _=tokio::time::sleep(std::time::Duration::from_secs(5)) => {
                            write_frame(&mut stream,&AgentResponse::TaskProgress{task_id:id.clone(),elapsed_seconds:started.elapsed().as_secs()})?;
                        }
                    }
                }
            }
            AgentRequest::ExecuteTask(task) => {
                if task.run_id != run_id || task.student_unit_id != unit_id {
                    return Err("test task is outside the authenticated clone".into());
                }
                if v3 {
                    plan.check_task(&task)?;
                }
                AgentResponse::ExecuteTaskResult(executor::execute_task(task).await?)
            }
            AgentRequest::InstallPackage(task) => {
                AgentResponse::InstallPackageResult(executor::install_package(task).await)
            }
            AgentRequest::Sync(task) => AgentResponse::SyncResult(executor::sync(task).await),
            AgentRequest::Acknowledge(task) => {
                let expected_manifest = task.output_manifest_sha256.clone();
                if negotiated == Some(ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION) {
                    let acknowledgement = (task.task_id.clone(), expected_manifest.clone());
                    let duplicate = last_ack.as_ref() == Some(&acknowledgement);
                    if !duplicate && pending_ack.as_ref() != Some(&acknowledgement) {
                        return Err("task acknowledgement does not match pending result".into());
                    }
                    if task.run_id != run_id || task.student_unit_id != unit_id {
                        return Err("task acknowledgement is outside the authenticated unit".into());
                    }
                    if !duplicate {
                        let output_dir = format!("/run/thot/outputs/attempts/{}", task.task_id);
                        if std::path::Path::new(&output_dir).exists() {
                            fs::remove_dir_all(&output_dir)?;
                        }
                        let attempts = std::path::Path::new("/run/thot/outputs/attempts");
                        if attempts.exists() && fs::read_dir(attempts)?.next().is_none() {
                            fs::remove_dir(attempts)?;
                        }
                        pending_ack = None;
                        last_ack = Some(acknowledgement);
                    }
                }
                AgentResponse::AcknowledgeResult(AcknowledgeResult {
                    task_id: task.task_id,
                    exit_code: Some(0),
                    stdout: String::new(),
                    stderr: String::new(),
                    diagnostics: String::new(),
                    elapsed_ms: 0,
                    timed_out: false,
                    truncated: false,
                    output_manifest_sha256: expected_manifest,
                })
            }
            AgentRequest::StageFileChunk(chunk) => {
                if v3 {
                    plan.check_chunk(&chunk)?;
                }
                AgentResponse::StageFileChunkResult(staging.stage(chunk)?)
            }
        };
        if negotiated == Some(ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION)
            && let AgentResponse::ExecuteTaskResult(result) = &response
        {
            pending_ack = Some((
                result.task_id.clone(),
                result
                    .output_manifest
                    .as_ref()
                    .map(|manifest| manifest.sha256.clone()),
            ));
        }
        write_frame(&mut stream, &response)?;
    }
}

fn protocol_error(message: &str) -> AgentResponse {
    AgentResponse::ProtocolError(thot_core::sandbox_protocol::ProtocolErrorResponse {
        error_message: message.into(),
    })
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    let max = left.len().max(right.len());
    for index in 0..max {
        difference |= usize::from(*left.get(index).unwrap_or(&0) ^ *right.get(index).unwrap_or(&0));
    }
    difference == 0
}
