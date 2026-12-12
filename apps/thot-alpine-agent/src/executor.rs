use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf},
    process::{Command as StdCommand, Stdio},
};
use thot_core::native_test;
use thot_core::sandbox_contracts::PlatformCapability;
use thot_core::sandbox_protocol::{
    ExecuteTaskRequest, ExecuteTaskResult, ExecutionStatus, InstallPackageRequest,
    InstallPackageResult, ModuleLaunch, StageFileChunkRequest, StageFileChunkResult, SyncRequest,
    SyncResult,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    time::{Duration, Instant, timeout},
};

const MODULE_INFRASTRUCTURE_EXIT_CODE: i32 = 75;

pub async fn execute_task(
    mut task: ExecuteTaskRequest,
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
        None => (PathBuf::from(&task.argv[0]), task.argv[1..].to_vec()),
    };
    let native = task.module.as_ref().is_some_and(|module| {
        module
            .capabilities
            .iter()
            .any(|cap| cap.id == native_test::CAPABILITY && cap.version >= 1)
    });
    let mut declared_outputs = None;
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
        if request.schema_version == native_test::OUTPUT_ABI_VERSION {
            if !task.module.as_ref().is_some_and(|module| {
                module.capabilities.iter().any(|capability| {
                    capability.id == native_test::CAPABILITY
                        && capability.version == native_test::OUTPUT_ABI_VERSION as u16
                })
            }) {
                return Ok(early_result(
                    &task,
                    ExecutionStatus::Unsupported,
                    "native module does not advertise output ABI v2",
                ));
            }
            let expected = format!("/run/thot/outputs/attempts/{}", task.task_id);
            if request.output_dir.as_deref() != Some(expected.as_str())
                || prepare_output_directory(&expected).is_err()
            {
                return Ok(early_result(
                    &task,
                    ExecutionStatus::PlatformError,
                    "cannot prepare the task-scoped output directory",
                ));
            }
            declared_outputs = Some((expected, request.output_specs.clone()));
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
    let module = task.module.clone();
    let supplementary_gids =
        match tokio::task::spawn_blocking(move || module_supplementary_gids(module.as_ref()))
            .await?
        {
            Ok(groups) => groups,
            Err(diagnostic) => {
                return Ok(early_result(
                    &task,
                    ExecutionStatus::PlatformError,
                    &diagnostic,
                ));
            }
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
                let (group_count, group_pointer) = if supplementary_gids.is_empty() {
                    (0, std::ptr::null())
                } else {
                    (supplementary_gids.len(), supplementary_gids.as_ptr())
                };
                if libc::setgroups(group_count, group_pointer) != 0 {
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
            return Ok(early_result(
                &task,
                ExecutionStatus::PlatformError,
                &format!("cannot launch test module: {e}"),
            ));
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
                    diagnostic = "Bash deadline exceeded".into();
                }
                output_manifest = manifest;
                if let Some((directory, specs)) = &declared_outputs
                    && verify_output_manifest(Path::new(directory), specs, output_manifest.as_ref())
                        .is_err()
                {
                    execution = ExecutionStatus::PlatformError;
                    exit_code = None;
                    output_manifest = None;
                    diagnostic = "native output manifest or file verification failed".into();
                }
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
        if output_manifest.is_some()
            && let Some((directory, _)) = &declared_outputs
            && let Err(error) = make_output_collectible(Path::new(directory))
        {
            execution = ExecutionStatus::PlatformError;
            exit_code = None;
            output_manifest = None;
            diagnostic = format!("cannot publish native test outputs to the host: {error}");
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
    })
}

fn cap_text(value: &mut String, limit: usize) -> bool {
    if value.len() <= limit {
        return false;
    }
    value.truncate(value.floor_char_boundary(limit));
    true
}

fn prepare_output_directory(path: &str) -> io::Result<()> {
    let expected_prefix = Path::new("/run/thot/outputs/attempts");
    let path = Path::new(path);
    if path.parent() != Some(expected_prefix)
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .is_none_or(|name| {
                name.is_empty()
                    || !name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsafe output path",
        ));
    }
    let output_root = Path::new("/run/thot/outputs");
    if fs::symlink_metadata(output_root)?.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "output mount is a symlink",
        ));
    }
    let attempts = expected_prefix;
    match fs::create_dir(attempts) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(attempts)?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unsafe output parent",
                ));
            }
        }
        Err(error) => return Err(error),
    }
    fs::set_permissions(attempts, fs::Permissions::from_mode(0o711))?;
    fs::create_dir(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    let path = path.to_string_lossy();
    let path = std::ffi::CString::new(path.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid output path"))?;
    if unsafe { libc::chown(path.as_ptr(), 1001, 1001) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn make_output_collectible(root: &Path) -> io::Result<()> {
    if root.parent() != Some(Path::new("/run/thot/outputs/attempts")) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsafe native output directory",
        ));
    }
    publish_output_tree(Path::new("/run/thot/outputs/attempts"), root)
}

fn publish_output_tree(attempts: &Path, root: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fn publish(path: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink() {
            return Ok(());
        }
        if metadata.is_dir() {
            for entry in fs::read_dir(path)? {
                publish(&entry?.path())?;
            }
            fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        } else if metadata.is_file() {
            fs::set_permissions(path, fs::Permissions::from_mode(0o644))?;
        }
        Ok(())
    }

    publish(attempts)?;
    publish(root)
}

fn verify_output_manifest(
    root: &Path,
    specs: &[native_test::OutputSpec],
    manifest: Option<&native_test::OutputManifest>,
) -> io::Result<()> {
    let manifest = manifest.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "ABI v2 omitted output manifest")
    })?;
    if manifest.schema_version != native_test::OUTPUT_ABI_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "wrong output manifest version",
        ));
    }
    let mut total_bytes = 0u64;
    for file in &manifest.files {
        let spec = specs
            .iter()
            .find(|spec| spec.role == file.role && spec.path == file.path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "undeclared output file"))?;
        let path = root.join(&spec.path);
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.len() != file.size_bytes
            || metadata.len() > spec.max_bytes
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "output file violates its declaration",
            ));
        }
        let mut input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        let mut digest = Sha256::new();
        let bytes = io::copy(&mut input, &mut digest)?;
        if bytes != file.size_bytes || format!("{:x}", digest.finalize()) != file.sha256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "output file digest mismatch",
            ));
        }
        total_bytes = total_bytes.saturating_add(bytes);
    }
    for spec in specs {
        if spec.required && !manifest.files.iter().any(|file| file.role == spec.role) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "required output is missing",
            ));
        }
    }
    if total_bytes > 2 * 1024 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "output manifest exceeds total limit",
        ));
    }
    Ok(())
}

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

fn validate_module_launch(
    module: &ModuleLaunch,
    module_args: &[String],
) -> Result<(PathBuf, Vec<String>), (ExecutionStatus, String)> {
    validate_module_launch_at(module, module_args, Path::new("/work/.thot/modules"))
}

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
    if !canonical.starts_with(module_root) {
        return Err((
            ExecutionStatus::PlatformError,
            "module path resolves outside its staging area".into(),
        ));
    }
    if module
        .capabilities
        .iter()
        .any(|c| c.id == "module.linux-x86_64-elf" && c.version == 1)
    {
        fs::set_permissions(&canonical, fs::Permissions::from_mode(0o555))
            .map_err(|e| (ExecutionStatus::PlatformError, e.to_string()))?;
        return Ok((canonical, module_args.to_vec()));
    }
    let mut args = vec![canonical.to_string_lossy().into_owned()];
    args.extend_from_slice(module_args);
    Ok((PathBuf::from("/bin/sh"), args))
}

fn early_result(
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
    }
}

pub fn capabilities() -> Vec<PlatformCapability> {
    let mut available = vec![
        PlatformCapability {
            id: native_test::CAPABILITY.into(),
            version: 1,
        },
        PlatformCapability {
            id: native_test::CAPABILITY.into(),
            version: native_test::OUTPUT_ABI_VERSION as u16,
        },
        PlatformCapability {
            id: "module.linux-x86_64-elf".into(),
            version: 1,
        },
        PlatformCapability {
            id: "observation.raw-files".into(),
            version: 1,
        },
        PlatformCapability {
            id: "delivery.request".into(),
            version: 1,
        },
        PlatformCapability {
            id: "task.progress".into(),
            version: 1,
        },
        PlatformCapability {
            id: "process.argv".into(),
            version: 1,
        },
        PlatformCapability {
            id: "files.stage".into(),
            version: 1,
        },
        PlatformCapability {
            id: "files.virtiofs-mount".into(),
            version: 1,
        },
        PlatformCapability {
            id: "files.sha256".into(),
            version: 1,
        },
        PlatformCapability {
            id: "module.posix-shell".into(),
            version: 1,
        },
    ];
    if Path::new("/etc/thot-student-network").is_file() {
        for id in [
            "network.tcp-connect",
            "network.ssh-password-auth",
            "network.http-request",
        ] {
            available.push(PlatformCapability {
                id: id.into(),
                version: 1,
            });
        }
        if Path::new("/usr/bin/nmap").is_file() {
            available.push(PlatformCapability {
                id: "network.nmap".into(),
                version: 1,
            });
        }
    }
    if ["/usr/bin/guestfish", "/usr/sbin/guestfish"]
        .iter()
        .any(|path| Path::new(path).is_file())
    {
        available.push(PlatformCapability {
            id: "disk.inspect".into(),
            version: 1,
        });
    }
    use std::os::unix::fs::FileTypeExt;
    if fs::metadata("/dev/kvm").is_ok_and(|metadata| metadata.file_type().is_char_device()) {
        available.push(PlatformCapability {
            id: "nested.kvm".into(),
            version: 1,
        });
    }
    if [
        "/usr/local/bin/VBoxManage",
        "/usr/bin/VBoxManage",
        "/bin/VBoxManage",
    ]
    .iter()
    .any(|path| Path::new(path).is_file())
    {
        available.push(PlatformCapability {
            id: "virtualbox.manage".into(),
            version: 1,
        });
    }
    if libvirt_system_installed() {
        available.push(PlatformCapability {
            id: "libvirt.system".into(),
            version: 1,
        });
    }
    available
}

fn libvirt_system_installed() -> bool {
    group_id("libvirt").ok().flatten().is_some()
        && ["/usr/bin/virsh", "/usr/bin/qemu-system-x86_64"]
            .iter()
            .all(|path| Path::new(path).is_file())
}

fn module_supplementary_gids(module: Option<&ModuleLaunch>) -> Result<Vec<libc::gid_t>, String> {
    let Some(module) = module else {
        return Ok(Vec::new());
    };
    let needs_libvirt = module
        .capabilities
        .iter()
        .any(|capability| capability.id == "libvirt.system" && capability.version == 1);
    if !needs_libvirt {
        return Ok(Vec::new());
    }
    let gid = group_id("libvirt")?.ok_or_else(|| {
        "module requires libvirt.system but the libvirt group is missing".to_owned()
    })?;
    if !libvirt_system_socket_ready() {
        ensure_guest_libvirt_services()?;
    }
    if !libvirt_system_socket_ready() {
        return Err(
            "module requires libvirt.system but the restricted libvirt socket is unavailable"
                .into(),
        );
    }
    Ok(vec![gid])
}

fn ensure_guest_libvirt_services() -> Result<(), String> {
    // Alpine's modular libvirt daemons may not have started yet when the
    // guest agent accepts its first task. Start only the fixed, platform-owned
    // service set; never accept service names or commands from a project.
    let service_manager = ["/sbin/rc-service", "/usr/sbin/rc-service"]
        .iter()
        .find(|path| Path::new(path).is_file());
    let Some(service_manager) = service_manager else {
        return Ok(());
    };
    let mut failures = Vec::new();
    for service in [
        "dbus",
        "polkit",
        "virtlogd",
        "virtlockd",
        "virtqemud",
        "virtproxyd",
    ] {
        let result = StdCommand::new("/bin/busybox")
            .args([
                "timeout",
                "-s",
                "KILL",
                "30",
                service_manager,
                service,
                "start",
            ])
            .output()
            .map_err(|error| {
                format!("could not start Alpine libvirt service {service}: {error}")
            })?;
        if !result.status.success() {
            let stderr = String::from_utf8_lossy(&result.stderr).trim().to_owned();
            let stdout = String::from_utf8_lossy(&result.stdout).trim().to_owned();
            failures.push(format!(
                "{service} exit={} stdout={stdout:?} stderr={stderr:?}",
                result.status
            ));
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if libvirt_system_socket_ready() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !failures.is_empty() {
        return Err(format!(
            "could not initialize guest-local libvirt services: {}",
            failures.join("; ")
        ));
    }
    Ok(())
}

fn group_id(name: &str) -> Result<Option<libc::gid_t>, String> {
    let groups = fs::read_to_string("/etc/group").map_err(|error| error.to_string())?;
    for line in groups.lines() {
        let fields = line.split(':').collect::<Vec<_>>();
        if fields.len() >= 3 && fields[0] == name {
            let gid = fields[2]
                .parse::<libc::gid_t>()
                .map_err(|error| format!("invalid GID for `{name}` group: {error}"))?;
            return Ok(Some(gid));
        }
    }
    Ok(None)
}

fn libvirt_system_socket_ready() -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    let Some(gid) = group_id("libvirt").ok().flatten() else {
        return false;
    };
    ["/run/libvirt/libvirt-sock", "/var/run/libvirt/libvirt-sock"]
        .iter()
        .filter_map(|path| fs::symlink_metadata(path).ok())
        .any(|metadata| {
            metadata.file_type().is_socket()
                && metadata.gid() == gid
                && metadata.permissions().mode() & 0o060 == 0o060
        })
}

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
    pub fn new() -> Self {
        Self {
            files: HashMap::new(),
        }
    }

    pub fn stage(&mut self, chunk: StageFileChunkRequest) -> io::Result<StageFileChunkResult> {
        self.stage_at(chunk, Path::new("/work"))
    }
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
    fn drop(&mut self) {
        for transfer in self.files.values() {
            let _ = fs::remove_file(&transfer.temporary);
        }
    }
}

pub async fn install_package(task: InstallPackageRequest) -> InstallPackageResult {
    let start = Instant::now();
    if task.package_name.is_empty()
        || !task
            .package_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    {
        return package_error(task.task_id, "invalid package name", start);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(manager) = package_manager_in_path(&path) else {
        return package_error(
            task.task_id,
            "guest platform has neither apk nor apt-get; package installation is unavailable",
            start,
        );
    };
    let output = package_install_command(manager, &task.package_name)
        .output()
        .await;
    match output {
        Ok(o) => {
            let mut stdout = String::from_utf8_lossy(&o.stdout).into_owned();
            let mut stderr = String::from_utf8_lossy(&o.stderr).into_owned();
            let truncated = cap_text(&mut stdout, 48 * 1024) | cap_text(&mut stderr, 48 * 1024);
            InstallPackageResult {
                task_id: task.task_id,
                exit_code: o.status.code(),
                stdout,
                stderr,
                diagnostics: String::new(),
                elapsed_ms: start.elapsed().as_millis(),
                timed_out: matches!(o.status.code(), Some(124 | 137)),
                truncated,
            }
        }
        Err(e) => package_error(task.task_id, &e.to_string(), start),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GuestPackageManager {
    Apk,
    AptGet,
}

fn package_manager_in_path(path: &std::ffi::OsStr) -> Option<GuestPackageManager> {
    if command_available_in_path("apk", path) {
        Some(GuestPackageManager::Apk)
    } else if command_available_in_path("apt-get", path) {
        Some(GuestPackageManager::AptGet)
    } else {
        None
    }
}

fn package_install_command(manager: GuestPackageManager, package: &str) -> Command {
    let mut command = Command::new("timeout");
    command.args(["-k", "5", "300"]);
    match manager {
        GuestPackageManager::Apk => {
            command.args(["apk", "add", "--no-progress", package]);
        }
        GuestPackageManager::AptGet => {
            command
                .args([
                    "apt-get",
                    "install",
                    "-y",
                    "--no-install-recommends",
                    package,
                ])
                .env("DEBIAN_FRONTEND", "noninteractive");
        }
    }
    command
}

fn command_available_in_path(command: &str, path: &std::ffi::OsStr) -> bool {
    std::env::split_paths(path).any(|directory| {
        let candidate = directory.join(command);
        fs::metadata(candidate).is_ok_and(|metadata| {
            use std::os::unix::fs::PermissionsExt;
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
        })
    })
}

fn package_error(task_id: String, message: &str, start: Instant) -> InstallPackageResult {
    InstallPackageResult {
        task_id,
        exit_code: None,
        stdout: String::new(),
        stderr: String::new(),
        diagnostics: message.to_string(),
        elapsed_ms: start.elapsed().as_millis(),
        timed_out: false,
        truncated: false,
    }
}

pub async fn sync(task: SyncRequest) -> SyncResult {
    let start = Instant::now();
    match Command::new("sync").status().await {
        Ok(status) => SyncResult {
            task_id: task.task_id,
            exit_code: status.code(),
            stdout: String::new(),
            stderr: String::new(),
            diagnostics: String::new(),
            elapsed_ms: start.elapsed().as_millis(),
            timed_out: false,
            truncated: false,
        },
        Err(error) => SyncResult {
            task_id: task.task_id,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            diagnostics: error.to_string(),
            elapsed_ms: start.elapsed().as_millis(),
            timed_out: false,
            truncated: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;
    use thot_core::sandbox_contracts::PlatformCapability;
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
    fn native_outputs_are_readable_by_the_host_collector() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let attempts = root.path().join("attempts");
        let task = attempts.join("task-1");
        fs::create_dir_all(&task).unwrap();
        fs::set_permissions(&attempts, fs::Permissions::from_mode(0o711)).unwrap();
        fs::set_permissions(&task, fs::Permissions::from_mode(0o700)).unwrap();
        let output = task.join("capture.png");
        fs::write(&output, b"image").unwrap();
        fs::set_permissions(&output, fs::Permissions::from_mode(0o600)).unwrap();

        publish_output_tree(&attempts, &task).unwrap();

        assert_eq!(
            fs::metadata(&attempts).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            fs::metadata(&task).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            fs::metadata(&output).unwrap().permissions().mode() & 0o777,
            0o644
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

    #[test]
    fn package_manager_detection_supports_alpine_and_debian_guests() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().as_os_str();
        assert_eq!(package_manager_in_path(path), None);
        let apk = directory.path().join("apk");
        fs::write(&apk, b"binary").unwrap();
        fs::set_permissions(&apk, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            package_manager_in_path(path),
            Some(GuestPackageManager::Apk)
        );

        fs::remove_file(apk).unwrap();
        let apt = directory.path().join("apt-get");
        fs::write(&apt, b"binary").unwrap();
        fs::set_permissions(&apt, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            package_manager_in_path(path),
            Some(GuestPackageManager::AptGet)
        );
    }

    #[tokio::test]
    async fn capped_reader_drains_and_marks_truncation() {
        let input = BufReader::new(&b"abcdefgh"[..]);
        let (text, truncated) = read_capped(input, 3).await.unwrap();
        assert_eq!(text, "abc");
        assert!(truncated);
    }

    #[test]
    fn module_launch_verifies_digest_and_guest_capabilities() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("thot-module-test-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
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
        assert!(validate_module_launch_at(&module, &["arg".into()], &root).is_ok());

        // Exercise the native launch path with a real ELF and argv, preserving the shell fixture above.
        let native_path = root.join("module");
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
            StdCommand::new(program).args(args).output().unwrap().stdout,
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
}
