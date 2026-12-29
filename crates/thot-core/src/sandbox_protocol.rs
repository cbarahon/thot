//! Purpose: Define framed host-to-guest protocol messages for authenticated Thot sessions.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.

use crate::{
    guest_folders::GuestFolders, native_test::OutputManifest, sandbox_contracts::PlatformCapability,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecutionStatus {
    Completed,
    TimedOut,
    ResourceExceeded,
    PlatformError,
    Cancelled,
    Interrupted,
    Unsupported,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AgentRequest {
    AcquireDelivery {
        task_id: String,
        delivery: String,
        source: String,
    },
    ReadCapture {
        capture_id: String,
        stderr: bool,
        offset: u64,
    },
    ReadOutput {
        output_id: String,
        path: String,
        offset: u64,
        max_bytes: u64,
    },
    Handshake(HandshakeRequest),
    PrepareExchange(ExchangeDescriptor),
    PublishInput(PublishInputDescriptor),
    DetachInputs {
        run_id: String,
        student_unit_id: String,
    },
    StageFileChunk(StageFileChunkRequest),
    ExtractDirectoryInput(ExtractDirectoryInputRequest),
    OfferModules(ModuleOffer),
    SealModules {
        plan_sha256: String,
    },
    InstallPackage(InstallPackageRequest),
    ExecuteTask(ExecuteTaskRequest),
    ExecuteTaskWithProgress(ExecuteTaskRequest),
    Sync(SyncRequest),
    Acknowledge(AcknowledgeRequest),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AgentResponse {
    AcquisitionRequested {
        task_id: String,
        run_id: String,
        student_id: String,
        delivery: String,
        source: String,
    },
    CaptureChunk {
        bytes: Vec<u8>,
        complete: bool,
    },
    OutputChunk {
        output_id: String,
        path: String,
        offset: u64,
        bytes: Vec<u8>,
        complete: bool,
    },
    Handshake(HandshakeResponse),
    ExchangeReady(ExchangeReadyResponse),
    InputMounted(InputMountedResponse),
    InputsDetached {
        run_id: String,
        student_unit_id: String,
    },
    ModuleNeed {
        plan_sha256: String,
        missing: Vec<String>,
    },
    ModulesReady {
        plan_sha256: String,
    },
    InstallPackageResult(InstallPackageResult),
    StageFileChunkResult(StageFileChunkResult),
    DirectoryInputStaged {
        path: String,
        sha256: String,
    },
    ExecuteTaskResult(ExecuteTaskResult),
    TaskProgress {
        task_id: String,
        elapsed_seconds: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    SyncResult(SyncResult),
    AcknowledgeResult(AcknowledgeResult),
    ProtocolError(ProtocolErrorResponse),
}

/// A session-scoped request to mount the two fixed virtiofs exports. It contains
/// opaque tags and guest paths only; host filesystem paths never cross VSOCK.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExchangeDescriptor {
    pub run_id: String,
    pub student_unit_id: String,
    pub input_tag: String,
    pub output_tag: String,
    pub input_mount_path: PathBuf,
    pub output_mount_path: PathBuf,
    pub input_manifest_sha256: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_projections: Vec<InputProjection>,
}

/// Authenticated request to mount and verify the fixed read-only input export.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PublishInputDescriptor {
    /// Run identity authenticated by the VSOCK handshake.
    pub run_id: String,
    /// Student unit identity authenticated by the VSOCK handshake.
    pub student_unit_id: String,
    /// Opaque virtiofs tag configured on the disposable guest.
    pub tag: String,
    /// Safe filename inside the fixed guest mount.
    pub filename: String,
    /// SHA-256 expected for the published file.
    pub sha256: String,
}

/// Guest acknowledgment after a read-only mount and content digest check.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InputMountedResponse {
    /// Run identity from the request.
    pub run_id: String,
    /// Student unit identity from the request.
    pub student_unit_id: String,
    /// Verified file digest.
    pub sha256: String,
    /// Opaque guest-local path returned to native modules.
    pub path: PathBuf,
    /// Confirms guest mount flags forbid writes.
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InputProjection {
    pub source_relative_path: PathBuf,
    pub destination: PathBuf,
    pub is_directory: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExchangeReadyResponse {
    pub run_id: String,
    pub student_unit_id: String,
    pub input_manifest_sha256: String,
    pub input_read_only: bool,
    pub output_writable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandshakeRequest {
    pub protocol_version: u32,
    pub run_id: String,
    pub student_unit_id: String,
    pub expected_peer_cid: String,
    pub nonce: String,
    pub secret: String,
    /// Whether the guest must have Internet access before it answers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait_for_network: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandshakeResponse {
    pub protocol_version: u32,
    pub supported_versions: Vec<u32>,
    pub nonce: String,
    pub secret: String,
    /// Versioned operations/runtime features implemented by this guest agent.
    #[serde(default)]
    pub capabilities: Vec<PlatformCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_target: Option<String>,
    /// Result of `wait_for_network`, absent when the host did not ask for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest_network_ready: Option<bool>,
}

pub const ALPINE_NATIVE_TARGET: &str = "x86_64-unknown-linux-musl";
pub const MAX_NATIVE_MODULE_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_NATIVE_PLAN_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleOffer {
    pub run_id: String,
    pub unit_id: String,
    pub target: String,
    pub process_abi: u32,
    pub operations: Vec<OfferedOperation>,
}

impl ModuleOffer {
    pub fn digest(&self) -> Result<String, serde_json::Error> {
        use sha2::{Digest, Sha256};
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferedOperation {
    pub test_id: String,
    pub operation: String,
    pub module_id: String,
    pub version: String,
    pub manifest_sha256: String,
    pub executable_sha256: String,
    pub length: u64,
    pub capabilities: Vec<PlatformCapability>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_specs: Vec<crate::native_test::OutputSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<crate::on_demand::standalone::Interface>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub standalone_outputs:
        std::collections::BTreeMap<String, crate::native_test::StandaloneOutput>,
}

impl OfferedOperation {
    /// Location of the program in a guest with these folders.
    pub fn guest_path(&self, folders: &GuestFolders) -> PathBuf {
        folders
            .modules()
            .join(&self.executable_sha256)
            .join("module")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageFileChunkRequest {
    pub task_id: String,
    pub file_path: String,
    pub total_size: u64,
    pub expected_sha256: String,
    pub chunk_index: u64,
    pub final_chunk: bool,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractDirectoryInputRequest {
    pub archive_path: String,
    pub target_path: String,
    pub expected_sha256: String,
    pub max_bytes: u64,
    pub max_files: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageFileChunkResult {
    pub task_id: String,
    pub complete: bool,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallPackageRequest {
    pub task_id: String,
    pub package_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandaloneLaunch {
    pub timeout_ms: u64,
    pub interface: crate::on_demand::standalone::Interface,
    pub operation: String,
    pub attempt: u32,
}

pub fn output_attempt_id(run_id: &str, unit_id: &str, test_id: &str, attempt: u32) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "{:x}",
        Sha256::digest(format!("{run_id}\0{unit_id}\0{test_id}\0{attempt}"))
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecuteTaskRequest {
    pub task_id: String,
    pub run_id: String,
    pub student_unit_id: String,
    pub working_dir: PathBuf,
    pub argv: Vec<String>,
    pub limits: ExecutionLimits,
    pub timeout: u32,
    pub stdout_limit: usize,
    pub stderr_limit: usize,
    pub is_preparation: bool,
    #[serde(default)]
    pub module: Option<ModuleLaunch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standalone: Option<StandaloneLaunch>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleLaunch {
    pub module_id: String,
    pub version: String,
    pub package_sha256: String,
    /// Location of the program in the guest. See [`OfferedOperation::guest_path`].
    pub package_path: PathBuf,
    pub capabilities: Vec<PlatformCapability>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionLimits {
    pub cpu_time_limit: u64,
    pub memory_limit: u64,
    pub output_limits: StreamOutputLimits,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamOutputLimits {
    pub stdout: usize,
    pub stderr: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallPackageResult {
    pub task_id: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub diagnostics: String,
    pub elapsed_ms: u128,
    pub timed_out: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureReference {
    pub id: String,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    pub stdout_sha256: String,
    pub stderr_sha256: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecuteTaskResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<CaptureReference>,
    pub task_id: String,
    pub run_id: String,
    pub student_unit_id: String,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub diagnostics: String,
    pub elapsed_ms: u128,
    pub status: ExecutionStatus,
    pub timed_out: bool,
    pub resource_exceeded: bool,
    pub platform_error: bool,
    pub cancelled: bool,
    pub interrupted: bool,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_manifest: Option<OutputManifest>,
    /// What went wrong when the test has no result. The text is only for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<FailureKind>,
}

/// Cause of a step that has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// The connection with the VM was lost or never started.
    Transport,
    /// A time limit was reached.
    Timeout,
    /// The VM had no memory, processes or space left.
    Resource,
    /// A request or an answer was not valid.
    Contract,
    /// Any other failure.
    Internal,
}

/// Failure of a step, with its cause apart from the text that explains it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepError {
    pub kind: FailureKind,
    pub message: String,
}

impl StepError {
    pub fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// Tell whether doing the step again in a new VM can help.
    pub fn retryable(&self) -> bool {
        self.kind == FailureKind::Transport
    }
}

impl std::fmt::Display for StepError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl From<String> for StepError {
    fn from(message: String) -> Self {
        Self::new(FailureKind::Internal, message)
    }
}

impl From<&str> for StepError {
    fn from(message: &str) -> Self {
        Self::new(FailureKind::Internal, message)
    }
}

impl From<StepError> for String {
    fn from(error: StepError) -> Self {
        error.message
    }
}

/// Every failure to read or write a frame loses the connection. A frame that arrives
/// complete but cannot be understood is a defect, and sending it again would not help.
impl From<ProtocolError> for StepError {
    fn from(error: ProtocolError) -> Self {
        let kind = match &error {
            ProtocolError::Io(_) => FailureKind::Transport,
            _ => FailureKind::Contract,
        };
        Self::new(kind, error.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncRequest {
    pub task_id: String,
    pub files: Vec<(PathBuf, u64, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncResult {
    pub task_id: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub diagnostics: String,
    pub elapsed_ms: u128,
    pub timed_out: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcknowledgeRequest {
    pub task_id: String,
    pub run_id: String,
    pub student_unit_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_manifest_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcknowledgeResult {
    pub task_id: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub diagnostics: String,
    pub elapsed_ms: u128,
    pub timed_out: bool,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_manifest_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtocolErrorResponse {
    pub error_message: String,
}

pub const ALPINE_LEGACY_PROTOCOL_VERSION: u32 = 2;
pub const ALPINE_PROTOCOL_VERSION: u32 = 4;
pub const ALPINE_VIRTIOFS_PROTOCOL_VERSION: u32 = 4;
pub const ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION: u32 = 6;
pub const MAX_FRAME_BYTES: usize = 1_048_576;

pub fn write_frame<W: Write + ?Sized, T: Serialize>(
    writer: &mut W,
    data: &T,
) -> Result<(), ProtocolError> {
    let frame = serde_json::to_vec(data).map_err(ProtocolError::InvalidJson)?;
    if frame.is_empty() || frame.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::OversizedFrame);
    }
    let frame_size = frame.len() as u32;
    writer.write_all(&frame_size.to_be_bytes())?;
    writer.write_all(&frame)?;
    Ok(())
}

pub fn read_frame<R: Read + ?Sized, T: DeserializeOwned>(
    reader: &mut R,
) -> Result<T, ProtocolError> {
    let mut buffer = [0; 4];
    reader.read_exact(&mut buffer)?;
    let frame_size = u32::from_be_bytes(buffer);
    if frame_size == 0 || frame_size as usize > MAX_FRAME_BYTES {
        return Err(ProtocolError::OversizedFrame);
    }
    let mut frame = vec![0; frame_size as usize];
    reader.read_exact(&mut frame)?;
    let data: T = serde_json::from_slice(&frame)?;
    Ok(data)
}

#[derive(Debug)]
pub enum ProtocolError {
    InvalidFrameSize,
    InvalidJson(serde_json::Error),
    OversizedFrame,
    UnsupportedVersion(u32),
    MismatchedIdentity,
    ReplayedSession,
    Io(std::io::Error),
}

impl From<std::io::Error> for ProtocolError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for ProtocolError {
    fn from(error: serde_json::Error) -> Self {
        Self::InvalidJson(error)
    }
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidFrameSize => formatter.write_str("invalid frame size"),
            Self::InvalidJson(error) => write!(formatter, "invalid JSON: {error}"),
            Self::OversizedFrame => formatter.write_str("frame exceeds maximum size"),
            Self::UnsupportedVersion(version) => write!(formatter, "unsupported version {version}"),
            Self::MismatchedIdentity => formatter.write_str("message identity mismatch"),
            Self::ReplayedSession => formatter.write_str("replayed session"),
            Self::Io(error) => write!(formatter, "frame I/O error: {error}"),
        }
    }
}

impl std::error::Error for ProtocolError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encode_decode() {
        let request = AgentRequest::Handshake(HandshakeRequest {
            protocol_version: ALPINE_PROTOCOL_VERSION,
            run_id: "run123".to_string(),
            student_unit_id: "unit456".to_string(),
            expected_peer_cid: "peer789".to_string(),
            nonce: "nonce000".to_string(),
            secret: "secret111".to_string(),
            wait_for_network: false,
        });
        let mut encoded = Vec::new();
        write_frame(&mut encoded, &request).unwrap();
        let decoded: AgentRequest = read_frame(&mut std::io::Cursor::new(&encoded)).unwrap();
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            serde_json::to_value(decoded).unwrap()
        );
    }

    #[test]
    fn protocol_v2_v3_and_v4_handshake_fixtures_round_trip() {
        for protocol_version in [
            ALPINE_LEGACY_PROTOCOL_VERSION,
            ALPINE_PROTOCOL_VERSION,
            ALPINE_VIRTIOFS_PROTOCOL_VERSION,
        ] {
            let request = AgentRequest::Handshake(HandshakeRequest {
                protocol_version,
                run_id: "run-fixture".into(),
                student_unit_id: "unit-fixture".into(),
                expected_peer_cid: "peer-fixture".into(),
                nonce: "nonce-fixture".into(),
                secret: "secret-fixture".into(),
                wait_for_network: false,
            });
            let mut frame = Vec::new();
            write_frame(&mut frame, &request).unwrap();
            let decoded: AgentRequest = read_frame(&mut std::io::Cursor::new(frame)).unwrap();
            let AgentRequest::Handshake(decoded) = decoded else {
                panic!("expected a handshake frame");
            };
            assert_eq!(decoded.protocol_version, protocol_version);
            assert_eq!(decoded.run_id, "run-fixture");
            assert_eq!(decoded.student_unit_id, "unit-fixture");
        }
    }

    #[test]
    fn handshake_waits_for_the_network_only_when_asked() {
        let mut handshake = serde_json::json!({
            "protocol_version": ALPINE_PROTOCOL_VERSION, "run_id": "run", "student_unit_id": "unit",
            "expected_peer_cid": "2", "nonce": "nonce", "secret": "secret",
        });
        let request: HandshakeRequest = serde_json::from_value(handshake.clone()).unwrap();
        assert!(!request.wait_for_network);
        assert_eq!(serde_json::to_value(request).unwrap(), handshake);
        handshake["wait_for_network"] = true.into();
        let request: HandshakeRequest = serde_json::from_value(handshake).unwrap();
        assert!(request.wait_for_network);
    }

    #[test]
    fn test_frame_boundary() {
        let request = AgentRequest::Handshake(HandshakeRequest {
            protocol_version: ALPINE_PROTOCOL_VERSION,
            run_id: "run123".to_string(),
            student_unit_id: "unit456".to_string(),
            expected_peer_cid: "peer789".to_string(),
            nonce: "nonce000".to_string(),
            secret: "secret111".to_string(),
            wait_for_network: false,
        });
        let mut encoded = Vec::new();
        write_frame(&mut encoded, &request).unwrap();
        let decoded: Result<AgentRequest, ProtocolError> =
            read_frame(&mut std::io::Cursor::new(&encoded[..encoded.len() - 1]));
        assert!(matches!(decoded, Err(ProtocolError::Io(_))));
    }

    #[test]
    fn test_invalid_json() {
        let encoded = vec![0, 0, 0, 5, 0x68, 0x65, 0x6c, 0x6c, 0x6f];
        let decoded: Result<AgentRequest, ProtocolError> =
            read_frame(&mut std::io::Cursor::new(&encoded));
        assert!(matches!(decoded, Err(ProtocolError::InvalidJson(_))));
    }

    #[test]
    fn test_oversized_frame() {
        let request = "x".repeat(MAX_FRAME_BYTES + 1);
        let encoded = write_frame(&mut std::io::Cursor::new(vec![]), &request).unwrap_err();
        assert!(matches!(encoded, ProtocolError::OversizedFrame));
    }
}
