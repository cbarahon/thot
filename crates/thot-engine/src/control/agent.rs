//! Purpose: Verify and supervise the user agent and its installed engine binary.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.

use super::{
    downloads::{Answer, Downloads},
    *,
};
use crate::sandbox_repository::on_demand::{AcquireRequest, RunWriter, State};
use std::{
    os::{
        fd::AsRawFd,
        unix::{fs::OpenOptionsExt, net::UnixListener, process::CommandExt},
    },
    process::{Child, Command as Process, Stdio},
    time::{Duration, Instant},
};

pub fn paths() -> Result<(PathBuf, PathBuf, PathBuf)> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or("XDG_RUNTIME_DIR is required")?
        .join("thot");
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is required")?;
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/state"))
        .join("thot");
    Ok((runtime, state, home.join(".cache/thot")))
}

pub fn supervisor_settings() -> Result<(u32, u64)> {
    let install = thot_core::on_demand::Installation::installed();
    let mut retries = 5;
    let mut timeout = 300;
    for (root, file, schema) in [
        (Some(install.system), "system.yaml", "system"),
        (install.user, "config.yaml", "user"),
    ] {
        if let Some(root) = root {
            let doc = thot_core::on_demand::Document::load(&root, &root.join(file), schema, true)?;
            if let Some(settings) = doc.value.get("supervisor") {
                thot_core::on_demand::keys(
                    settings,
                    "supervisor",
                    &["restart_attempts", "authorization_timeout_seconds"],
                )?;
                if let Some(value) = settings.get("restart_attempts") {
                    retries = value
                        .as_u64()
                        .filter(|value| *value <= 20)
                        .ok_or("supervisor.restart_attempts must be 0..=20")?
                        as u32;
                }
                if let Some(value) = settings.get("authorization_timeout_seconds") {
                    timeout = value
                        .as_u64()
                        .filter(|value| (1..=86400).contains(value))
                        .ok_or("supervisor.authorization_timeout_seconds must be 1..=86400")?;
                }
            }
        }
    }
    Ok((retries, timeout))
}
fn systemctl(args: &[&str]) -> Result<()> {
    let output = Process::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "systemctl --user {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(())
}
/// Start a new run.
pub fn launch(selection: Launch) -> Result<Active> {
    send_launch(&Command::Launch(selection))
}

/// Start to complete a finished run.
///
/// # Parameters
/// - `run`: folder of the run.
/// - `retry`: what the professor asked for.
pub fn launch_retry(run: PathBuf, retry: RetryRequest) -> Result<Active> {
    send_launch(&Command::LaunchRetry { run, retry })
}

/// Start the user agent, if necessary, and send it one launch command.
fn send_launch(command: &Command) -> Result<Active> {
    let (runtime, _, _) = paths()?;
    private_directory(&runtime)?;
    let guard = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(runtime.join("launch.lock"))
        .map_err(|error| error.to_string())?;
    guard.lock().map_err(|error| error.to_string())?;
    let (retries, _) = supervisor_settings()?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".config"));
    let dropin = config.join("systemd/user/thot-local-agent.service.d");
    private_directory(&dropin)?;
    fs::write(
        dropin.join("supervisor.conf"),
        format!(
            "[Unit]\nStartLimitIntervalSec=infinity\nStartLimitBurst={}\n",
            retries + 1
        ),
    )
    .map_err(|error| error.to_string())?;
    systemctl(&["daemon-reload"])?;
    let (_, state, _) = paths()?;
    let recovering = pointer(&state).exists();
    // Without a living agent, the professor's command also ends a series of failed starts.
    if !recovering || UnixStream::connect(runtime.join("agent.sock")).is_err() {
        // A completed episode can retain its start counter even while inactive.
        // On the very first launch systemd may not have loaded this unit yet;
        // enable --now below reports actual loading/start failures.
        let _ = systemctl(&["reset-failed", "thot-local-agent.service"]);
    }
    systemctl(&["enable", "--now", "thot-local-agent.service"])?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match rpc(&runtime, command) {
            Ok(value) => return serde_json::from_value(value).map_err(|error| error.to_string()),
            Err(error) if error.starts_with("agent transport:") && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(300));
                // The agent of the previous run can have been closing down at the first attempt.
                systemctl(&["enable", "--now", "thot-local-agent.service"])?;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Start the user agent again for an unfinished run that nobody is attending.
///
/// systemd stops trying after some failures, for example while the disk is full. The agent then
/// continues the run, or ends it if it cannot.
///
/// # Parameters
/// - `run`: folder of the run.
///
/// # Returns
/// Whether the agent was started. It is not if it was already alive.
pub fn wake_agent(run: &Path) -> Result<bool> {
    let (runtime, state, _) = paths()?;
    let path = pointer(&state);
    if !path.exists() {
        return Err("the run did not finish, and Thot has no record of its engine".into());
    }
    if read::<Active>(&path)?.run != run {
        return Err("another run is active; use thot status or wait".into());
    }
    let socket = runtime.join("agent.sock");
    if UnixStream::connect(&socket).is_ok() {
        return Ok(false);
    }
    let _ = systemctl(&["reset-failed", "thot-local-agent.service"]);
    systemctl(&["enable", "--now", "thot-local-agent.service"])?;
    let deadline = Instant::now() + Duration::from_secs(30);
    // The agent removes its record when the run has ended.
    while path.exists() && UnixStream::connect(&socket).is_err() {
        if Instant::now() >= deadline {
            return Err(
                "the run cannot continue; see journalctl --user -u thot-local-agent".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(true)
}

/// REST requests use a separate thread so synchronous CLI inspection also works
/// when called from the CLI's async command dispatcher.
pub fn request(
    active: &Active,
    method: &str,
    route: &str,
    body: Option<Value>,
) -> Result<ControlStatus> {
    let active = active.clone();
    let method = method.to_owned();
    let route = route.to_owned();
    std::thread::spawn(move || {
        let (runtime, _, _) = paths()?;
        let token: String = read(&runtime.join("token.json"))?;
        let endpoint = active
            .endpoint
            .as_ref()
            .ok_or("engine endpoint is starting")?;
        if !endpoint.starts_with("http://127.0.0.1:") {
            return Err("invalid engine endpoint".into());
        }
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .map_err(|error| error.to_string())?;
        let method =
            reqwest::Method::from_bytes(method.as_bytes()).map_err(|error| error.to_string())?;
        let mut request = client
            .request(method, format!("{endpoint}{route}"))
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!("engine control returned {}", response.status()));
        }
        if route != "/v1/status" {
            return Ok(ControlStatus {
                version: 1,
                run_id: active.run_id,
                project: active.project,
                state: State::Starting,
                progress: 0,
                warnings: vec![],
                error: None,
                digest: None,
                attention: None,
            });
        }
        let status: ControlStatus = response.json().map_err(|error| error.to_string())?;
        if status.version != 1 || status.run_id != active.run_id || status.project != active.project
        {
            return Err("engine identity mismatch".into());
        }
        Ok(status)
    })
    .join()
    .map_err(|_| "control client failed".to_owned())?
}

struct Owned {
    metadata: Active,
    writer: RunWriter,
    downloads: Downloads,
    child: Option<Child>,
    _lock: Option<File>,
    spawned_at: Option<Instant>,
}
fn account_lock(runtime: &Path) -> Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(runtime.join("run.lock"))
        .map_err(|error| error.to_string())
}
fn pointer(state: &Path) -> PathBuf {
    state.join("active.json")
}
fn save(runtime: &Path, state: &Path, active: &Active) -> Result<()> {
    durable(&runtime.join("active.json"), active)?;
    durable(&pointer(state), active)
}

fn recover(
    runtime: &Path,
    state: &Path,
    cache: &Path,
    engine: &Path,
    timeout: u64,
) -> Result<Option<Owned>> {
    let lock = account_lock(runtime)?;
    let held = lock.try_lock().is_err();
    let path = pointer(state);
    if !path.exists() {
        if held {
            return Err("account lock is held without recoverable engine identity".into());
        }
        for name in ["active.json", "token.json", "endpoint.json"] {
            let _ = fs::remove_file(runtime.join(name));
        }
        return Ok(None);
    }
    let mut metadata: Active = read(&path)?;
    if metadata.version != 1 {
        return Err("unsupported recovery metadata version".into());
    }
    let mut writer = RunWriter::reopen(&metadata.run, cache, runtime).map_err(|error| {
        let folder = metadata.project.display();
        if metadata.run.exists() {
            format!(
                "cannot recover unfinished {} in {folder}: {error}",
                metadata.run_id
            )
        } else {
            format!(
                "{} did not finish and its project is no longer in {folder}; put the project \
                 back there, let the run finish or cancel it, and then move the project",
                metadata.run_id
            )
        }
    })?;
    if held {
        if metadata.boot_id != boot_id()?
            || start_identity(metadata.pid)? != metadata.start_identity
        {
            return Err("held account lock does not match the recorded engine identity".into());
        }
        if metadata.endpoint.is_none() {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                if let Ok(value) = read::<Value>(&runtime.join("endpoint.json"))
                    && value["run_id"].as_str() == Some(&metadata.run_id)
                    && let Some(endpoint) = value["endpoint"].as_str()
                {
                    metadata.endpoint = Some(endpoint.into());
                    save(runtime, state, &metadata)?;
                    break;
                }
                if Instant::now() >= deadline {
                    return Err("engine startup endpoint recovery timed out".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let status = request(&metadata, "GET", "/v1/status", None)?;
        if status.run_id != metadata.run_id {
            return Err("engine reattachment identity mismatch".into());
        }
        return Ok(Some(Owned {
            metadata,
            writer,
            downloads: Downloads::default(),
            child: None,
            _lock: None,
            spawned_at: None,
        }));
    }
    if writer.status().state == State::Running {
        let frozen = crate::recovery::frozen(&metadata.run)?;
        let limit = frozen["plan"]["settings"]["supervisor"]["restart_attempts"]
            .as_u64()
            .unwrap_or(u64::from(supervisor_settings()?.0)) as u32;
        let exhausted = writer.recovery_restart(limit)?;
        let students = crate::recovery::selection(&frozen["plan"])?;
        return spawn(
            engine, writer, lock, timeout, runtime, state, None, students, None, true, exhausted,
        )
        .map(Some);
    }
    if !writer.status().state.terminal() {
        writer.transition(
            State::Failed,
            Some("engine lost before an approved plan reached running; no work resumed".into()),
            None,
        )?;
    }
    if outstanding(&metadata.run)? {
        return Err(format!(
            "run {} retains unverifiable resources; use thot status and thot cleanup {} after inspecting its ownership manifest",
            metadata.run_id, metadata.run_id
        ));
    }
    cleanup(runtime, state)?;
    Ok(None)
}
fn outstanding(run: &Path) -> Result<bool> {
    let manifest: Value = serde_yaml::from_slice(
        &fs::read(run.join("runtime/ownership.yaml")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(manifest["resources"]
        .as_array()
        .ok_or("ownership resources missing")?
        .iter()
        .any(|r| r["state"] != "removed"))
}

fn cleanup(runtime: &Path, state: &Path) -> Result<()> {
    systemctl(&["disable", "thot-local-agent.service"])?;
    for path in [
        runtime.join("endpoint.json"),
        runtime.join("token.json"),
        runtime.join("active.json"),
        pointer(state),
    ] {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    File::open(runtime)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())?;
    File::open(state)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())
}

/// Verify the selected engine binary against one consistent installed catalog identity.
///
/// # Parameters
/// - `engine`: engine executable path selected by the launcher.
fn verify_engine(engine: &Path) -> Result<()> {
    let installation = thot_core::on_demand::Installation::installed();
    let catalog =
        thot_core::sandbox_contracts::planning::InstallationCatalog::load(&installation.catalog)?;
    let mut engines = catalog.platforms.values().map(|platform| &platform.engine);
    let engine_identity = engines
        .next()
        .ok_or("installed platform catalog is empty")?;
    if engines.any(|candidate| candidate != engine_identity) {
        return Err("installed platforms refer to inconsistent engine builds".into());
    }
    thot_core::sandbox_contracts::planning::verify_binary(
        engine.parent().ok_or("engine directory missing")?,
        engine_identity,
    )?;
    Ok(())
}

pub fn agent_main(engine: &Path) -> Result<()> {
    let (_, timeout) = supervisor_settings()?;
    let (runtime, state, cache) = paths()?;
    for dir in [&runtime, &state, &cache] {
        private_directory(dir)?;
    }
    crate::sandbox_repository::on_demand::preflight(&state, false)?;
    let agent_lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(runtime.join("agent.lock"))
        .map_err(|error| error.to_string())?;
    agent_lock
        .try_lock()
        .map_err(|_| "a local agent is already active")?;
    let had_pointer = pointer(&state).exists();
    let mut owned = recover(&runtime, &state, &cache, engine, timeout)?;
    if had_pointer && owned.is_none() {
        return Ok(());
    }
    let socket = runtime.join("agent.sock");
    if socket.exists() {
        fs::remove_file(&socket).map_err(|error| error.to_string())?;
    }
    let listener = UnixListener::bind(&socket).map_err(|error| error.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    loop {
        if let Some(current) = &mut owned {
            current.downloads.collect(&mut current.writer);
            if current.metadata.endpoint.is_none()
                && current
                    .spawned_at
                    .is_some_and(|start| start.elapsed() > Duration::from_secs(30))
            {
                if let Some(child) = &mut current.child {
                    let _ = child.kill();
                }
                current.writer.transition(
                    State::Failed,
                    Some("engine startup timed out".into()),
                    None,
                )?;
            }
            let exited = if let Some(child) = &mut current.child {
                child
                    .try_wait()
                    .map_err(|error| error.to_string())?
                    .is_some()
            } else {
                start_identity(current.metadata.pid).ok().as_deref()
                    != Some(&current.metadata.start_identity)
            };
            if exited {
                current.downloads.stop();
                let terminal = current.writer.status().state.terminal();
                let run = current.metadata.run.clone();
                // Release the agent's inherited lock description before checking for recovery.
                drop(owned.take());
                if terminal {
                    if outstanding(&run)? {
                        return Err("terminal run retains resources; inspect its manifest and use thot cleanup".into());
                    }
                    cleanup(&runtime, &state)?;
                    let _ = fs::remove_file(&socket);
                    return Ok(());
                }
                owned = recover(&runtime, &state, &cache, engine, timeout)?;
                if owned.is_none() {
                    let _ = fs::remove_file(&socket);
                    return Ok(());
                }
            }
        }

        match listener.accept() {
            Ok((mut stream, _)) => {
                stream
                    .set_read_timeout(Some(Duration::from_secs(30)))
                    .map_err(|error| error.to_string())?;
                let result = (|| {
                    let command: Command =
                        serde_json::from_reader(&mut stream).map_err(|error| error.to_string())?;
                    if matches!(command, Command::Launch(_) | Command::LaunchRetry { .. }) {
                        if let Some(current) = &owned {
                            return Err(format!(
                                "run {} for {} is active; use thot status, thot cancel or wait",
                                current.metadata.run_id,
                                current.metadata.project.display()
                            ));
                        }
                        let lock = account_lock(&runtime)?;
                        lock.try_lock().map_err(|_|"an engine holds the account lock; inspect the active run before launching")?;
                        let (mut writer, group, students, retry) = match command {
                            Command::LaunchRetry { run, retry } => {
                                let mut writer = RunWriter::reopen(&run, &cache, &runtime)?;
                                writer.begin_retry()?;
                                let group = writer.status().group.clone();
                                (writer, group, Vec::new(), Some(retry))
                            }
                            Command::Launch(selection) => {
                                let project = selection
                                    .project
                                    .canonicalize()
                                    .map_err(|error| error.to_string())?;
                                let writer = RunWriter::begin(
                                    &project,
                                    &cache,
                                    &runtime,
                                    selection.group.as_deref(),
                                )?;
                                (writer, selection.group, selection.students, None)
                            }
                            _ => return Err("invalid launch command".into()),
                        };
                        if let Err(error) = verify_engine(engine) {
                            writer.transition(State::Failed, Some(error.clone()), None)?;
                            cleanup(&runtime, &state)?;
                            return Err(format!(
                                "run {} at {}: {error}",
                                writer.status().run_id,
                                writer.path().display()
                            ));
                        }
                        let current = spawn(
                            engine, writer, lock, timeout, &runtime, &state, group, students,
                            retry, false, false,
                        )?;
                        let metadata = current.metadata.clone();
                        owned = Some(current);
                        return serde_json::to_value(metadata)
                            .map(Answer::Now)
                            .map_err(|error| error.to_string());
                    }
                    let current = owned.as_mut().ok_or("no active run")?;
                    match command {
                        Command::Ready { run_id, endpoint }
                            if run_id == current.metadata.run_id =>
                        {
                            if !endpoint.starts_with("http://127.0.0.1:") {
                                return Err("engine endpoint must be loopback".into());
                            }
                            current.metadata.endpoint = Some(endpoint);
                            save(&runtime, &state, &current.metadata)?;
                        }
                        Command::State {
                            run_id,
                            state,
                            error,
                            attention,
                        } if run_id == current.metadata.run_id => {
                            if current.writer.status().state != state {
                                current.writer.transition(state, error, attention)?;
                            }
                        }
                        Command::Freeze { run_id, plan } if run_id == current.metadata.run_id => {
                            current.writer.freeze_value(
                                serde_yaml::to_value(plan).map_err(|error| error.to_string())?,
                            )?;
                        }
                        Command::ApplyRetry {
                            run_id,
                            plan,
                            retry,
                            approval,
                        } if run_id == current.metadata.run_id => {
                            current
                                .writer
                                .reopen_for_retry(plan, retry, approval.as_ref())?;
                        }
                        Command::Node {
                            run_id,
                            student,
                            test,
                            progress,
                        } if run_id == current.metadata.run_id => {
                            current.writer.node(&student, &test, progress)?;
                        }
                        Command::Acquire {
                            run_id,
                            student,
                            test,
                            delivery,
                            source,
                            attempt,
                            timeout_ms,
                        } if run_id == current.metadata.run_id => {
                            return current.downloads.start(
                                &mut current.writer,
                                AcquireRequest {
                                    student: &student,
                                    test: &test,
                                    delivery: &delivery,
                                    source: &source,
                                    attempt,
                                    timeout_ms,
                                    cancel: Default::default(),
                                },
                            );
                        }
                        Command::CancelAcquire { run_id } if run_id == current.metadata.run_id => {
                            current.downloads.cancel();
                        }
                        Command::Release {
                            run_id,
                            student,
                            test,
                            delivery,
                            attempt,
                            acquisition_attempt,
                        } if run_id == current.metadata.run_id => {
                            return current
                                .writer
                                .release(&student, &test, &delivery, attempt, acquisition_attempt)
                                .and_then(|ack| {
                                    serde_json::to_value(ack)
                                        .map(Answer::Now)
                                        .map_err(|error| error.to_string())
                                });
                        }
                        Command::Unfinished {
                            run_id,
                            outcome,
                            all,
                        } if run_id == current.metadata.run_id => {
                            current.writer.unfinished(&outcome, all)?;
                        }
                        Command::Evaluation { run_id, evaluation }
                            if run_id == current.metadata.run_id =>
                        {
                            current.writer.commit_evaluation(evaluation)?;
                        }
                        Command::Attempt { run_id, attempt }
                            if run_id == current.metadata.run_id =>
                        {
                            current.writer.commit_attempt(attempt)?;
                        }
                        Command::Resource { run_id, resource }
                            if run_id == current.metadata.run_id =>
                        {
                            current.writer.record_resource(&resource)?;
                        }
                        Command::Approval { run_id, approval }
                            if run_id == current.metadata.run_id =>
                        {
                            current.writer.record_approval(&approval)?;
                        }
                        _ => return Err("command does not match the active run".into()),
                    }
                    Ok(Answer::Now(serde_json::json!({"acknowledged":true})))
                })();
                let response = match result {
                    Ok(Answer::Now(response)) => response,
                    Ok(Answer::Later(download)) => {
                        if let Some(current) = &mut owned {
                            current.downloads.answer_to(download, stream);
                        }
                        continue;
                    }
                    Err(error) => {
                        let error: String = error;
                        serde_json::json!({"error":error})
                    }
                };
                let _ = serde_json::to_writer(&mut stream, &response);
                if owned.is_none() && response.get("error").is_some() {
                    cleanup(&runtime, &state)?;
                    let _ = fs::remove_file(&socket);
                    return Ok(());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25))
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

#[allow(clippy::too_many_arguments)] // A fresh engine receives one durable ownership episode.
fn spawn(
    engine: &Path,
    mut writer: RunWriter,
    lock: File,
    timeout: u64,
    runtime: &Path,
    state: &Path,
    group: Option<String>,
    students: Vec<String>,
    retry: Option<RetryRequest>,
    resume: bool,
    recovery_exhausted: bool,
) -> Result<Owned> {
    verify_engine(engine)?;
    let token = token()?;
    durable(&runtime.join("token.json"), &token)?;
    let mut process = Process::new(engine);
    process
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let descriptor = lock.as_raw_fd();
    unsafe {
        process.pre_exec(move || {
            if libc::dup2(descriptor, 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) => {
            writer.transition(
                State::Failed,
                Some(format!("cannot start engine: {error}")),
                None,
            )?;
            cleanup(runtime, state)?;
            return Err(format!("cannot start engine: {error}"));
        }
    };
    let metadata = Active {
        version: 1,
        run: writer.path().into(),
        project: writer.project()?,
        run_id: writer.status().run_id.clone(),
        pid: child.id(),
        start_identity: start_identity(child.id())?,
        boot_id: boot_id()?,
        endpoint: None,
    };
    save(runtime, state, &metadata)?;
    let bootstrap = Bootstrap {
        active: metadata.clone(),
        group,
        students,
        retry,
        resume,
        recovery_exhausted,
        token,
        authorization_timeout_seconds: timeout,
    };
    serde_json::to_writer(
        child.stdin.take().ok_or("engine input missing")?,
        &bootstrap,
    )
    .map_err(|error| error.to_string())?;
    Ok(Owned {
        metadata,
        writer,
        downloads: Downloads::default(),
        child: Some(child),
        _lock: Some(lock),
        spawned_at: Some(Instant::now()),
    })
}
