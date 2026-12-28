//! Purpose: Execute sealed Thot module requests under the guest's restricted student identity.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-14.
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::PermissionsExt, net::UnixDatagram, process::CommandExt},
    },
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::{Mutex, OnceLock},
};
use thot_core::{
    native_test,
    sandbox_contracts::PlatformCapability,
    sandbox_protocol::{
        ExecuteTaskRequest, ExecuteTaskResult, ExecutionStatus, ExtractDirectoryInputRequest,
        FailureKind, ModuleLaunch, OfferedOperation, StageFileChunkRequest, StageFileChunkResult,
        output_attempt_id,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    time::{Duration, Instant, timeout},
};
const MODULE_INFRASTRUCTURE_EXIT_CODE: i32 = 75;
static GUEST_PROVIDER: OnceLock<thot_core::sandbox_contracts::ProviderKind> = OnceLock::new();

/// Verify and unpack one host-created tar archive into a read-only attempt input directory.
pub(crate) fn extract_directory_input(
    request: ExtractDirectoryInputRequest,
) -> Result<(String, String), String> {
    let archive_path = Path::new(&request.archive_path);
    let target_path = Path::new(&request.target_path);
    let root = Path::new("/work/.thot/inputs");
    let valid_path = |path: &Path| {
        path.starts_with(root)
            && path
                .components()
                .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
    };
    if !valid_path(archive_path)
        || !archive_path.extension().is_some_and(|ext| ext == "tar")
        || !valid_path(target_path)
        || archive_path == target_path
        || archive_path.parent() != Some(root)
        || target_path.parent() != Some(root)
        || request.expected_sha256.len() != 64
        || !request
            .expected_sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
        || request.max_bytes == 0
        || request.max_files == 0
        || request.max_files > 100_000
    {
        return Err("invalid directory input extraction request".into());
    }
    let root_metadata = fs::symlink_metadata(root).map_err(|error| error.to_string())?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err("directory input root is not a private directory".into());
    }
    let archive_metadata = fs::symlink_metadata(archive_path).map_err(|error| error.to_string())?;
    if archive_metadata.file_type().is_symlink() || !archive_metadata.is_file() {
        return Err("directory archive is not a regular file".into());
    }
    let result = extract_directory_archive(
        archive_path,
        target_path,
        request.max_bytes,
        request.max_files,
        &request.expected_sha256,
    );
    if result.is_err() {
        let _ = fs::remove_file(archive_path);
    }
    result
}

pub(crate) fn extract_directory_archive(
    archive_path: &Path,
    target_path: &Path,
    max_bytes: u64,
    max_files: u64,
    expected_sha256: &str,
) -> Result<(String, String), String> {
    use std::{collections::BTreeSet, io::Seek, os::unix::fs::OpenOptionsExt};

    let mut archive_file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(archive_path)
        .map_err(|error| error.to_string())?;
    let archive_size = archive_file
        .metadata()
        .map_err(|error| error.to_string())?
        .len();
    if archive_size
        > max_bytes.saturating_add(max_files.saturating_mul(1024).saturating_add(1024 * 1024))
    {
        return Err("directory archive exceeds the transfer bound".into());
    }
    let mut digest = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let count = archive_file
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let sha256 = format!("{:x}", digest.finalize());
    if sha256 != expected_sha256 {
        return Err("directory archive SHA-256 mismatch".into());
    }
    archive_file.rewind().map_err(|error| error.to_string())?;
    let root = target_path
        .parent()
        .ok_or("directory destination has no parent")?;
    if fs::symlink_metadata(root).is_err() {
        fs::create_dir_all(root).map_err(|error| error.to_string())?;
    }
    if fs::symlink_metadata(target_path).is_ok() {
        return Err("directory input destination already exists".into());
    }
    fs::create_dir(target_path).map_err(|error| error.to_string())?;
    fs::set_permissions(target_path, fs::Permissions::from_mode(0o700))
        .map_err(|error| error.to_string())?;
    let result = (|| {
        let mut archive = tar::Archive::new(archive_file);
        let entries = archive.entries().map_err(|error| error.to_string())?;
        let mut seen = BTreeSet::new();
        let mut directories = Vec::new();
        let mut files = 0u64;
        let mut total_bytes = 0u64;
        for entry in entries {
            let mut entry = entry.map_err(|error| error.to_string())?;
            let entry_type = entry.header().entry_type();
            let relative = entry
                .path()
                .map_err(|error| error.to_string())?
                .into_owned();
            if relative.as_os_str().is_empty()
                || relative
                    .components()
                    .any(|component| !matches!(component, Component::Normal(_)))
                || !seen.insert(relative.clone())
                || !(entry_type.is_file() || entry_type.is_dir())
            {
                return Err(
                    "directory archive contains an unsafe, duplicate, or unsupported entry".into(),
                );
            }
            let destination = target_path.join(&relative);
            if !destination.starts_with(target_path) {
                return Err("directory archive path escapes its destination".into());
            }
            if entry_type.is_dir() {
                fs::create_dir_all(&destination).map_err(|error| error.to_string())?;
                directories.push(destination);
                continue;
            }
            files += 1;
            total_bytes = total_bytes.saturating_add(entry.size());
            if files > max_files || total_bytes > max_bytes {
                return Err("directory contents exceed declared limits".into());
            }
            let parent = destination
                .parent()
                .ok_or("directory entry has no parent")?;
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&destination)
                .map_err(|error| error.to_string())?;
            io::copy(&mut entry, &mut output).map_err(|error| error.to_string())?;
            let executable = entry.header().mode().unwrap_or(0) & 0o111;
            output
                .set_permissions(fs::Permissions::from_mode(0o444 | executable))
                .and_then(|_| output.sync_all())
                .map_err(|error| error.to_string())?;
        }
        directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        for directory in directories {
            fs::set_permissions(directory, fs::Permissions::from_mode(0o555))
                .map_err(|error| error.to_string())?;
        }
        fs::set_permissions(target_path, fs::Permissions::from_mode(0o555))
            .map_err(|error| error.to_string())?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::set_permissions(target_path, fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(target_path);
        return Err(error);
    }
    fs::remove_file(archive_path).map_err(|error| error.to_string())?;
    Ok((target_path.to_string_lossy().into_owned(), sha256))
}

/// Bind guest operation policy to the provider identity supplied by its NoCloud seed.
///
/// # Parameters
/// - `provider`: provider ID configured by the host for this guest clone.
pub fn configure_provider(provider: &str) -> Result<(), String> {
    let kind = thot_core::sandbox_contracts::ProviderKind::from_id(provider)
        .map_err(|error| error.to_string())?;
    if !matches!(
        kind,
        thot_core::sandbox_contracts::ProviderKind::KvmAlpine
            | thot_core::sandbox_contracts::ProviderKind::KvmDebian
    ) {
        return Err("guest agent supports only Alpine and Debian KVM providers".into());
    }
    GUEST_PROVIDER
        .set(kind)
        .map_err(|_| "guest provider identity was already configured".to_owned())
}

/// Give a test the usual umask instead of that of the agent, which is 0077 on Debian.
///
/// Other accounts must reach some files of a test. For example, QEMU opens imported disks.
fn use_test_umask() {
    unsafe {
        libc::umask(0o022);
    }
}

/// Select the minimum supplementary groups for an authenticated native operation.
///
/// Debian nested virtualization groups are granted only to Thot's own `libvirt/`,
/// `ova/` and `libguestfs/` tests. Bash, the programs of a project and all other
/// operations always run with an empty supplementary group list.
///
/// # Parameters
/// - `operation`: operation ID from the validated native request.
/// - `capabilities`: capabilities bound to the sealed module offer.
pub fn execution_groups(
    operation: &str,
    capabilities: &[PlatformCapability],
) -> Result<Vec<libc::gid_t>, String> {
    let mut groups = Vec::new();
    let is_debian_provider =
        GUEST_PROVIDER.get() == Some(&thot_core::sandbox_contracts::ProviderKind::KvmDebian);
    for name in execution_group_names(is_debian_provider, operation, capabilities) {
        let name = std::ffi::CString::new(*name).expect("fixed group name");
        let entry = unsafe { libc::getgrnam(name.as_ptr()) };
        if entry.is_null() {
            return Err(format!(
                "required guest group {} is unavailable",
                name.to_string_lossy()
            ));
        }
        groups.push(unsafe { (*entry).gr_gid });
    }
    groups.sort_unstable();
    groups.dedup();
    Ok(groups)
}

/// Select the account groups allowed for one authenticated native operation.
///
/// # Parameters
/// - `is_debian_provider`: whether the authenticated guest uses the Debian KVM provider.
/// - `operation`: operation ID from the validated native request.
/// - `capabilities`: capabilities bound to the sealed module offer.
fn execution_group_names(
    is_debian_provider: bool,
    operation: &str,
    capabilities: &[PlatformCapability],
) -> &'static [&'static str] {
    let protected_credentials = operation == "ssh/get_host_info"
        && capabilities.iter().any(|capability| {
            capability.id == "security.protected-credential-read" && capability.version >= 1
        });
    if protected_credentials {
        return &["thot-credentials"];
    }
    let sealed_module = capabilities.iter().any(|capability| {
        ["module.standalone-cli", native_test::CAPABILITY].contains(&capability.id.as_str())
            && capability.version >= 1
    });
    if !is_debian_provider
        || !sealed_module
        || !["libvirt/", "ova/", "libguestfs/"]
            .iter()
            .any(|prefix| operation.starts_with(prefix))
    {
        return &[];
    }
    &["kvm", "libvirt", "libvirt-qemu"]
}

/// Execute one validated task with bounded output and a locked guest identity.
///
/// # Parameters
/// - `task`: authenticated task containing its module, request, working directory, and limits.
pub async fn execute_task(
    mut task: ExecuteTaskRequest,
    standalone: Option<OfferedOperation>,
    progress: &Mutex<Option<String>>,
) -> Result<ExecuteTaskResult, Box<dyn std::error::Error>> {
    if task.task_id.is_empty()
        || task.run_id.is_empty()
        || task.student_unit_id.is_empty()
        || (task.argv.is_empty() && task.module.is_none())
        || task.timeout == 0
    {
        return Err("task has missing identity, argv, or timeout".into());
    }
    let (program, args) = match &task.module {
        Some(module) => match validate_module_launch(module, &task.argv) {
            Ok(command) => command,
            Err((status, diagnostic)) => {
                return Ok(early_result(&task, status, &diagnostic));
            }
        },
        None => {
            return Ok(early_result(
                &task,
                ExecutionStatus::Unsupported,
                "only sealed native modules can execute",
            ));
        }
    };
    if let Some(entry) = standalone {
        return execute_standalone(task, program, args, entry, progress).await;
    }
    let operation = task
        .argv
        .first()
        .and_then(|json| serde_json::from_str::<native_test::TestRequest>(json).ok())
        .map(|request| request.operation)
        .unwrap_or_default();
    let module_capabilities = task
        .module
        .as_ref()
        .map(|module| module.capabilities.as_slice())
        .unwrap_or_default();
    let supplementary_groups =
        execution_groups(&operation, module_capabilities).map_err(io::Error::other)?;
    let native = task.module.as_ref().is_some_and(|module| {
        module
            .capabilities
            .iter()
            .any(|cap| cap.id == native_test::CAPABILITY && cap.version >= 1)
    });
    if !native {
        return Ok(early_result(
            &task,
            ExecutionStatus::Unsupported,
            "native SDK required",
        ));
    }
    let mut raw_capture = None;
    let mut capture_options = None;
    let (args, input) = if native {
        let [json] = task.argv.as_slice() else {
            return Ok(early_result(
                &task,
                ExecutionStatus::PlatformError,
                "expected one native request",
            ));
        };
        let mut request = match serde_json::from_str::<native_test::TestRequest>(json) {
            Ok(request)
                if json.len() <= native_test::MAX_REQUEST_BYTES
                    && request.validate().is_ok()
                    && request.key.run_id == task.run_id
                    && request.key.unit_id == task.student_unit_id
                    && !task.is_preparation =>
            {
                request
            }
            _ => {
                return Ok(early_result(
                    &task,
                    ExecutionStatus::PlatformError,
                    "invalid native request",
                ));
            }
        };
        // Bash is the only operation that asks the agent to capture a second
        // process's raw streams. Other native operations report their own
        // structured observation through the SDK event protocol.
        if request.operation == "bash/run" {
            let options = request
                .capture
                .as_mut()
                .ok_or("Bash request has no raw capture settings")?;
            if options.stdout_bytes > task.stdout_limit
                || options.stderr_bytes > task.stderr_limit
                || options.timeout_ms == 0
            {
                return Err("invalid raw capture limits".into());
            }
            let (id, directory) = crate::capture::prepare()?;
            let working = std::path::Path::new("/work/student").join(&id);
            fs::create_dir_all(&working)?;
            let name = std::ffi::CString::new(working.as_os_str().as_encoded_bytes())?;
            if unsafe { libc::chown(name.as_ptr(), 1001, 1001) } != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            task.working_dir = working;
            options.directory = Some(directory);
            capture_options = Some((id, options.clone()));
        }
        if !matches!(
            request.schema_version,
            native_test::VERSION | native_test::OUTPUT_ABI_VERSION
        ) {
            return Ok(early_result(
                &task,
                ExecutionStatus::Unsupported,
                "unsupported native observation ABI",
            ));
        }
        if !request.output_specs.is_empty() {
            let output_id = request
                .output_dir
                .as_deref()
                .and_then(|directory| directory.strip_prefix("/run/thot/outputs/attempts/"))
                .ok_or("native output directory is outside the Thot attempt root")?;
            crate::output::prepare(output_id)?;
        }
        let mut context = serde_json::to_value(&request)?;
        let object = context
            .as_object_mut()
            .expect("serialized request is an object");
        object.remove("operation");
        object.remove("parameters");
        let mut args = if program == std::path::Path::new("/bin/sh") {
            vec![
                task.module
                    .as_ref()
                    .expect("native module")
                    .package_path
                    .to_string_lossy()
                    .into_owned(),
            ]
        } else {
            Vec::new()
        };
        args.push(request.operation);
        for (name, value) in request.parameters {
            if name.is_empty() || name.contains(['=', '\0']) {
                return Ok(early_result(
                    &task,
                    ExecutionStatus::PlatformError,
                    "invalid parameter name",
                ));
            }
            args.push(format!("{name}={value}"));
        }
        (args, Some(serde_json::to_vec(&context)?))
    } else {
        (args, None)
    };
    let cwd = task.working_dir.canonicalize()?;
    if !cwd.starts_with("/work") || !cwd.is_dir() {
        return Err("working directory is outside /work".into());
    }
    let started = Instant::now();
    let mut command = Command::new(program);
    command
        .args(&args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .stdin(if native {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        command.process_group(0);
        unsafe {
            command.as_std_mut().pre_exec(move || {
                use_test_umask();
                if libc::setgroups(supplementary_groups.len(), supplementary_groups.as_ptr()) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::setgid(1001) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::setuid(1001) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) if task.module.is_some() => {
            return Ok(start_failure(&task, "cannot launch test module: ", &e));
        }
        Err(e) => return Err(e.into()),
    };
    let writer = input.map(|bytes| {
        let mut stdin = child.stdin.take().expect("native stdin is piped");
        tokio::spawn(async move { stdin.write_all(&bytes).await })
    });
    let stdout = child.stdout.take().ok_or("stdout pipe unavailable")?;
    let stderr = child.stderr.take().ok_or("stderr pipe unavailable")?;
    let out_limit = task.stdout_limit.min(task.limits.output_limits.stdout);
    let err_limit = task.stderr_limit.min(task.limits.output_limits.stderr);
    let process_group = child.id();
    let output_limit = if native {
        native_test::MAX_REQUEST_BYTES
    } else {
        out_limit
    };
    let out = tokio::spawn(read_capped(stdout, output_limit));
    let err = tokio::spawn(read_capped(stderr, err_limit));
    let (status, timed_out) =
        match timeout(Duration::from_secs(task.timeout as u64), child.wait()).await {
            Ok(result) => (Some(result?), false),
            Err(_) => {
                kill_process_group(&mut child).await;
                (None, true)
            }
        };
    // Allow descendants that redirected their output to continue inside this student's VM.
    let captures = async { tokio::try_join!(out, err) };
    tokio::pin!(captures);
    let (out_result, err_result) = match timeout(Duration::from_secs(2), &mut captures).await {
        Ok(result) => result?,
        Err(_) => {
            if let Some(pid) = process_group {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
            timeout(Duration::from_secs(3), captures).await??
        }
    };
    let (stdout, stdout_truncated) = out_result?;
    let (stderr, stderr_truncated) = err_result?;
    let exit_code = status.and_then(|s| s.code());
    let signal = status.and_then(|s| {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            s.signal()
        }
        #[cfg(not(unix))]
        {
            None
        }
    });
    let exit_code = exit_code.or_else(|| signal.map(|number| 128 + number));
    let mut diagnostic = if timed_out {
        format!("command exceeded {} second timeout", task.timeout)
    } else {
        String::new()
    };
    let mut execution = execution_status(timed_out, task.module.is_some(), exit_code);
    let mut exit_code = exit_code;
    let (mut stdout, mut stderr, mut truncated) =
        (stdout, stderr, stdout_truncated || stderr_truncated);
    let mut output_manifest = None;
    if let Some(mut writer) = writer {
        let delivered = matches!(
            timeout(Duration::from_secs(1), &mut writer).await,
            Ok(Ok(Ok(())))
        );
        writer.abort();
        let terminal = if delivered && !timed_out && !stdout_truncated && exit_code == Some(0) {
            native_test::decode_output_with_manifest(&stdout)
        } else {
            Err("native test process did not complete its protocol")
        };
        exit_code = None;
        match terminal {
            Ok(Ok((observation, manifest))) => {
                execution = ExecutionStatus::Completed;
                exit_code = Some(observation.exit_code);
                stdout = observation.stdout;
                if let Some((id, options)) = &capture_options {
                    let captured: native_test::CaptureResult = serde_json::from_str(&stdout)?;
                    let capture_timed_out = captured.timed_out;
                    raw_capture = Some(crate::capture::seal(id, options, captured)?);
                    stdout.clear();
                    if capture_timed_out {
                        execution = ExecutionStatus::TimedOut;
                        exit_code = None;
                    }
                }
                diagnostic = std::mem::replace(&mut stderr, observation.stderr);
                if execution == ExecutionStatus::TimedOut {
                    diagnostic = if capture_options.is_some() {
                        "Bash deadline exceeded".into()
                    } else {
                        "native observation deadline exceeded".into()
                    };
                }
                output_manifest = manifest;
            }
            failure => {
                stdout.clear();
                if !timed_out {
                    execution = ExecutionStatus::PlatformError;
                    diagnostic = match failure {
                        Ok(Err(
                            native_test::ModuleError::Infrastructure { message }
                            | native_test::ModuleError::InvalidRequest { message },
                        )) => message,
                        Err(message) => message.into(),
                        Ok(Ok(_)) => unreachable!(),
                    };
                }
            }
        }
        // Reserve room for JSON escaping in the one-MiB agent frame.
        truncated |= cap_text(&mut stdout, out_limit.min(48 * 1024));
        truncated |= cap_text(&mut stderr, err_limit.min(48 * 1024));
        truncated |= cap_text(&mut diagnostic, 8 * 1024);
    }
    Ok(ExecuteTaskResult {
        capture: raw_capture,
        task_id: task.task_id,
        run_id: task.run_id,
        student_unit_id: task.student_unit_id,
        exit_code,
        signal,
        stdout,
        stderr,
        diagnostics: diagnostic,
        elapsed_ms: started.elapsed().as_millis(),
        status: execution,
        timed_out: timed_out || execution == ExecutionStatus::TimedOut,
        resource_exceeded: false,
        platform_error: execution == ExecutionStatus::PlatformError,
        cancelled: false,
        interrupted: false,
        truncated,
        output_manifest,
        failure: failure_of(execution),
    })
}

async fn execute_standalone(
    task: ExecuteTaskRequest,
    program: PathBuf,
    args: Vec<String>,
    entry: OfferedOperation,
    progress: &Mutex<Option<String>>,
) -> Result<ExecuteTaskResult, Box<dyn std::error::Error>> {
    let started = Instant::now();
    let launch = task
        .standalone
        .as_ref()
        .ok_or("missing standalone launch")?;
    let output_id = output_attempt_id(
        &task.run_id,
        &task.student_unit_id,
        &task.task_id,
        launch.attempt,
    );
    let specs = if entry.standalone_outputs.is_empty() {
        entry.output_specs
    } else {
        native_test::standalone_transfer_specs(&entry.standalone_outputs)?
    };
    let max_files = specs.len() as u64
        + entry
            .standalone_outputs
            .values()
            .filter(|output| output.kind == native_test::StandaloneOutputKind::Directory)
            .map(|output| u64::from(output.max_files.unwrap_or(1024)))
            .sum::<u64>();
    let output = if specs.is_empty() {
        None
    } else {
        Some(crate::output::AttemptOutput::prepare(
            &output_id, &specs, max_files,
        )?)
    };
    let cwd = task.working_dir.canonicalize()?;
    if !cwd.starts_with("/work") || !cwd.is_dir() {
        return Err("working directory is outside /work".into());
    }
    let bash = entry.operation == "bash/run";
    let work_dir = if bash {
        Some(StandaloneWorkDir::new(&cwd, &output_id)?)
    } else {
        None
    };
    let stdout_limit = task
        .stdout_limit
        .min(task.limits.output_limits.stdout)
        .min(64 * 1024 * 1024);
    let stderr_limit = task
        .stderr_limit
        .min(task.limits.output_limits.stderr)
        .min(64 * 1024 * 1024);
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(
            work_dir
                .as_ref()
                .map_or(cwd.as_path(), |directory| directory.0.as_path()),
        )
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin");
    command.process_group(0);
    let groups =
        execution_groups(&entry.operation, &entry.capabilities).map_err(io::Error::other)?;
    let (reader, writer) = UnixDatagram::pair()?;
    reader.set_nonblocking(true)?;
    writer.set_nonblocking(true)?;
    let reader = tokio::net::UnixDatagram::from_std(reader)?;
    let progress_fd = writer.as_raw_fd();
    command.env("THOT_PROGRESS_FD", progress_fd.to_string());
    let child_result = if bash {
        Some(UnixDatagram::pair()?)
    } else {
        None
    };
    let child_fd = child_result.as_ref().map(|(_, sender)| sender.as_raw_fd());
    if let Some(fd) = child_fd {
        command.env(native_test::CHILD_RESULT_FD, fd.to_string());
    }
    let memory = task.limits.memory_limit;
    let cpu = task.limits.cpu_time_limit;
    unsafe {
        command.as_std_mut().pre_exec(move || {
            for (resource, value) in [(libc::RLIMIT_AS, memory), (libc::RLIMIT_CPU, cpu)] {
                let limit = libc::rlimit {
                    rlim_cur: value,
                    rlim_max: value,
                };
                if value == 0 || libc::setrlimit(resource, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            use_test_umask();
            if libc::setgroups(groups.len(), groups.as_ptr()) != 0
                || libc::setgid(1001) != 0
                || libc::setuid(1001) != 0
            {
                return Err(io::Error::last_os_error());
            }
            if libc::fcntl(progress_fd, libc::F_SETFD, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            if let Some(fd) = child_fd
                && libc::fcntl(fd, libc::F_SETFD, 0) < 0
            {
                return Err(io::Error::last_os_error());
            }
            prevent_group_escape()
        });
    }
    let execution = supervise(
        command,
        stdout_limit,
        stderr_limit,
        Duration::from_millis(launch.timeout_ms),
    );
    tokio::pin!(execution);
    let mut message = [0; 1024];
    let result = loop {
        tokio::select! {
            biased;
            result = &mut execution => break result,
            received = reader.recv(&mut message) => {
                if let Ok(count) = received {
                    *progress.lock().expect("progress mutex poisoned") =
                        Some(String::from_utf8_lossy(&message[..count]).into_owned());
                }
            }
        }
    };
    drop(writer);
    let (status, stdout, stderr) = match result {
        Ok(result) => result,
        Err(error) => {
            return Ok(start_failure(&task, "", &error));
        }
    };
    let timed_out = status.is_none();
    let exit_code = status.as_ref().and_then(std::process::ExitStatus::code);
    let signal = status
        .as_ref()
        .and_then(std::os::unix::process::ExitStatusExt::signal);
    let mut result = early_result(
        &task,
        if timed_out {
            ExecutionStatus::TimedOut
        } else {
            ExecutionStatus::Completed
        },
        "",
    );
    result.timed_out = timed_out;
    result.exit_code = exit_code;
    result.signal = signal;
    result.elapsed_ms = started.elapsed().as_millis();
    result.capture = Some(crate::capture::store(
        &stdout.bytes,
        &stderr.bytes,
        stdout.truncated,
        stderr.truncated,
    )?);
    result.truncated = stdout.truncated || stderr.truncated;
    if timed_out {
        result.diagnostics = "standalone process exceeded its wall deadline".into();
    } else if signal.is_some() {
        result.diagnostics = format!(
            "standalone process terminated by signal {}",
            signal.unwrap_or_default()
        );
    } else if exit_code == Some(0)
        && let Some(output) = output
    {
        let manifest = (|| {
            if let Some((receiver, _)) = child_result {
                receiver
                    .set_nonblocking(true)
                    .map_err(|error| error.to_string())?;
                let mut bytes = [0; native_test::CHILD_RESULT_MAX_BYTES + 1];
                let count = receiver
                    .recv(&mut bytes)
                    .map_err(|_| "runner omitted its child result")?;
                native_test::ChildResult::decode(&bytes[..count])?;
                output.write_agent_file(native_test::CHILD_RESULT_PATH, &bytes[..count])?;
            }
            output.seal(&specs, &entry.standalone_outputs)
        })();
        match manifest {
            Ok(manifest) => result.output_manifest = Some(manifest),
            Err(error) => {
                result.status = ExecutionStatus::PlatformError;
                result.platform_error = true;
                result.failure = Some(FailureKind::Internal);
                result.diagnostics = error;
            }
        }
    }
    Ok(result)
}

struct StandaloneWorkDir(PathBuf);

impl StandaloneWorkDir {
    fn new(base: &Path, id: &str) -> io::Result<Self> {
        let path = base.join(id);
        fs::create_dir(&path)?;
        let directory = Self(path);
        fs::set_permissions(&directory.0, fs::Permissions::from_mode(0o700))?;
        let name = std::ffi::CString::new(directory.0.as_os_str().as_encoded_bytes())?;
        if unsafe { libc::chown(name.as_ptr(), 1001, 1001) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(directory)
    }
}

impl Drop for StandaloneWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Captured {
    bytes: Vec<u8>,
    truncated: bool,
}

impl Captured {
    async fn drain(
        &mut self,
        mut reader: impl tokio::io::AsyncRead + Unpin,
        limit: usize,
    ) -> io::Result<()> {
        let mut buffer = [0; 8192];
        loop {
            let count = reader.read(&mut buffer).await?;
            if count == 0 {
                return Ok(());
            }
            let retained = count.min(limit.saturating_sub(self.bytes.len()));
            self.bytes.extend_from_slice(&buffer[..retained]);
            self.truncated |= retained != count;
        }
    }
}

struct ProcessGroup(u32);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        unsafe { libc::kill(-(self.0 as i32), libc::SIGKILL) };
    }
}

/// Run one test and keep the first part of its output.
///
/// # Parameters
/// - `command`: prepared process.
/// - `stdout_limit`, `stderr_limit`: bytes to keep. The rest is read and discarded.
/// - `limit`: time that the process may run, counted from its start.
///
/// The status is empty when the process reached `limit`. Its output is kept in every case.
async fn supervise(
    mut command: Command,
    stdout_limit: usize,
    stderr_limit: usize,
    limit: Duration,
) -> io::Result<(Option<std::process::ExitStatus>, Captured, Captured)> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn()?;
    let deadline = Instant::now() + limit;
    let group = ProcessGroup(
        child
            .id()
            .ok_or_else(|| io::Error::other("child identity missing"))?,
    );
    let stdout_pipe = child.stdout.take().expect("piped stdout");
    let stderr_pipe = child.stderr.take().expect("piped stderr");
    let mut stdout = Captured {
        bytes: Vec::new(),
        truncated: false,
    };
    let mut stderr = Captured {
        bytes: Vec::new(),
        truncated: false,
    };
    let group_id = group.0 as i32;
    let wait = async {
        let status = tokio::time::timeout_at(deadline, child.wait()).await;
        // Descendants may still hold pipes after the group leader has exited.
        drop(group);
        match status {
            Ok(status) => status.map(Some),
            Err(_) => child.wait().await.map(|_| None),
        }
    };
    let capture = async {
        tokio::time::timeout_at(deadline + Duration::from_secs(1), async {
            tokio::try_join!(
                stdout.drain(stdout_pipe, stdout_limit),
                stderr.drain(stderr_pipe, stderr_limit)
            )
        })
        .await
        .map_err(io::Error::other)?
    };
    let (status, _) = tokio::try_join!(wait, capture)?;
    let reap_deadline = Instant::now() + Duration::from_millis(100);
    loop {
        let result = unsafe { libc::waitpid(-group_id, std::ptr::null_mut(), libc::WNOHANG) };
        if result < 0 || Instant::now() >= reap_deadline {
            break;
        }
        if result == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    Ok((status, stdout, stderr))
}

/// Keep descendants in the process group that owns the attempt.
fn prevent_group_escape() -> io::Result<()> {
    // seccomp_data starts with the syscall number and audit architecture.
    // Reject compat ABIs as their syscall numbering differs from x86-64.
    let instruction = |code, jt, jf, k| libc::sock_filter { code, jt, jf, k };
    let filter = [
        instruction(0x20, 0, 0, 4),
        instruction(0x15, 1, 0, 0xc000_003e),
        instruction(0x06, 0, 0, 0x8000_0000),
        instruction(0x20, 0, 0, 0),
        instruction(0x45, 2, 0, 0x4000_0000),
        instruction(0x15, 1, 0, libc::SYS_setsid as u32),
        instruction(0x15, 0, 1, libc::SYS_setpgid as u32),
        instruction(0x06, 0, 0, 0x0005_0000 | libc::EPERM as u32),
        instruction(0x06, 0, 0, 0x7fff_0000),
    ];
    let program = libc::sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_ptr().cast_mut(),
    };
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0
        || unsafe { libc::prctl(libc::PR_SET_SECCOMP, 2, &program) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Truncate UTF-8 text at a character boundary and report whether it changed.
///
/// # Parameters
/// - `value`: text buffer to bound.
/// - `limit`: maximum retained byte count.
fn cap_text(value: &mut String, limit: usize) -> bool {
    if value.len() <= limit {
        return false;
    }
    value.truncate(value.floor_char_boundary(limit));
    true
}

/// Map process completion to the protocol's assessment status.
///
/// # Parameters
/// - `timed_out`: whether the process exceeded its deadline.
/// - `is_module`: whether the child is a sealed native module.
/// - `exit_code`: child exit status when it terminated normally.
fn execution_status(timed_out: bool, is_module: bool, exit_code: Option<i32>) -> ExecutionStatus {
    if timed_out {
        ExecutionStatus::TimedOut
    } else if is_module && exit_code == Some(MODULE_INFRASTRUCTURE_EXIT_CODE) {
        // Portable module ABI convention: exit 75 means the module could not
        // perform its action because the sandbox platform was unavailable or
        // misconfigured. Keep the assessment pending instead of grading it as
        // a student failure.
        ExecutionStatus::PlatformError
    } else {
        ExecutionStatus::Completed
    }
}

/// Validate a module against the agent's standard private staging root.
///
/// # Parameters
/// - `module`: sealed module identity and package metadata.
/// - `module_args`: literal arguments passed to the verified executable.
fn validate_module_launch(
    module: &ModuleLaunch,
    module_args: &[String],
) -> Result<(PathBuf, Vec<String>), (ExecutionStatus, String)> {
    validate_module_launch_at(module, module_args, Path::new("/work/.thot/modules"))
}

/// Validate a module package, digest, path, and required guest capabilities.
///
/// The sealed module and its private staging directories are made traversable
/// only after digest verification so the demoted student identity can execute it.
///
/// # Parameters
/// - `module`: sealed module identity and package metadata.
/// - `module_args`: literal arguments passed to the verified executable.
/// - `module_root`: canonical private module staging directory.
fn validate_module_launch_at(
    module: &ModuleLaunch,
    module_args: &[String],
    module_root: &Path,
) -> Result<(PathBuf, Vec<String>), (ExecutionStatus, String)> {
    if module.module_id.is_empty() || module.version.is_empty() {
        return Err((
            ExecutionStatus::PlatformError,
            "module identity is incomplete".into(),
        ));
    }
    for required in &module.capabilities {
        if !capabilities()
            .iter()
            .any(|available| available.id == required.id && available.version == required.version)
        {
            return Err((
                ExecutionStatus::Unsupported,
                format!(
                    "guest agent lacks capability {}@{}",
                    required.id, required.version
                ),
            ));
        }
    }
    let path = &module.package_path;
    if !path.starts_with(module_root) || path == module_root {
        return Err((
            ExecutionStatus::PlatformError,
            "module path is outside the private module staging area".into(),
        ));
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| (ExecutionStatus::PlatformError, error.to_string()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() > 32 * 1024 * 1024
    {
        return Err((
            ExecutionStatus::PlatformError,
            "module package is not a bounded regular file".into(),
        ));
    }
    let actual =
        hash_file(path).map_err(|error| (ExecutionStatus::PlatformError, error.to_string()))?;
    if actual != module.package_sha256 {
        return Err((
            ExecutionStatus::PlatformError,
            "module package SHA-256 does not match its manifest".into(),
        ));
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| (ExecutionStatus::PlatformError, error.to_string()))?;
    let canonical_root = module_root
        .canonicalize()
        .map_err(|error| (ExecutionStatus::PlatformError, error.to_string()))?;
    if !canonical.starts_with(&canonical_root) {
        return Err((
            ExecutionStatus::PlatformError,
            "module path resolves outside its staging area".into(),
        ));
    }
    let has = |name| {
        module
            .capabilities
            .iter()
            .any(|cap| cap.id == name && cap.version == 1)
    };
    if has("module.linux-x86_64-elf") || (has("module.posix-shell") && has("module.standalone-cli"))
    {
        let traversable_boundary = canonical_root.parent().ok_or((
            ExecutionStatus::PlatformError,
            "module staging root has no parent".into(),
        ))?;
        let mut directory = canonical.parent();
        loop {
            let current = directory.ok_or((
                ExecutionStatus::PlatformError,
                "module path has no staging parent".into(),
            ))?;
            if !current.starts_with(traversable_boundary) {
                return Err((
                    ExecutionStatus::PlatformError,
                    "module staging path escaped its verified boundary".into(),
                ));
            }
            let metadata = fs::symlink_metadata(current)
                .map_err(|error| (ExecutionStatus::PlatformError, error.to_string()))?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err((
                    ExecutionStatus::PlatformError,
                    "module staging parent is not a regular directory".into(),
                ));
            }
            let permissions = metadata.permissions();
            let mode = permissions.mode();
            let traversable_mode = mode | 0o055;
            if traversable_mode != mode {
                fs::set_permissions(current, fs::Permissions::from_mode(traversable_mode))
                    .map_err(|error| (ExecutionStatus::PlatformError, error.to_string()))?;
            }
            if current == traversable_boundary {
                break;
            }
            directory = current.parent();
        }
        fs::set_permissions(&canonical, fs::Permissions::from_mode(0o555))
            .map_err(|e| (ExecutionStatus::PlatformError, e.to_string()))?;
        return Ok((canonical, module_args.to_vec()));
    }
    Err((
        ExecutionStatus::Unsupported,
        "only native ELF modules are supported".into(),
    ))
}

/// Construct a task response when validation prevents process execution.
///
/// # Parameters
/// - `task`: authenticated task whose identity must be echoed.
/// - `status`: protocol status explaining why execution did not start.
/// - `diagnostic`: bounded human-readable reason.
pub(crate) fn early_result(
    task: &ExecuteTaskRequest,
    status: ExecutionStatus,
    diagnostic: &str,
) -> ExecuteTaskResult {
    ExecuteTaskResult {
        capture: None,
        task_id: task.task_id.clone(),
        run_id: task.run_id.clone(),
        student_unit_id: task.student_unit_id.clone(),
        exit_code: None,
        signal: None,
        stdout: String::new(),
        stderr: String::new(),
        diagnostics: diagnostic.into(),
        elapsed_ms: 0,
        status,
        timed_out: false,
        resource_exceeded: false,
        platform_error: status == ExecutionStatus::PlatformError,
        cancelled: false,
        interrupted: false,
        truncated: false,
        output_manifest: None,
        failure: failure_of(status),
    }
}

/// Usual cause of a status without a result.
///
/// # Parameters
/// - `status`: how the task ended.
fn failure_of(status: ExecutionStatus) -> Option<FailureKind> {
    match status {
        ExecutionStatus::PlatformError => Some(FailureKind::Internal),
        ExecutionStatus::TimedOut => Some(FailureKind::Timeout),
        ExecutionStatus::Unsupported => Some(FailureKind::Contract),
        _ => None,
    }
}

/// Report a test that the VM could not start.
///
/// # Parameters
/// - `task`: requested test.
/// - `context`: text that explains the step.
/// - `error`: failure given by the system.
pub(crate) fn start_failure(
    task: &ExecuteTaskRequest,
    context: &str,
    error: &io::Error,
) -> ExecuteTaskResult {
    let mut result = early_result(
        task,
        ExecutionStatus::PlatformError,
        &format!("{context}{error}"),
    );
    if matches!(
        error.raw_os_error(),
        Some(libc::EAGAIN | libc::ENOMEM | libc::ENOSPC | libc::EMFILE | libc::ENFILE)
    ) {
        result.failure = Some(FailureKind::Resource);
    }
    result
}

/// Return the agent capabilities advertised during authentication.
///
/// # Parameters
/// This capability declaration does not accept parameters.
pub fn capabilities() -> Vec<PlatformCapability> {
    let mut capabilities = [
        "module.linux-x86_64-elf",
        "module.standalone-cli",
        "network.tcp-connect",
        "network.http-request",
        "module.posix-shell",
        "task.progress",
        "files.stage",
        "files.sha256",
        "delivery.request",
        "observation.raw-files",
        "virtiofs.input",
    ]
    .into_iter()
    .map(|id| PlatformCapability {
        id: id.into(),
        version: 1,
    })
    .collect::<Vec<_>>();
    capabilities.extend([1, 2].into_iter().map(|version| PlatformCapability {
        id: "module.native-args-context".into(),
        version,
    }));
    capabilities
}
/// Compute the SHA-256 identity of a file using bounded memory.
///
/// # Parameters
/// - `path`: file whose bytes are hashed.
fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// Drain a child stream while retaining at most the configured byte cap.
///
/// # Parameters
/// - `reader`: asynchronous child output stream.
/// - `cap`: maximum number of bytes retained in the returned text.
async fn read_capped<R: AsyncReadExt + Unpin>(
    mut reader: R,
    cap: usize,
) -> io::Result<(String, bool)> {
    let mut stored = Vec::with_capacity(cap.min(64 * 1024));
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        let remaining = cap.saturating_sub(stored.len());
        let keep = read.min(remaining);
        stored.extend_from_slice(&buffer[..keep]);
        truncated |= keep < read;
    }
    Ok((String::from_utf8_lossy(&stored).into_owned(), truncated))
}

/// Terminate a child process group and wait for its leader to exit.
///
/// # Parameters
/// - `child`: asynchronous process whose group should be terminated.
async fn kill_process_group(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

struct StagedFile {
    destination: PathBuf,
    temporary: PathBuf,
    total_size: u64,
    expected_sha256: String,
    next_chunk: u64,
    received: u64,
    file: std::fs::File,
}

pub struct StageStore {
    files: HashMap<String, StagedFile>,
}

impl StageStore {
    /// Create an empty receiver for authenticated staged-file chunks.
    ///
    /// # Parameters
    /// This constructor does not accept parameters.
    pub fn new() -> Self {
        Self {
            files: HashMap::new(),
        }
    }

    /// Stage a chunk beneath the guest's `/work` directory.
    ///
    /// # Parameters
    /// - `chunk`: authenticated file chunk with ordered offset and expected digest.
    pub fn stage(&mut self, chunk: StageFileChunkRequest) -> io::Result<StageFileChunkResult> {
        self.stage_at(chunk, Path::new("/work"))
    }
    /// Stage and verify one chunk beneath an explicit root directory.
    ///
    /// # Parameters
    /// - `chunk`: chunk payload, file identity, offset, and completion marker.
    /// - `root`: canonical parent directory that confines the staged destination.
    fn stage_at(
        &mut self,
        chunk: StageFileChunkRequest,
        root: &Path,
    ) -> io::Result<StageFileChunkResult> {
        const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024 * 1024;
        const MAX_CHUNK_BYTES: usize = 256 * 1024;
        if chunk.task_id.is_empty()
            || chunk.total_size > MAX_FILE_BYTES
            || chunk.bytes.len() > MAX_CHUNK_BYTES
            || (chunk.bytes.is_empty() && !chunk.final_chunk)
            || chunk.expected_sha256.len() != 64
            || !chunk.expected_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid file chunk limits or digest",
            ));
        }
        let root = fs::canonicalize(root)?;
        let relative = chunk.file_path.strip_prefix("/work/").ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "file path must be below /work")
        })?;
        let relative_path = Path::new(relative);
        if relative_path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsafe file path",
            ));
        }
        if chunk.chunk_index == 0 {
            if self.files.contains_key(&chunk.task_id) {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "duplicate file transfer",
                ));
            }
            let destination = root.join(relative_path);
            let parent = destination
                .parent()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file has no parent"))?;
            fs::create_dir_all(parent)?;
            let canonical_parent = fs::canonicalize(parent)?;
            if !canonical_parent.starts_with(&root) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "file path escapes /work",
                ));
            }
            // Tests run as another account and must reach the file, whatever the umask is.
            // They cannot list the folder.
            let private = root.join(".thot");
            for directory in canonical_parent
                .ancestors()
                .take_while(|directory| directory.starts_with(&private))
            {
                let mode = fs::metadata(directory)?.permissions().mode();
                fs::set_permissions(directory, fs::Permissions::from_mode(mode | 0o011))?;
            }
            if fs::symlink_metadata(&destination).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "destination already exists",
                ));
            }
            let task_component: String = chunk
                .task_id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .take(80)
                .collect();
            if task_component.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid transfer task ID",
                ));
            }
            let temporary = parent.join(format!(".thot-{task_component}.part"));
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            self.files.insert(
                chunk.task_id.clone(),
                StagedFile {
                    destination,
                    temporary,
                    total_size: chunk.total_size,
                    expected_sha256: chunk.expected_sha256.clone(),
                    next_chunk: 0,
                    received: 0,
                    file,
                },
            );
        }
        let transfer = self.files.get_mut(&chunk.task_id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "file transfer did not start at chunk zero",
            )
        })?;
        if chunk.chunk_index != transfer.next_chunk
            || chunk.total_size != transfer.total_size
            || chunk.expected_sha256 != transfer.expected_sha256
            || transfer.received + chunk.bytes.len() as u64 > transfer.total_size
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "out-of-order or inconsistent file chunk",
            ));
        }
        transfer.file.write_all(&chunk.bytes)?;
        transfer.received += chunk.bytes.len() as u64;
        transfer.next_chunk += 1;
        if !chunk.final_chunk {
            return Ok(StageFileChunkResult {
                task_id: chunk.task_id,
                complete: false,
                sha256: None,
            });
        }
        if transfer.received != transfer.total_size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "final chunk does not match declared size",
            ));
        }
        transfer.file.sync_all()?;
        let digest = hash_file(&transfer.temporary)?;
        if digest != transfer.expected_sha256 {
            let temporary = transfer.temporary.clone();
            self.files.remove(&chunk.task_id);
            let _ = fs::remove_file(temporary);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "staged file SHA-256 mismatch",
            ));
        }
        let staged = self.files.remove(&chunk.task_id).expect("transfer exists");
        fs::rename(&staged.temporary, &staged.destination)?;
        fs::set_permissions(&staged.destination, fs::Permissions::from_mode(0o444))?;
        Ok(StageFileChunkResult {
            task_id: chunk.task_id,
            complete: true,
            sha256: Some(digest),
        })
    }
}

impl Drop for StageStore {
    /// Remove incomplete temporary chunks when the receiver is dropped.
    ///
    /// # Parameters
    /// - `self`: staging state being discarded.
    fn drop(&mut self) {
        for transfer in self.files.values() {
            let _ = fs::remove_file(&transfer.temporary);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_input_extraction_verifies_digest_tree_limits_and_paths() {
        use sha2::{Digest, Sha256};
        use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

        let temporary = tempfile::tempdir().unwrap();
        let archive_path = temporary.path().join("input.tar");
        let archive_file = fs::File::create(&archive_path).unwrap();
        let mut builder = tar::Builder::new(archive_file);
        let mut header = tar::Header::new_ustar();
        header.set_size(5);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "nested/run.sh", &b"hello"[..])
            .unwrap();
        builder.finish().unwrap();
        let bytes = fs::read(&archive_path).unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let target = temporary.path().join("inputs/project");
        fs::create_dir(target.parent().unwrap()).unwrap();
        let (path, actual_hash) =
            extract_directory_archive(&archive_path, &target, 16, 2, &hash).unwrap();
        assert_eq!(PathBuf::from(path), target);
        assert_eq!(actual_hash, hash);
        assert_eq!(fs::read(target.join("nested/run.sh")).unwrap(), b"hello");
        assert_eq!(
            fs::metadata(target.join("nested/run.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o555
        );
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o555
        );

        let unsafe_path = temporary.path().join("unsafe.tar");
        let mut builder = tar::Builder::new(fs::File::create(&unsafe_path).unwrap());
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_cksum();
        builder
            .append_link(&mut header, "link", "../escape")
            .unwrap();
        builder.finish().unwrap();
        let unsafe_bytes = fs::read(&unsafe_path).unwrap();
        let unsafe_hash = format!("{:x}", Sha256::digest(&unsafe_bytes));
        let unsafe_target = temporary.path().join("inputs/unsafe");
        assert!(
            extract_directory_archive(&unsafe_path, &unsafe_target, 16, 2, &unsafe_hash).is_err()
        );
        assert!(!unsafe_target.exists());
    }

    /// Keep Bash and non-native operations free of nested virtualization groups.
    #[test]
    fn execution_groups_are_empty_for_bash_and_untrusted_modules() {
        let native = PlatformCapability {
            id: native_test::CAPABILITY.into(),
            version: 1,
        };
        assert!(
            execution_groups("bash/run", std::slice::from_ref(&native))
                .unwrap()
                .is_empty()
        );
        assert!(
            execution_groups("libvirt/import_ova", &[])
                .unwrap()
                .is_empty()
        );
    }

    /// Grant sealed Debian native virtualization modules the QEMU file group.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn debian_libvirt_modules_receive_only_required_virtualization_groups() {
        for capability in ["module.native-args-context", "module.standalone-cli"] {
            let sealed = [PlatformCapability {
                id: capability.into(),
                version: 1,
            }];
            for operation in [
                "libvirt/import_ova",
                "ova/inspect_disks",
                "libguestfs/disk_info",
            ] {
                assert_eq!(
                    execution_group_names(true, operation, &sealed),
                    ["kvm", "libvirt", "libvirt-qemu"]
                );
                assert!(execution_group_names(false, operation, &sealed).is_empty());
            }
            for operation in ["extern/libvirt", "bash/run"] {
                assert!(execution_group_names(true, operation, &sealed).is_empty());
            }
        }
    }

    #[test]
    fn tests_do_not_inherit_the_private_umask_of_the_agent() {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "umask"]);
        unsafe {
            command.pre_exec(|| {
                libc::umask(0o077);
                use_test_umask();
                Ok(())
            });
        }
        assert_eq!(command.output().unwrap().stdout, b"0022\n");
    }

    /// Let the test account open copied files when the agent creates private folders.
    #[test]
    fn copied_files_can_be_reached_by_the_test_account() {
        let root = tempfile::tempdir().unwrap();
        for folder in ["inputs", "results"] {
            // The Debian agent has umask 0077, so its folders start private.
            let private = root.path().join(".thot").join(folder);
            fs::create_dir_all(&private).unwrap();
            for directory in [private.parent().unwrap(), &private] {
                fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
            }
            let chunk = StageFileChunkRequest {
                task_id: format!("transfer-{folder}"),
                file_path: format!("/work/.thot/{folder}/file"),
                total_size: 3,
                expected_sha256: format!("{:x}", Sha256::digest(b"abc")),
                chunk_index: 0,
                final_chunk: true,
                bytes: b"abc".to_vec(),
            };
            assert!(
                StageStore::new()
                    .stage_at(chunk, root.path())
                    .unwrap()
                    .complete
            );
            for directory in [private.parent().unwrap(), &private] {
                let mode = fs::metadata(directory).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o711);
            }
        }
    }

    #[test]
    fn protected_credential_group_is_limited_to_the_ssh_operation() {
        let protected = PlatformCapability {
            id: "security.protected-credential-read".into(),
            version: 1,
        };
        assert_eq!(
            execution_group_names(false, "ssh/get_host_info", std::slice::from_ref(&protected)),
            ["thot-credentials"]
        );
        assert!(execution_group_names(false, "bash/run", &[protected]).is_empty());
        assert!(execution_group_names(false, "ssh/get_host_info", &[]).is_empty());
    }
    use tokio::io::BufReader;
    #[test]
    fn interrupted_and_wrong_digest_transfers_never_publish_input() {
        let root = tempfile::tempdir().unwrap();
        let chunk = StageFileChunkRequest {
            task_id: "transfer-1".into(),
            file_path: "/work/script.sh".into(),
            total_size: 6,
            expected_sha256: format!("{:x}", Sha256::digest(b"abcdef")),
            chunk_index: 0,
            final_chunk: false,
            bytes: b"abc".to_vec(),
        };
        let mut store = StageStore::new();
        assert!(!store.stage_at(chunk.clone(), root.path()).unwrap().complete);
        assert!(!root.path().join("script.sh").exists());
        drop(store);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
        let mut store = StageStore::new();
        let mut wrong = chunk.clone();
        wrong.final_chunk = true;
        wrong.bytes = b"WRONG!".to_vec();
        assert!(store.stage_at(wrong, root.path()).is_err());
        assert!(!root.path().join("script.sh").exists());
        let mut complete = chunk;
        complete.final_chunk = true;
        complete.bytes = b"abcdef".to_vec();
        assert!(store.stage_at(complete, root.path()).unwrap().complete);
        assert_eq!(fs::read(root.path().join("script.sh")).unwrap(), b"abcdef");
        assert_eq!(
            fs::metadata(root.path().join("script.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o444
        );
    }
    #[test]
    fn module_infrastructure_exit_is_not_a_student_failure() {
        assert_eq!(
            execution_status(false, true, Some(MODULE_INFRASTRUCTURE_EXIT_CODE)),
            ExecutionStatus::PlatformError
        );
        assert_eq!(
            execution_status(false, true, Some(1)),
            ExecutionStatus::Completed
        );
        assert_eq!(
            execution_status(false, false, Some(MODULE_INFRASTRUCTURE_EXIT_CODE)),
            ExecutionStatus::Completed
        );
        assert_eq!(
            execution_status(true, true, Some(MODULE_INFRASTRUCTURE_EXIT_CODE)),
            ExecutionStatus::TimedOut
        );
    }

    #[tokio::test]
    async fn capped_reader_drains_and_marks_truncation() {
        let input = BufReader::new(&b"abcdefgh"[..]);
        let (text, truncated) = read_capped(input, 3).await.unwrap();
        assert_eq!(text, "abc");
        assert!(truncated);
    }

    /// Validate executable module traversal after making its private directories readable.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn module_launch_verifies_digest_and_guest_capabilities() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("thot-module-test-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let package = root.join("entrypoint.sh");
        fs::write(&package, b"#!/bin/sh\nprintf module-ok\\n\n").unwrap();
        let digest = format!("{:x}", Sha256::digest(fs::read(&package).unwrap()));
        let module = ModuleLaunch {
            module_id: "thot.test.module".into(),
            version: "1.0.0".into(),
            package_sha256: digest,
            package_path: package.clone(),
            capabilities: vec![PlatformCapability {
                id: "module.posix-shell".into(),
                version: 1,
            }],
        };
        assert!(validate_module_launch_at(&module, &["arg".into()], &root).is_err());

        // Exercise the native launch path with a real ELF and argv, preserving the shell fixture above.
        let native_directory = root.join("digest");
        fs::create_dir_all(&native_directory).unwrap();
        let native_path = native_directory.join("module");
        fs::copy("/bin/echo", &native_path).unwrap();
        let native = ModuleLaunch {
            package_path: native_path.clone(),
            package_sha256: hash_file(&native_path).unwrap(),
            capabilities: vec![PlatformCapability {
                id: "module.linux-x86_64-elf".into(),
                version: 1,
            }],
            ..module.clone()
        };
        let (program, args) =
            validate_module_launch_at(&native, &["native-ok".into()], &root).unwrap();
        assert_eq!(
            fs::metadata(&root).unwrap().permissions().mode() & 0o005,
            0o005
        );
        assert_eq!(
            fs::metadata(&native_directory)
                .unwrap()
                .permissions()
                .mode()
                & 0o005,
            0o005
        );
        assert_eq!(
            fs::metadata(&program).unwrap().permissions().mode() & 0o555,
            0o555
        );
        assert_eq!(
            std::process::Command::new(program)
                .args(args)
                .output()
                .unwrap()
                .stdout,
            b"native-ok\n"
        );

        let mut bad_digest = module.clone();
        bad_digest.package_sha256 = "0".repeat(64);
        assert!(validate_module_launch_at(&bad_digest, &[], &root).is_err());

        let mut missing_capability = module;
        missing_capability.capabilities.push(PlatformCapability {
            id: "disk.inspect".into(),
            version: 999,
        });
        assert!(matches!(
            validate_module_launch_at(&missing_capability, &[], &root),
            Err((ExecutionStatus::Unsupported, _))
        ));
        fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn standalone_supervisor_bounds_binary_streams_and_kills_pipe_holders() {
        let mut command = Command::new("/bin/sh");
        command.process_group(0).args([
            "-c",
            r#"
            if read -r line; then exit 5; fi
            (printf '\377left'; yes a | head -c 100000) &
            (printf '\376right'; yes b | head -c 100000) >&2 &
            wait
            sleep 30 &
            exit 7
        "#,
        ]);
        let started = Instant::now();
        let (status, out, err) = supervise(command, 7, 9, Duration::from_secs(3))
            .await
            .unwrap();
        assert_eq!(status.unwrap().code(), Some(7));
        assert_eq!(&out.bytes[..5], b"\xffleft");
        assert_eq!(&err.bytes[..6], b"\xferight");
        assert_eq!((out.bytes.len(), err.bytes.len()), (7, 9));
        assert!(out.truncated && err.truncated);
        assert!(started.elapsed() < Duration::from_secs(3));

        let mut command = Command::new("/bin/sh");
        command
            .process_group(0)
            .args(["-c", "printf started; sleep 30"]);
        let (status, out, _) = supervise(command, 32, 32, Duration::from_millis(150))
            .await
            .unwrap();
        assert!(status.is_none());
        assert_eq!(out.bytes, b"started");
    }
    #[tokio::test]
    async fn standalone_signal_keeps_the_process_exit_status_absent() {
        use std::os::unix::process::ExitStatusExt;
        let mut command = Command::new("/bin/sh");
        command.process_group(0).args(["-c", "kill -TERM $$"]);
        let (status, _, _) = supervise(command, 16, 16, Duration::from_secs(2))
            .await
            .unwrap();
        let status = status.unwrap();
        assert_eq!(status.code(), None);
        assert_eq!(status.signal(), Some(libc::SIGTERM));
    }

    #[tokio::test]
    async fn dropping_standalone_supervision_kills_the_child_process_group() {
        use std::{process::Command as StdCommand, time::Duration};

        let temporary = tempfile::tempdir().unwrap();
        let pid_path = temporary.path().join("child.pid");
        let mut command = Command::from(StdCommand::new("/bin/sh"));
        command.arg("-c").arg(format!(
            "sleep 30 & echo $! > '{}' ; wait",
            pid_path.display()
        ));
        command.as_std_mut().process_group(0);
        let task = tokio::spawn(supervise(command, 1024, 1024, Duration::from_secs(30)));
        tokio::time::timeout(Duration::from_secs(2), async {
            while !pid_path.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("external child started");
        let child_pid: i32 = fs::read_to_string(&pid_path)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        task.abort();
        let _ = task.await;
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if unsafe { libc::kill(child_pid, 0) } != 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("cancelled process group was reaped");
    }
}
