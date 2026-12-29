//! Purpose: Authenticate Thot's in-guest protocol endpoint for Alpine and Debian KVM providers.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-14.
use std::{env, fs};
use thot_core::sandbox_protocol::*;

/// Wait up to 30 seconds for a default route and a name server.
fn guest_network_ready() -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        let route = std::process::Command::new("ip")
            .args(["route", "show", "default"])
            .output();
        let resolver = fs::read_to_string("/etc/resolv.conf");
        if route.is_ok_and(|output| output.status.success() && !output.stdout.is_empty())
            && resolver.is_ok_and(|text| text.lines().any(|line| line.starts_with("nameserver ")))
        {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    false
}
mod capture;
mod executor;
mod layout;
mod native_plan;
mod output;
mod virtiofs;
mod vsock;
#[tokio::main]
/// Authenticate the host session and serve framed guest-agent requests.
///
/// # Parameters
/// This process entry point accepts no Rust parameters; the host supplies its session identity as arguments.
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().collect::<Vec<_>>();
    if args.get(1).is_some_and(|a| a == "--version") {
        println!(
            "{} protocol={}",
            env!("CARGO_PKG_VERSION"),
            ALPINE_PROTOCOL_VERSION
        );
        return Ok(());
    }
    if args.get(1).is_some_and(|mode| mode == "local") {
        let [_, _, root, secret, run, student] = args.as_slice() else {
            return Err("usage: agent local FOLDER SECRET RUN STUDENT".into());
        };
        layout::use_folder(std::path::Path::new(root))?;
        executor::configure_provider("local")?;
        let token = read_secret(secret)?;
        let result = serve(inherited_socket()?, &token, run, student).await;
        // The connection ends when the engine closes it, cancels the run or dies.
        layout::stop_descendants();
        return result;
    }
    if args.len() != 6 && args.len() != 7 {
        return Err("usage: agent HOST_CID PORT SECRET RUN STUDENT [PROVIDER]".into());
    }
    executor::configure_provider(args.get(6).map(String::as_str).unwrap_or("kvm-alpine"))?;
    let token = read_secret(&args[3])?;
    let socket = vsock::connect_to_vsock(args[1].parse()?, args[2].parse()?)?;
    serve(socket, &token, &args[4], &args[5]).await
}

/// Read the secret of the session from a file that only this account can read.
fn read_secret(path: &str) -> Result<String, Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;
    if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
        return Err("agent session secret must be owner-only".into());
    }
    Ok(fs::read_to_string(path)?.trim().to_owned())
}

/// Take the connection that the engine gave as standard input, so that no test inherits it.
fn inherited_socket() -> std::io::Result<fs::File> {
    use std::os::fd::AsFd;
    let socket = std::io::stdin().as_fd().try_clone_to_owned()?;
    let nothing = fs::File::open("/dev/null")?;
    if unsafe { libc::dup2(std::os::fd::AsRawFd::as_raw_fd(&nothing), 0) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(socket.into())
}

/// Authenticate the engine and answer its requests until the connection ends.
///
/// # Parameters
/// - `socket`: connection with the engine.
/// - `token`: secret that the engine has to know.
/// - `run`, `student`: the only run and student that this agent accepts.
async fn serve(
    mut socket: fs::File,
    token: &str,
    run: &str,
    student: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut authenticated = false;
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut plan = native_plan::NativePlan::default();
    let mut staging = executor::StageStore::new();
    loop {
        let request: AgentRequest = read_frame(&mut socket)?;
        if !authenticated && !matches!(&request, AgentRequest::Handshake(_)) {
            return Err("request before authentication".into());
        }
        let response = match request {
            AgentRequest::Handshake(h) => {
                if authenticated
                    || h.protocol_version != ALPINE_PROTOCOL_VERSION
                    || h.run_id != run
                    || h.student_unit_id != student
                    || h.expected_peer_cid != "2"
                    || !constant_time_eq(h.secret.as_bytes(), token.as_bytes())
                {
                    return Err("invalid or out-of-scope handshake".into());
                }
                authenticated = true;
                AgentResponse::Handshake(HandshakeResponse {
                    protocol_version: ALPINE_PROTOCOL_VERSION,
                    supported_versions: vec![ALPINE_PROTOCOL_VERSION],
                    nonce: h.nonce,
                    secret: String::new(),
                    capabilities: executor::capabilities(),
                    native_target: Some(ALPINE_NATIVE_TARGET.into()),
                    guest_network_ready: h.wait_for_network.then(guest_network_ready),
                })
            }
            AgentRequest::AcquireDelivery {
                task_id,
                delivery,
                source,
            } => AgentResponse::AcquisitionRequested {
                task_id,
                delivery,
                source,
                run_id: run.to_owned(),
                student_id: student.to_owned(),
            },
            AgentRequest::PublishInput(input) => match virtiofs::publish_input(input, run, student)
            {
                Ok(response) => AgentResponse::InputMounted(response),
                Err(error) => protocol_error(&error),
            },
            AgentRequest::DetachInputs {
                run_id,
                student_unit_id,
            } if run_id == run && student_unit_id == student => match virtiofs::detach_inputs() {
                Ok(()) => AgentResponse::InputsDetached {
                    run_id,
                    student_unit_id,
                },
                Err(error) => protocol_error(&error),
            },
            AgentRequest::ReadCapture {
                capture_id,
                stderr,
                offset,
            } => capture::read(&capture_id, stderr, offset)?,
            AgentRequest::ReadOutput {
                output_id,
                path,
                offset,
                max_bytes,
            } => {
                plan.check_output(&output_id, &path, max_bytes)?;
                output::read(&output_id, &path, offset, max_bytes)?
            }
            AgentRequest::OfferModules(offer) => {
                match plan.offer(offer, run, student, &executor::capabilities()) {
                    Ok((digest, missing)) => AgentResponse::ModuleNeed {
                        plan_sha256: digest.into(),
                        missing,
                    },
                    Err(e) => protocol_error(e),
                }
            }
            AgentRequest::SealModules { plan_sha256 } => match plan.seal(&plan_sha256) {
                Ok(()) => AgentResponse::ModulesReady { plan_sha256 },
                Err(e) => protocol_error(e),
            },
            AgentRequest::StageFileChunk(chunk) => {
                plan.check_chunk(&chunk)?;
                AgentResponse::StageFileChunkResult(staging.stage(chunk)?)
            }
            AgentRequest::ExtractDirectoryInput(request) => {
                match executor::extract_directory_input(request) {
                    Ok((path, sha256)) => AgentResponse::DirectoryInputStaged { path, sha256 },
                    Err(error) => protocol_error(&error),
                }
            }
            AgentRequest::ExecuteTaskWithProgress(task) | AgentRequest::ExecuteTask(task) => {
                if task.run_id != run || task.student_unit_id != student {
                    return Err("task outside authenticated clone".into());
                }
                let standalone = plan.check_task(&task)?;
                plan.discard_standalone_evidence();
                let id = task.task_id.clone();
                let fallback = task.clone();
                let started = std::time::Instant::now();
                let progress = std::sync::Mutex::new(None);
                let execution = executor::execute_task(task, standalone, &progress);
                tokio::pin!(execution);
                let mut probes = tokio::time::interval(std::time::Duration::from_millis(250));
                let mut last_heartbeat = started;
                loop {
                    tokio::select! {
                        result = &mut execution => {
                            let result = execution_result(&fallback, result);
                            plan.complete_standalone(&fallback, &result);
                            break AgentResponse::ExecuteTaskResult(result);
                        }
                        _ = probes.tick() => {
                            check_peer(&socket)?;
                            if last_heartbeat.elapsed().as_secs() >= 5 {
                                write_frame(
                                    &mut socket,
                                    &AgentResponse::TaskProgress {
                                        task_id: id.clone(),
                                        elapsed_seconds: started.elapsed().as_secs(),
                                        message: progress.lock().expect("progress mutex poisoned").take(),
                                    },
                                )?;
                                last_heartbeat = std::time::Instant::now();
                            }
                        }
                    }
                }
            }
            _ => protocol_error(
                "retired protocol operation; only the on-demand Bash workflow is supported",
            ),
        };
        write_frame(&mut socket, &response)?;
    }
}
fn check_peer(socket: &fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let closed = libc::POLLRDHUP | libc::POLLHUP | libc::POLLERR;
    let mut descriptor = libc::pollfd {
        fd: socket.as_raw_fd(),
        events: closed,
        revents: 0,
    };
    if unsafe { libc::poll(&mut descriptor, 1, 0) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if descriptor.revents & closed != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionAborted,
            "guest channel closed",
        ));
    }
    Ok(())
}

/// Build a protocol error response with the supplied diagnostic.
///
/// # Parameters
/// - `message`: concise reason the request was rejected.
fn protocol_error(message: &str) -> AgentResponse {
    AgentResponse::ProtocolError(ProtocolErrorResponse {
        error_message: message.into(),
    })
}

/// Convert execution failures into a task response without closing the agent session.
///
/// # Parameters
/// - `task`: authenticated task identity used to correlate the failure response.
/// - `result`: completed task result or an internal execution error.
fn execution_result(
    task: &ExecuteTaskRequest,
    result: Result<ExecuteTaskResult, Box<dyn std::error::Error>>,
) -> ExecuteTaskResult {
    let context = "guest task executor failed: ";
    result.unwrap_or_else(|error| match error.downcast_ref::<std::io::Error>() {
        Some(error) => executor::start_failure(task, context, error),
        None => executor::early_result(
            task,
            ExecutionStatus::PlatformError,
            &format!("{context}{error}"),
        ),
    })
}
/// Compare secret bytes without data dependent early exit.
///
/// # Parameters
/// - `a`: expected secret bytes.
/// - `b`: received secret bytes.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut difference = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        difference |= usize::from(*a.get(i).unwrap_or(&0) ^ *b.get(i).unwrap_or(&0));
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    //! Purpose: Verify guest task errors remain scoped to their request session.

    use super::*;

    /// Return a platform error for an internal task failure and preserve request identity.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn task_execution_errors_are_reported_without_dropping_the_session() {
        let task = ExecuteTaskRequest {
            task_id: "capture".into(),
            run_id: "run-fixture".into(),
            student_unit_id: "student-fixture".into(),
            working_dir: "/work/student".into(),
            argv: vec![],
            limits: ExecutionLimits {
                cpu_time_limit: 1,
                memory_limit: 1024,
                output_limits: StreamOutputLimits {
                    stdout: 1024,
                    stderr: 1024,
                },
            },
            timeout: 1,
            stdout_limit: 1024,
            stderr_limit: 1024,
            is_preparation: false,
            standalone: None,
            module: None,
        };

        let result = execution_result(
            &task,
            Err(Box::new(std::io::Error::other("output root unavailable"))),
        );

        assert_eq!(result.task_id, "capture");
        assert_eq!(result.run_id, "run-fixture");
        assert_eq!(result.student_unit_id, "student-fixture");
        assert_eq!(result.status, ExecutionStatus::PlatformError);
        assert!(result.diagnostics.contains("output root unavailable"));
    }
}
