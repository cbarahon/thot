//! User-scoped engine supervision and authenticated control protocol.
//! Purpose: Carry durable engine commands between the local agent and the active run writer.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
mod agent;
mod downloads;
mod engine;
pub use agent::{
    agent_main, launch, launch_retry, paths, request, supervisor_settings, wake_agent,
};
pub use engine::engine_main;
#[cfg(test)]
pub(crate) use engine::final_state;

use crate::{
    attention::Attention,
    sandbox_repository::on_demand::{State, Status},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
};
pub type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    pub project: PathBuf,
    pub group: Option<String>,
    /// Students to run. Empty means the whole class.
    #[serde(default)]
    pub students: Vec<String>,
}

/// What the professor asked `thot run retry` to do.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryRequest {
    /// Students to complete. Empty means all.
    pub students: Vec<String>,
    /// Tests to repeat even if they have a result.
    pub tests: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Active {
    pub version: u32,
    pub run: PathBuf,
    pub project: PathBuf,
    pub run_id: String,
    pub pid: u32,
    pub start_identity: String,
    pub boot_id: String,
    pub endpoint: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Command {
    Unfinished {
        run_id: String,
        outcome: String,
        all: bool,
    },
    Evaluation {
        run_id: String,
        evaluation: crate::grading::StudentEvaluation,
    },
    Node {
        run_id: String,
        student: String,
        test: String,
        progress: crate::sandbox_repository::on_demand::NodeProgress,
    },
    Acquire {
        run_id: String,
        student: String,
        test: String,
        delivery: String,
        source: String,
        attempt: u32,
        timeout_ms: u64,
    },
    /// Stop the downloads of the run, now and later. The answer does not wait for them.
    CancelAcquire {
        run_id: String,
    },
    Release {
        run_id: String,
        student: String,
        test: String,
        delivery: String,
        attempt: u32,
        acquisition_attempt: u32,
    },
    Attempt {
        run_id: String,
        attempt: crate::sandbox_repository::on_demand::AttemptCommit,
    },

    Launch(Launch),
    /// Complete a finished run.
    LaunchRetry {
        run: PathBuf,
        retry: RetryRequest,
    },
    /// Change the run for the retry and set it running.
    ApplyRetry {
        run_id: String,
        plan: Value,
        retry: crate::retry::RetryPlan,
        approval: Option<Authorization>,
    },
    Ready {
        run_id: String,
        endpoint: String,
    },
    State {
        run_id: String,
        state: State,
        error: Option<String>,
        #[serde(default)]
        attention: Option<Attention>,
    },
    Freeze {
        run_id: String,
        plan: Value,
    },
    Resource {
        run_id: String,
        resource: thot_core::sandbox_contracts::provider::OwnedResource,
    },
    Approval {
        run_id: String,
        approval: Authorization,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Authorization {
    pub version: u32,
    pub run_id: String,
    pub digest: String,
    pub risks: Vec<String>,
    pub approve: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlStatus {
    pub version: u32,
    pub run_id: String,
    pub project: PathBuf,
    pub state: State,
    pub progress: usize,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    pub digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<Attention>,
}

impl ControlStatus {
    /// Describe a saved status to another running process.
    ///
    /// # Parameters
    /// - `status`: state read from the run.
    /// - `project`: present location of the project.
    pub fn from_status(status: Status, project: PathBuf) -> Self {
        Self {
            version: 1,
            run_id: status.run_id,
            project,
            state: status.state,
            progress: status.committed_attempts,
            warnings: vec![],
            error: status.error,
            digest: None,
            attention: status.attention,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Bootstrap {
    #[serde(default)]
    pub resume: bool,
    #[serde(default)]
    pub recovery_exhausted: bool,
    pub active: Active,
    pub group: Option<String>,
    /// Students to run. Empty means the whole class.
    #[serde(default)]
    pub students: Vec<String>,
    /// Complete the run instead of executing a new one.
    #[serde(default)]
    pub retry: Option<RetryRequest>,
    pub token: String,
    pub authorization_timeout_seconds: u64,
}

/// Send one bounded command to the run's private local-agent socket and decode its response.
///
/// # Parameters
/// - `runtime`: owning run runtime directory containing `agent.sock`.
/// - `command`: typed operation sent to the active local agent.
pub fn rpc(runtime: &Path, command: &Command) -> Result<Value> {
    let mut socket = UnixStream::connect(runtime.join("agent.sock"))
        .map_err(|error| format!("agent transport: {error}"))?;
    socket
        .set_read_timeout(Some(match command {
            Command::Acquire { timeout_ms, .. } => std::time::Duration::from_millis(*timeout_ms)
                .saturating_add(std::time::Duration::from_secs(5)),
            Command::Release { .. } => std::time::Duration::from_secs(30),
            _ => std::time::Duration::from_secs(30),
        }))
        .map_err(|error| format!("agent transport: {error}"))?;
    serde_json::to_writer(&mut socket, command)
        .map_err(|error| format!("agent transport: {error}"))?;
    socket
        .shutdown(std::net::Shutdown::Write)
        .map_err(|error| format!("agent transport: {error}"))?;
    let response: Value =
        serde_json::from_reader(socket).map_err(|error| format!("agent transport: {error}"))?;
    if let Some(error) = response.get("error").and_then(Value::as_str) {
        return Err(error.into());
    }
    Ok(response)
}

/// Engine writes have stable identities and can be replayed after a lost acknowledgment.
/// Pause dispatch while the agent reconnects rather than losing a completed observation.
pub fn durable_rpc(runtime: &Path, command: &Command) -> Result<Value> {
    loop {
        match rpc(runtime, command) {
            Err(error) if error.starts_with("agent transport:") => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

/// Ask for a delivery again after a lost connection, unless the run was cancelled meanwhile.
///
/// # Parameters
/// - `runtime`: folder that contains the socket of the local agent.
/// - `command`: acquisition command.
/// - `cancel`: cancellation signal of the run.
pub(crate) fn acquire_rpc(
    runtime: &Path,
    command: &Command,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Value> {
    loop {
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(serde_json::json!({
                "available":false,"outcome":"cancelled","reason":"the run was cancelled",
                "retryable":false
            }));
        }
        match rpc(runtime, command) {
            Err(error) if error.starts_with("agent transport:") => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

pub struct AgentOwnership {
    pub runtime: PathBuf,
    pub run_id: String,
}
impl thot_core::sandbox_contracts::provider::Ownership for AgentOwnership {
    fn commit(
        &mut self,
        resource: &thot_core::sandbox_contracts::provider::OwnedResource,
    ) -> Result<()> {
        durable_rpc(
            &self.runtime,
            &Command::Resource {
                run_id: self.run_id.clone(),
                resource: resource.clone(),
            },
        )?;
        Ok(())
    }
}

pub(crate) fn durable(path: &Path, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    let parent = path.parent().ok_or("missing parent")?;
    let temp = parent.join(format!(".partial-{}", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .map_err(|error| error.to_string())?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| error.to_string())?;
    fs::rename(&temp, path)
        .and_then(|_| File::open(parent)?.sync_all())
        .map_err(|error| error.to_string())
}
pub(crate) fn private_directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|error| error.to_string())?;
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_dir() || metadata.is_symlink() {
        return Err(format!("{}: expected a private directory", path.display()));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|error| error.to_string())
}
pub(crate) fn read<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<T> {
    serde_json::from_reader(File::open(path).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}
pub(crate) fn start_identity(pid: u32) -> Result<String> {
    let stat =
        fs::read_to_string(format!("/proc/{pid}/stat")).map_err(|error| error.to_string())?;
    stat.rsplit_once(')')
        .and_then(|(_, tail)| tail.split_whitespace().nth(19))
        .map(str::to_owned)
        .ok_or("invalid process identity".into())
}
pub(crate) fn boot_id() -> Result<String> {
    fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .map(|id| id.trim().into())
        .map_err(|error| error.to_string())
}
pub(crate) fn token() -> Result<String> {
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|error| error.to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durable_write_replays_the_same_command_after_a_lost_acknowledgment() {
        let directory = std::env::temp_dir().join(format!("thot-replay-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let listener =
            std::os::unix::net::UnixListener::bind(directory.join("agent.sock")).unwrap();
        let task = std::thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            let first_command: Value = serde_json::from_reader(&mut first).unwrap();
            drop(first);
            let (mut second, _) = listener.accept().unwrap();
            let replayed: Value = serde_json::from_reader(&mut second).unwrap();
            assert_eq!(first_command, replayed);
            serde_json::to_writer(second, &serde_json::json!({"acknowledged":true})).unwrap();
        });
        let command = Command::State {
            run_id: "run_test".into(),
            state: crate::sandbox_repository::on_demand::State::Running,
            error: None,
            attention: None,
        };
        assert_eq!(
            durable_rpc(&directory, &command).unwrap()["acknowledged"],
            true
        );
        task.join().unwrap();
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn application_startup_errors_are_distinct_from_agent_transport_failures() {
        let directory = std::env::temp_dir().join(format!("thot-control-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let command = Command::Launch(Launch {
            project: "/project".into(),
            group: None,
            students: vec![],
        });
        assert!(
            rpc(&directory, &command)
                .unwrap_err()
                .starts_with("agent transport:")
        );
        let listener =
            std::os::unix::net::UnixListener::bind(directory.join("agent.sock")).unwrap();
        let task = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let _: Command = serde_json::from_reader(&mut socket).unwrap();
            serde_json::to_writer(
                socket,
                &serde_json::json!({"error":"engine: No such file or directory"}),
            )
            .unwrap();
        });
        let error = durable_rpc(&directory, &command).unwrap_err();
        assert_eq!(error, "engine: No such file or directory");
        task.join().unwrap();
        fs::remove_dir_all(directory).unwrap();
    }
}
