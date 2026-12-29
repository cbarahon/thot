//! Purpose: Build and verify the immutable Debian cloud baseline used by Thot KVM runs.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-14.

use std::{
    fs,
    io::Read,
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use thot_core::sandbox_contracts::provider::{
    Ownership, PreparationContext, ProviderConfiguration,
};

const DIAGNOSTIC_LIMIT: usize = 16 * 1024;
/// Start of the line that reports how a preparation script ended.
/// `virt-customize` itself ends with 1 whatever the exit code of the script is.
const SCRIPT_EXIT_CODE: &str = "thot-script-exit-code=";
/// Use only the official packages of the release that is in the image.
const SOURCES_COMMAND: &str = "set -eu; . /etc/os-release; : \"${VERSION_CODENAME:?the image has no Debian release name}\"; rm -f /etc/apt/sources.list /etc/apt/sources.list.d/* && install -d -m 0755 /etc/apt/sources.list.d && printf '%s\\n' 'Types: deb' 'URIs: https://deb.debian.org/debian' \"Suites: $VERSION_CODENAME $VERSION_CODENAME-updates\" 'Components: main' 'Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg' > /etc/apt/sources.list.d/debian.sources && printf '%s\\n' 'Types: deb' 'URIs: https://security.debian.org/debian-security' \"Suites: $VERSION_CODENAME-security\" 'Components: main' 'Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg' > /etc/apt/sources.list.d/security.sources";
const FINALIZE_AGENT_COMMAND: &str = "if getent group libvirt-qemu >/dev/null 2>&1; then usermod -aG libvirt-qemu thot-student || exit $?; fi && systemctl enable thot-agent.service && rm -f /etc/systemd/system/network-online.target.wants/systemd-networkd-wait-online.service && cloud-init clean --logs --seed && truncate -s 0 /etc/machine-id && install -d -m 0755 /var/lib/thot && dpkg-query -W -f='${binary:Package}=${Version}\\n' > /var/lib/thot/package-versions.txt";

/// Results and diagnostics captured while preparing the Debian image.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PreparationRecord {
    /// Requested Debian packages included in the baseline.
    pub packages: Vec<String>,
    /// Exact package versions installed in the baseline.
    pub package_versions: Vec<String>,
    /// Ordered preparation script outcomes.
    pub scripts: Vec<ScriptResult>,
    /// Version of the image used to build the baseline.
    pub release: String,
    /// Address and digest of that image.
    pub image_url: String,
    pub image_sha512: String,
}

/// Outcome of one frozen preparation script.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ScriptResult {
    /// Project-relative or built-in script identity.
    pub path: String,
    /// Exit status, if the script ran to completion.
    pub exit_code: Option<i32>,
    /// Bounded diagnostic text captured from the script.
    pub diagnostic: String,
}

/// Captured process result with bounded stdout and stderr buffers.
#[derive(Debug)]
pub(super) struct BoundedOutput {
    /// Process exit status returned by the direct child.
    pub status: ExitStatus,
    /// At most the configured diagnostic limit of stdout.
    pub stdout: Vec<u8>,
    /// At most the configured diagnostic limit of stderr.
    pub stderr: Vec<u8>,
}

/// Prepare an image using the pinned agent, Debian packages, and frozen scripts.
///
/// This customizes a private disk image and creates no virtual machine. Student
/// networking remains disabled; apt is configured to use Debian mirrors, and
/// project scripts run through libguestfs with networking disabled.
///
/// # Parameters
/// - `config`: frozen Debian image, package, agent, and script settings.
/// - `image`: verified source cloud image path.
/// - `context`: run ownership and cancellation context.
/// - `owner`: journal interface for resources created during preparation.
/// - `deadline`: absolute deadline shared by the complete preparation sequence.
pub fn build_debian(
    config: &ProviderConfiguration,
    image: &Path,
    context: &PreparationContext,
    _owner: &mut dyn Ownership,
    deadline: Instant,
) -> Result<PreparationRecord, String> {
    ensure_running(context, deadline)?;
    let unit = image.with_file_name(".thot-agent.service");
    fs::write(
        &unit,
        include_str!("../../../deploy/native/thot-agent.service"),
    )
    .map_err(|error| error.to_string())?;

    let mut command = Command::new("virt-customize");
    thot_provider_kvm::allow_guestfs_network(&mut command);
    command
        .arg("--network")
        .arg("-a")
        .arg(image)
        .args(["--upload"])
        .arg(format!("{}:/usr/local/bin/thot-agent", config.agent.display()))
        .args(["--upload"])
        .arg(format!(
            "{}:/etc/systemd/system/thot-agent.service",
            unit.display()
        ))
        .args([
            "--run-command",
            "chmod 0755 /usr/local/bin/thot-agent && chmod 0644 /etc/systemd/system/thot-agent.service",
        ])
        .args([
            "--run-command",
            SOURCES_COMMAND,
        ]);
    command.args([
        "--run-command",
        "groupadd --gid 1001 thot-student && useradd --uid 1001 --gid 1001 --create-home --shell /bin/bash --password '!' thot-student",
    ]);
    if !config.packages.is_empty() {
        command
            .arg("--run-command")
            .arg(format!(
                "{}; apt-get update",
                thot_provider_kvm::WAIT_FOR_NETWORK
            ))
            .arg("--install")
            .arg(config.packages.join(","));
    }
    command.args(["--run-command", FINALIZE_AGENT_COMMAND]);
    let setup_result = run_cancellable(
        &mut command,
        deadline,
        &context.cancel,
        "Debian image setup",
    );
    let _ = fs::remove_file(&unit);
    let setup_output = setup_result?;
    if !setup_output.status.success() {
        return Err(format!(
            "Debian package and agent setup failed: {}",
            String::from_utf8_lossy(&setup_output.stderr)
        ));
    }

    let package_version_file = image
        .parent()
        .ok_or("prepared image has no parent directory")?
        .join("package-versions.txt");
    let mut copy = Command::new("virt-copy-out");
    copy.arg("-a")
        .arg(image)
        .arg("/var/lib/thot/package-versions.txt")
        .arg(image.parent().unwrap());
    let copy_output = run_cancellable(
        &mut copy,
        deadline,
        &context.cancel,
        "package-version collection",
    )?;
    if !copy_output.status.success() {
        return Err(format!(
            "cannot collect installed Debian package versions: {}",
            String::from_utf8_lossy(&copy_output.stderr)
        ));
    }
    let version_metadata =
        fs::metadata(&package_version_file).map_err(|error| error.to_string())?;
    if !version_metadata.is_file() || version_metadata.len() > 256 * 1024 {
        let _ = fs::remove_file(&package_version_file);
        return Err("installed package-version record is not a bounded regular file".into());
    }
    let package_versions = fs::read_to_string(&package_version_file)
        .map_err(|error| error.to_string())?
        .lines()
        .map(str::to_owned)
        .collect();
    fs::remove_file(package_version_file).map_err(|error| error.to_string())?;

    let mut scripts = Vec::new();
    for (index, script) in config.preparation_scripts.iter().enumerate() {
        ensure_running(context, deadline)?;
        let staged = image.with_file_name(format!(".thot-preparation-{index}.sh"));
        fs::write(&staged, config.script(script)?).map_err(|error| error.to_string())?;
        let mut customize = Command::new("virt-customize");
        customize
            .arg("--no-network")
            .arg("-a")
            .arg(image)
            .args(["--upload"])
            .arg(format!(
                "{}:/tmp/thot-preparation-{index}.sh",
                staged.display()
            ))
            .args(["--run-command"])
            .arg(script_command(index));
        customize
            .args(["--run-command"])
            .arg(format!("rm -f /tmp/thot-preparation-{index}.sh"));
        let script_deadline =
            deadline.min(Instant::now() + Duration::from_secs(u64::from(script.timeout_seconds)));
        let result = run_cancellable(
            &mut customize,
            script_deadline,
            &context.cancel,
            &format!("preparation script {}", script.path),
        );
        let _ = fs::remove_file(&staged);
        let output = result?;
        if !output.status.success() {
            return Err(script_failure(
                &script.path,
                &String::from_utf8_lossy(&output.stderr),
            ));
        }
        scripts.push(ScriptResult {
            path: script.path.clone(),
            exit_code: output.status.code(),
            diagnostic: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let mut sanitize = Command::new("virt-customize");
    sanitize
        .arg("--no-network")
        .arg("-a")
        .arg(image)
        .args([
            "--run-command",
            "cloud-init clean --logs --seed && rm -rf /var/lib/cloud && truncate -s 0 /etc/machine-id && rm -f /etc/thot-agent-token /etc/thot-agent.env /tmp/thot-preparation-*.sh",
        ]);
    let sanitize_output = run_cancellable(
        &mut sanitize,
        deadline,
        &context.cancel,
        "Debian baseline sanitation",
    )?;
    if !sanitize_output.status.success() {
        return Err(format!(
            "Debian baseline sanitation failed: {}",
            String::from_utf8_lossy(&sanitize_output.stderr)
        ));
    }
    ensure_running(context, deadline)?;
    Ok(PreparationRecord {
        packages: config.packages.clone(),
        package_versions,
        scripts,
        release: config.image()?.version.clone(),
        image_url: config.image()?.url.clone(),
        image_sha512: config.image()?.sha512.clone(),
    })
}

/// Command that runs a preparation script and reports its exit code when it fails.
///
/// # Parameters
/// - `index`: position of the script in the plan.
fn script_command(index: usize) -> String {
    format!(
        "THOT_IMAGE_CUSTOMIZATION=1 /bin/sh /tmp/thot-preparation-{index}.sh || {{ code=$?; printf '\\n{SCRIPT_EXIT_CODE}%s\\n' \"$code\" >&2; exit \"$code\"; }}"
    )
}

/// Explain why a preparation script failed.
///
/// The text after the exit code comes from `virt-customize` and is left out.
///
/// # Parameters
/// - `path`: script as written in the assessment.
/// - `stderr`: error output of `virt-customize`, which includes that of the script.
fn script_failure(path: &str, stderr: &str) -> String {
    // `virt-customize` repeats the command in its own message, so only a line that
    // starts with the text and has a number is the report.
    let reported = stderr.rmatch_indices(SCRIPT_EXIT_CODE).find_map(|(at, _)| {
        let output = &stderr[..at];
        let code = stderr[at + SCRIPT_EXIT_CODE.len()..].lines().next()?;
        (output.is_empty() || output.ends_with('\n')).then_some(())?;
        Some((output, code.trim().parse::<i32>().ok()?))
    });
    match reported {
        Some((output, code)) => format!(
            "Debian preparation script {path} ended with exit code {code}: {}",
            output.trim()
        ),
        None => format!(
            "Debian preparation script {path} could not be run: {}",
            stderr.trim()
        ),
    }
}

/// Run a child in a new process group, drain both streams, and honor cancellation and deadline.
///
/// # Parameters
/// - `command`: fully configured executable and literal arguments.
/// - `deadline`: absolute upper bound for this process.
/// - `cancel`: shared run cancellation flag.
/// - `label`: operation name used in failure diagnostics.
pub(super) fn run_cancellable(
    command: &mut Command,
    deadline: Instant,
    cancel: &AtomicBool,
    label: &str,
) -> Result<BoundedOutput, String> {
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = command
        .spawn()
        .map_err(|error| format!("{label}: {error}"))?;
    let stdout = child.stdout.take().ok_or("child stdout was not piped")?;
    let stderr = child.stderr.take().ok_or("child stderr was not piped")?;
    let stdout_reader = thread::spawn(move || read_bounded(stdout));
    let stderr_reader = thread::spawn(move || read_bounded(stderr));

    let status = loop {
        if cancel.load(Ordering::SeqCst) {
            terminate_group(&mut child);
            let _ = join_reader(stdout_reader);
            let _ = join_reader(stderr_reader);
            return Err(format!("{label} cancelled"));
        }
        if Instant::now() >= deadline {
            terminate_group(&mut child);
            let _ = join_reader(stdout_reader);
            let _ = join_reader(stderr_reader);
            return Err(format!("{label} exceeded its deadline"));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(error) => {
                terminate_group(&mut child);
                let _ = join_reader(stdout_reader);
                let _ = join_reader(stderr_reader);
                return Err(format!("{label}: {error}"));
            }
        }
    };
    Ok(BoundedOutput {
        status,
        stdout: join_reader(stdout_reader)?,
        stderr: join_reader(stderr_reader)?,
    })
}

/// Read a process stream completely while retaining at most the diagnostic limit.
///
/// # Parameters
/// - `reader`: child stdout or stderr pipe.
fn read_bounded(mut reader: impl Read) -> Result<Vec<u8>, String> {
    const OMITTED: &[u8] = b"\n[... process output omitted ...]\n";
    let first_limit = (DIAGNOSTIC_LIMIT - OMITTED.len()) / 2;
    let tail_limit = DIAGNOSTIC_LIMIT - OMITTED.len() - first_limit;
    let mut first = Vec::with_capacity(first_limit);
    let mut tail = Vec::with_capacity(tail_limit);
    let mut buffer = [0u8; 8192];
    loop {
        let count = reader
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            if tail.is_empty() {
                return Ok(first);
            }
            first.extend_from_slice(OMITTED);
            first.extend_from_slice(&tail);
            return Ok(first);
        }
        let chunk = &buffer[..count];
        let first_count = first_limit.saturating_sub(first.len()).min(chunk.len());
        first.extend_from_slice(&chunk[..first_count]);
        let remaining = &chunk[first_count..];
        if !remaining.is_empty() {
            tail.extend_from_slice(remaining);
            if tail.len() > tail_limit {
                let excess = tail.len() - tail_limit;
                tail.drain(..excess);
            }
        }
    }
}

/// Stop the child process group, allowing a short graceful shutdown before force-kill.
///
/// # Parameters
/// - `child`: live direct child whose process-group ID is used for termination.
fn terminate_group(child: &mut Child) {
    let group = -(child.id() as i32);
    unsafe {
        libc::kill(group, libc::SIGTERM);
    }
    let grace = Instant::now() + Duration::from_secs(2);
    while Instant::now() < grace {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    unsafe {
        libc::kill(group, libc::SIGKILL);
    }
    let _ = child.wait();
}

/// Join a bounded output reader and report a panic or I/O error.
///
/// # Parameters
/// - `reader`: thread draining one child process stream.
fn join_reader(reader: thread::JoinHandle<Result<Vec<u8>, String>>) -> Result<Vec<u8>, String> {
    reader
        .join()
        .map_err(|_| "process output reader panicked".to_owned())?
}

/// Reject cancelled or expired preparation before starting another operation.
///
/// # Parameters
/// - `context`: run cancellation state.
/// - `deadline`: absolute deadline for the complete baseline build.
fn ensure_running(context: &PreparationContext, deadline: Instant) -> Result<(), String> {
    if context.cancel.load(Ordering::SeqCst) {
        return Err("Debian preparation cancelled".into());
    }
    if Instant::now() >= deadline {
        return Err("Debian preparation exceeded its overall deadline".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_finalization_only_uses_the_optional_libvirt_qemu_group() {
        assert!(FINALIZE_AGENT_COMMAND.contains(
            "if getent group libvirt-qemu >/dev/null 2>&1; then usermod -aG libvirt-qemu thot-student"
        ));
        assert!(FINALIZE_AGENT_COMMAND.contains("systemctl enable thot-agent.service"));
    }

    #[test]
    fn failed_script_shows_its_own_exit_code() {
        let directory = tempfile::tempdir().unwrap();
        let script = directory.path().join("script.sh");
        fs::write(&script, "printf 'package is missing' >&2; exit 3").unwrap();
        let command =
            script_command(0).replace("/tmp/thot-preparation-0.sh", script.to_str().unwrap());
        let output = Command::new("sh").args(["-c", &command]).output().unwrap();
        assert_eq!(output.status.code(), Some(3));
        let stderr = String::from_utf8(output.stderr).unwrap()
            + &format!("virt-customize: error: {command}: command exited with an error\n");
        assert_eq!(
            script_failure("definition/prep/bad.sh", &stderr),
            "Debian preparation script definition/prep/bad.sh ended with exit code 3: package is missing"
        );
    }

    #[test]
    fn failure_before_the_script_starts_has_no_exit_code() {
        assert_eq!(
            script_failure("definition/prep/bad.sh", "virt-customize: no kernel\n"),
            "Debian preparation script definition/prep/bad.sh could not be run: virt-customize: no kernel"
        );
    }

    /// Ensure noisy subprocesses cannot use unbounded memory for captured diagnostics.
    #[test]
    fn command_output_is_drained_but_bounded() {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "head -c 100000 /dev/zero; head -c 100000 /dev/zero >&2",
        ]);
        let output = run_cancellable(
            &mut command,
            Instant::now() + Duration::from_secs(5),
            &AtomicBool::new(false),
            "output test",
        )
        .unwrap();
        assert!(output.status.success());
        assert!(output.stdout.len() <= DIAGNOSTIC_LIMIT);
        assert!(output.stderr.len() <= DIAGNOSTIC_LIMIT);
        assert!(output.stdout.len() > DIAGNOSTIC_LIMIT - 64);
        assert!(output.stderr.len() > DIAGNOSTIC_LIMIT - 64);
    }

    /// Ensure cancellation terminates the child process group promptly.
    #[test]
    fn command_cancellation_terminates_process_group() {
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let trigger = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            signal.store(true, Ordering::SeqCst);
        });
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30"]);
        let started = Instant::now();
        let result = run_cancellable(
            &mut command,
            started + Duration::from_secs(10),
            &cancel,
            "cancel test",
        );
        trigger.join().unwrap();
        assert!(result.unwrap_err().contains("cancelled"));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    /// Ensure a subprocess is terminated when the caller's deadline expires.
    #[test]
    fn command_deadline_terminates_process_group() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30"]);
        let result = run_cancellable(
            &mut command,
            Instant::now() + Duration::from_millis(100),
            &AtomicBool::new(false),
            "deadline test",
        );
        assert!(result.unwrap_err().contains("deadline"));
    }
}
