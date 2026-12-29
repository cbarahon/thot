//! Processes of one student, in a systemd group (a scope) that a normal user can create.
//!
//! The group limits what they use together, and can stop them all at once.
use std::{
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

use thot_core::sandbox_contracts::provider::ProviderConfiguration;

/// Processes that a student can have at the same time.
const MAX_PROCESSES: u32 = 4096;
/// Time to wait until the processes of a student have ended.
const STOP_LIMIT: Duration = Duration::from_secs(20);

/// Name of the group of a student.
pub fn unit(uuid: &str) -> String {
    format!("thot-local-{uuid}.scope")
}

/// Check that systemd can create the groups for this account.
pub fn check() -> Result<(), String> {
    version()?;
    Command::new("systemd-run")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .map(drop)
        .map_err(|error| format!("the local platform needs systemd-run: {error}"))
}

/// Return the main number of the version of systemd.
fn version() -> Result<u32, String> {
    let output = systemctl(&["show", "--property=Version", "--value"])?;
    if !output.status.success() {
        return Err(format!(
            "the local platform needs the systemd user manager: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let number = text.trim().split(|c: char| !c.is_ascii_digit()).next();
    number
        .and_then(|number| number.parse().ok())
        .ok_or_else(|| format!("the version of systemd is not known: {}", text.trim()))
}

/// Return a command that becomes the given program, inside its own group.
///
/// # Parameters
/// - `unit`: name of the group.
/// - `config`: memory and processors that the group can use.
pub fn command_in_group(unit: &str, config: &ProviderConfiguration) -> Result<Command, String> {
    let mut command = Command::new("systemd-run");
    command.args(["--user", "--scope", "--quiet", "--collect"]);
    command.arg(format!("--unit={unit}"));
    for property in [
        format!("MemoryMax={}M", config.memory_mib),
        "MemorySwapMax=0".into(),
        format!("CPUQuota={}%", u64::from(config.cpus) * 100),
        format!("TasksMax={MAX_PROCESSES}"),
    ] {
        command.arg(format!("--property={property}"));
    }
    // Without memory, only the process that asked for it ends, as in a virtual machine. Otherwise
    // systemd would also stop the agent. Earlier versions never do it for this kind of group.
    if version()? >= 253 {
        command.arg("--property=OOMPolicy=continue");
    }
    command.arg("--");
    Ok(command)
}

/// Kill all the processes of a group and wait until they have ended.
///
/// A group that does not exist, for example after a restart of the computer, is not an error.
pub fn stop(unit: &str) -> Result<(), String> {
    let deadline = Instant::now() + STOP_LIMIT;
    loop {
        let output = systemctl(&["show", "--property=ActiveState", "--value", unit])?;
        if !output.status.success() {
            return Err(format!(
                "cannot find out whether tests are still running: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let state = String::from_utf8_lossy(&output.stdout);
        if matches!(state.trim(), "inactive" | "failed") {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("the processes in {unit} did not end"));
        }
        // It fails if the group ended just now, which the next turn finds out.
        systemctl(&["kill", "--signal=KILL", unit])?;
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn systemctl(arguments: &[&str]) -> Result<Output, String> {
    Command::new("systemctl")
        .arg("--user")
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot use systemctl: {error}"))
}
