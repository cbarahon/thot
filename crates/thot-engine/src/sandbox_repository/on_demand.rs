//! Durable run storage and ordered student-facing expedient summaries for on-demand runs.
//! Acknowledgments are returned only after evidence, references and status are synced.
//! Author: Carlos; created 2026-12-12; last edited by Codex on 2026-12-15.
use crate::{attention::Attention, planning::CompiledPlan, retry::RetryRecord};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};
type Result<T> = std::result::Result<T, String>;

fn io<T>(result: std::io::Result<T>) -> Result<T> {
    result.map_err(|error| error.to_string())
}

/// Normalize a frozen source kind to the acquisition dispatch names.
///
/// Planner snapshots serialize the Drive source variant as `drive`, while
/// acquisition dispatch uses the historical `gdrive` label internally.
///
/// # Parameters
/// - `source_config`: frozen source record containing its canonical `kind`.
fn acquisition_source_kind(source_config: &serde_json::Value) -> Result<&'static str> {
    let kind = source_config["kind"].as_str();
    match kind {
        Some("local") => Ok("local"),
        Some("drive" | "gdrive") => Ok("gdrive"),
        _ => Err(format!("unsupported frozen source kind: {kind:?}")),
    }
}

use thot_core::run_files::{
    RUN_PLAN_SCHEMA, ReasonCode, STATUS_SCHEMA, require_supported_schema,
    student_expedient_filename, valid_run_id,
};
pub use thot_core::run_files::{decode_id, encode_id};
use thot_core::sandbox_protocol::MAX_NATIVE_MODULE_BYTES;

/// Folder, below the run, where the engine leaves the files of a plan until it is saved.
pub const STAGED_PLAN: &str = "runtime/staging/plan";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Starting,
    Validating,
    AwaitingAuthorization,
    Running,
    Completed,
    Failed,
    Cancelled,
}
impl State {
    pub fn terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub schema_version: String,
    pub run_id: String,
    pub group: Option<String>,
    pub state: State,
    pub updated_at: DateTime<Utc>,
    pub committed_attempts: usize,
    pub error: Option<String>,
    /// Students whose results are incomplete. Set only when the run is completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<Attention>,
    /// How the run had ended, while a retry has not changed it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_retry: Option<Ended>,
    /// Why the last retry stopped before it changed the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_error: Option<String>,
}

/// End of a run, kept while a retry is being prepared.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ended {
    pub state: State,
    pub updated_at: DateTime<Utc>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<Attention>,
}

/// Retries of a run, in `retries.yaml`.
#[derive(Debug, Serialize, Deserialize)]
struct Retries {
    schema_version: String,
    retries: Vec<RetryRecord>,
}

const RETRIES_SCHEMA: &str = "thot.retries/v1";
const RETRIES: &str = "retries.yaml";

/// Read the retries of a run, the oldest first.
pub fn retries(run: &Path) -> Result<Vec<RetryRecord>> {
    let path = run.join(RETRIES);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let saved: Retries = read_yaml(&path)?;
    if saved.schema_version != RETRIES_SCHEMA {
        return Err(format!("{}: unsupported format", path.display()));
    }
    Ok(saved.retries)
}

/// Refuse a run that left a virtual machine behind.
///
/// # Parameters
/// - `run`: folder of a finished run.
pub(crate) fn require_no_resources(run: &Path) -> Result<()> {
    let manifest: serde_json::Value = read_yaml(&run.join("runtime/ownership.yaml"))?;
    if manifest["resources"]
        .as_array()
        .is_some_and(|resources| resources.iter().any(|item| item["state"] != "removed"))
    {
        let id = read_status(run)?.run_id;
        return Err(format!(
            "a virtual machine of run {id} was not removed; use thot cleanup {id} first"
        ));
    }
    Ok(())
}

/// Everything needed to change a run for a retry. It is saved before the first change, so that
/// an interrupted change can be finished when the run is opened again.
#[derive(Serialize, Deserialize)]
struct PendingRetry {
    plan: serde_yaml::Value,
    record: RetryRecord,
    approval: serde_yaml::Value,
}

/// Message of a retry that the professor stopped before it began to execute tests.
const RETRY_CANCELLED: &str = "the retry was cancelled before it changed the run";

const PENDING_RETRY: &str = "snapshots/pending-retry.yaml";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Stream {
    pub path: String,
    pub bytes: u64,
    pub truncated: bool,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Attempt {
    pub number: u32,
    pub prerequisites: Vec<serde_yaml::Value>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<thot_core::run_files::ReasonCode>,
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_diagnostic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_result: Option<thot_core::native_test::ChildResult>,
    pub stdout: Stream,
    pub stderr: Stream,
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
    pub evaluation: serde_yaml::Value,
}

/// Durable metadata for one file produced by a native operation attempt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Artifact {
    pub role: String,
    pub source_path: String,
    pub stream: Stream,
}

/// Verified artifact bytes received from the authenticated guest agent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactCommit {
    pub role: String,
    pub source_path: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Availability {
    pub group: String,
    pub source: String,
    pub locator: String,
    pub attempt: u32,
    pub available: bool,
    pub sha256: Option<String>,
    /// Assigned provider ID and immutable provider metadata, when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// Provider creation timestamp, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// Provider modification timestamp, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<String>,
    /// Provider MIME type, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Provider-side checksum and algorithm, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_checksum: Option<String>,
    /// Whether the verified run-local staging copy was removed successfully.
    #[serde(default)]
    pub released: bool,
    /// Cleanup diagnostic retained with provenance when release fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_error: Option<String>,
    pub reason: Option<String>,
    /// Whether trying again could help when the delivery is not available.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retryable: bool,
}

/// One delivery that the engine asks for during its acquisition test.
#[derive(Debug, Clone)]
pub struct AcquireRequest<'a> {
    /// Student of the frozen roster.
    pub student: &'a str,
    /// Active `delivery/acquire` test.
    pub test: &'a str,
    /// Logical delivery named by that test.
    pub delivery: &'a str,
    /// Source named by the student's frozen assignment.
    pub source: &'a str,
    pub attempt: u32,
    /// Time that remains for the test.
    pub timeout_ms: u64,
    /// Signal that stops the download.
    pub cancel: Arc<AtomicBool>,
}

/// Next step for a request that agrees with the frozen plan.
pub(crate) enum Acquisition {
    /// The answer was already saved.
    Known(serde_json::Value),
    Download(Box<Download>),
}

/// Place that contains an assigned delivery.
enum Origin {
    Local {
        project: PathBuf,
        source_directory: String,
        directory: bool,
    },
    Drive {
        folder_url: String,
        file_id: String,
    },
}

/// Complete description of a download. It runs without access to the run's records.
pub(crate) struct Download {
    student: String,
    delivery: String,
    origin: Origin,
    path: PathBuf,
    limits: thot_core::DeliveryLimits,
    stop: thot_delivery::Stop,
    record: Availability,
}

/// Result of a download, ready to be saved.
pub(crate) struct Downloaded {
    student: String,
    delivery: String,
    record: Option<Availability>,
    answer: serde_json::Value,
}

/// Answer for the engine when a delivery could not be obtained.
fn unavailable(outcome: &str, reason: &str, retryable: bool) -> serde_json::Value {
    serde_json::json!({
        "available":false,"outcome":outcome,"reason":reason,"retryable":retryable
    })
}

impl Download {
    /// Copy the delivery into the run. Nothing else in the run changes.
    pub(crate) fn run(self) -> Result<Downloaded> {
        use thot_delivery::{confined::Outcome, drive};
        let mut record = self.record;
        let failure = match self.origin {
            Origin::Local {
                project,
                source_directory,
                directory,
            } => {
                let local =
                    thot_delivery::LocalFilesystemAgent::with_limits(&project, ".", &self.limits)
                        .map_err(|error| error.to_string())?;
                // Read before the copy: a change during the copy is then noticed by a retry.
                let place = thot_delivery::Submission {
                    source: &record.source,
                    source_directory: Some(&source_directory),
                    locator: &record.locator,
                    directory,
                };
                record.modified_at = local
                    .state(&record.group, &place, &self.stop)
                    .ok()
                    .flatten()
                    .and_then(|state| state.modified_at);
                let result = if directory {
                    local.acquire_directory_assignment(
                        &record.group,
                        &source_directory,
                        &record.locator,
                        &self.path,
                        &self.stop,
                    )
                } else {
                    local.acquire_assignment(
                        &record.group,
                        &source_directory,
                        &record.locator,
                        &self.path,
                        &self.stop,
                    )
                };
                match result {
                    Ok((bytes, digest)) => {
                        record.bytes = Some(bytes);
                        record.sha256 = Some(digest);
                        None
                    }
                    Err(error) => {
                        record.name = None;
                        let outcome = match error.outcome {
                            Outcome::Missing => "missing",
                            Outcome::InvalidInput => "invalid_input",
                            Outcome::Inaccessible => "inaccessible",
                            Outcome::PlatformError => "platform_error",
                            Outcome::TimedOut => "timed_out",
                            Outcome::Cancelled => "cancelled",
                        };
                        let retryable = error.retryable();
                        Some((outcome, error.reason, retryable))
                    }
                }
            }
            Origin::Drive {
                folder_url,
                file_id,
            } => {
                let folder = drive::parse_folder_url(&folder_url).map_err(|error| error.reason)?;
                let assigned = drive::AssignedDriveFile {
                    id: file_id.clone(),
                    name: record.name.clone(),
                };
                let mut auth = drive::HostAuth::load(false).map_err(|error| error.reason)?;
                record.provider_id = Some(file_id);
                match drive::download(
                    &folder,
                    &assigned,
                    &self.path,
                    &self.limits,
                    &self.stop,
                    &mut auth,
                ) {
                    Ok(receipt) => {
                        record.bytes = Some(receipt.bytes);
                        record.sha256 = Some(receipt.sha256);
                        record.provider_id = Some(receipt.info.provider_id);
                        record.name = Some(receipt.info.name);
                        record.revision = receipt.info.revision;
                        record.created_at = receipt.info.created_at;
                        record.modified_at = receipt.info.modified_at;
                        record.mime_type = Some(receipt.info.mime_type);
                        record.source_checksum = receipt.info.source_checksum;
                        None
                    }
                    Err(error) => {
                        let outcome = match error.kind {
                            drive::FailureKind::Missing => "missing",
                            drive::FailureKind::InvalidInput => "invalid_input",
                            drive::FailureKind::Authorization => "authorization",
                            drive::FailureKind::Operational | drive::FailureKind::Staging => {
                                "platform_error"
                            }
                            drive::FailureKind::TimedOut => "timed_out",
                            drive::FailureKind::Cancelled => "cancelled",
                        };
                        let retryable = error.retryable();
                        Some((outcome, error.reason, retryable))
                    }
                }
            }
        };
        let answer = match &failure {
            None => {
                record.available = true;
                serde_json::json!({
                    "available":true,"attempt":record.attempt,"bytes":record.bytes,
                    "sha256":record.sha256,"path":self.path
                })
            }
            Some((outcome, reason, retryable)) => {
                record.reason = Some(format!("{outcome}: {reason}"));
                record.retryable = *retryable;
                unavailable(outcome, reason, *retryable)
            }
        };
        let cancelled = failure.is_some_and(|(outcome, ..)| outcome == "cancelled");
        Ok(Downloaded {
            student: self.student,
            delivery: self.delivery,
            record: (!cancelled).then_some(record),
            answer,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeProgress {
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    pub attempt: u32,
    pub eligible: bool,
    pub reason: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Expedient {
    #[serde(default)]
    pub nodes: BTreeMap<String, NodeProgress>,
    pub schema_version: String,
    pub student_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: Option<String>,
    pub assignment: serde_yaml::Value,
    pub availability: BTreeMap<String, Availability>,
    pub tests: BTreeMap<String, Vec<Attempt>>,
    pub evaluation: serde_yaml::Value,
}

impl Expedient {
    /// Describe a student who was not in the run.
    pub(crate) fn without_results(student_id: &str) -> Self {
        Self {
            nodes: BTreeMap::new(),
            schema_version: "thot.expedient/v2".into(),
            student_id: student_id.into(),
            name: String::new(),
            email: None,
            assignment: serde_yaml::Value::Null,
            availability: BTreeMap::new(),
            tests: BTreeMap::new(),
            evaluation: serde_yaml::Value::Null,
        }
    }
}

/// Find the project that contains a run, wherever the project is now.
///
/// # Parameters
/// - `run`: run folder, always `<project>/runs/<run ID>`.
pub fn project_of(run: &Path) -> Result<PathBuf> {
    let run = run
        .canonicalize()
        .map_err(|error| format!("{}: {error}", run.display()))?;
    run.parent()
        .filter(|runs| runs.file_name().is_some_and(|name| name == "runs"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            format!(
                "{}: a run must be inside the runs folder of its project",
                run.display()
            )
        })
}

/// Student data used by one regrading, as it was in the roster at that time.
#[derive(Debug, Serialize, Deserialize)]
struct Roster {
    schema_version: String,
    students: Vec<serde_json::Value>,
}

/// Read the students used by the active grading.
///
/// # Parameters
/// - `run`: run folder.
/// - `active`: active regrading, or none for the grading made when the run finished.
///
/// # Returns
/// The saved students, or none when the run was never graded again.
pub(crate) fn revision_roster(
    run: &Path,
    active: Option<&ActiveEvaluationRevision>,
) -> Result<Option<Vec<serde_json::Value>>> {
    let Some(active) = active else {
        return Ok(None);
    };
    let path = run
        .join("evaluation-revisions")
        .join(&active.revision_id)
        .join("roster.yaml");
    let roster: Roster = read_yaml(&path)?;
    if roster.schema_version != ROSTER_SCHEMA {
        return Err(format!("{}: unsupported format", path.display()));
    }
    Ok(Some(roster.students))
}

const ROSTER_SCHEMA: &str = "thot.evaluation-roster/v1";
const CHANGES_SCHEMA: &str = "thot.evaluation-changes/v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ActiveEvaluationRevision {
    pub(crate) schema_version: String,
    pub(crate) revision_id: String,
    pub(crate) evaluation_plan_digest: String,
}

pub(crate) fn active_evaluation_revision(run: &Path) -> Result<Option<ActiveEvaluationRevision>> {
    let path = run.join("snapshots/evaluation-revision.yaml");
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err("active evaluation revision is not a regular file".into())
        }
        Ok(_) => {
            let revision: ActiveEvaluationRevision = read_yaml(&path)?;
            if revision.schema_version != "thot.evaluation-revision/v1"
                || revision.revision_id.is_empty()
                || !revision
                    .revision_id
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
                || revision.evaluation_plan_digest.len() != 64
            {
                return Err("active evaluation revision identity is invalid".into());
            }
            Ok(Some(revision))
        }
    }
}

fn evaluation_revision_student_path(run: &Path, revision: &str, student_id: &str) -> PathBuf {
    run.join("evaluation-revisions")
        .join(revision)
        .join("students")
        .join(format!("{}.yaml", encode_id(student_id)))
}

pub(crate) fn evaluation_revision_plan(run: &Path, revision: &str) -> Result<serde_yaml::Value> {
    read_yaml(&evaluation_revision_plan_path(run, revision))
}

fn evaluation_revision_plan_path(run: &Path, revision: &str) -> PathBuf {
    run.join("evaluation-revisions")
        .join(revision)
        .join("evaluation-plan.yaml")
}

/// Resolve the engine-owned sidecar for one student's runtime-only assessment state.
///
/// # Parameters
/// - `run`: durable assessment run directory.
/// - `encoded_id`: filesystem-safe student ID used for this run's student directory.
fn runtime_student_path(run: &Path, encoded_id: &str) -> PathBuf {
    run.join(encoded_id).join("runtime.yaml")
}

/// Enforce the persisted OS-style exit-code rule for an attempt summary.
///
/// # Parameters
/// - `outcome`: execution outcome recorded by the agent or engine.
/// - `exit_code`: captured child-process status, if a process ran and reported one.
fn reported_exit_code(outcome: &str, exit_code: Option<i32>) -> Option<i32> {
    exit_code.or(match outcome {
        "platform_error" | "infrastructure_error" => None,
        "cancelled" => Some(130),
        "interrupted" => Some(143),
        "timed_out" => Some(124),
        "completed" => Some(0),
        _ => Some(1),
    })
}

/// Load a student's private runtime state with the active evaluation.
///
/// # Parameters
/// - `run`: durable assessment run directory.
/// - `encoded_id`: filesystem-safe student ID used by the public expedient filename.
fn read_expedient(run: &Path, encoded_id: &str) -> Result<Expedient> {
    let active = active_evaluation_revision(run)?;
    read_expedient_revision(run, encoded_id, active.as_ref())
}

fn read_expedient_revision(
    run: &Path,
    encoded_id: &str,
    active: Option<&ActiveEvaluationRevision>,
) -> Result<Expedient> {
    let summary = run.join(format!("{encoded_id}.yaml"));
    let student_id = read_yaml::<serde_yaml::Value>(&summary)
        .ok()
        .and_then(|value| value["student"]["student_id"].as_str().map(str::to_owned))
        .or_else(|| decode_id(encoded_id).ok());
    let runtime = student_id
        .as_deref()
        .map(|id| runtime_student_path(run, &encode_id(id)))
        .unwrap_or_else(|| runtime_student_path(run, encoded_id));
    let mut student: Expedient = if runtime.is_file() {
        read_yaml(&runtime).map_err(|error| format!("{}: {error}", runtime.display()))
    } else {
        read_yaml(&summary).map_err(|error| format!("{}: {error}", summary.display()))
    }?;
    if let Some(active) = active {
        let evaluation_path =
            evaluation_revision_student_path(run, &active.revision_id, &student.student_id);
        if evaluation_path.is_file() {
            student.evaluation = read_yaml(&evaluation_path)
                .map_err(|error| format!("{}: {error}", evaluation_path.display()))?;
        } else if revision_roster(run, Some(active))?.is_some_and(|roster| {
            roster
                .iter()
                .any(|row| row["student_id"] == student.student_id)
        }) {
            return Err(format!(
                "active evaluation revision is missing {}",
                student.student_id
            ));
        }
        // A student who left the roster keeps the last grading made before that.
    }
    Ok(student)
}

/// Name the output streams that were longer than their limit.
fn output_cut(attempt: &Attempt) -> Vec<&'static str> {
    [("stdout", &attempt.stdout), ("stderr", &attempt.stderr)]
        .into_iter()
        .filter(|(_, stream)| stream.truncated)
        .map(|(name, _)| name)
        .collect()
}

/// Tell whether the saved error output is an explanation written by Thot, not by a test.
fn explained_by_thot(attempt: &Attempt) -> bool {
    attempt.outcome != "completed" && attempt.reason_code != Some(ReasonCode::TestTimeout)
}

/// Return the first line of a text, shortened if it is very long.
fn first_line(text: &str) -> String {
    const LIMIT: usize = 300;
    let line = text.trim().lines().next().unwrap_or_default().trim_end();
    let mut short: String = line.chars().take(LIMIT).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    short
}

/// Explain in one line why a test has an unusual result, if it has.
///
/// What the test wrote is not repeated here: the student file refers to it.
///
/// # Parameters
/// - `attempt`: last attempt of the test.
/// - `explanation`: error output written by Thot when it could not run the test.
fn diagnosis(attempt: &Attempt, explanation: &str) -> Option<String> {
    let mut parts = [("stdout", &attempt.stdout), ("stderr", &attempt.stderr)]
        .into_iter()
        .filter(|(_, stream)| stream.truncated)
        .map(|(name, stream)| format!("{name} was cut at {} bytes", stream.bytes))
        .collect::<Vec<_>>();
    if let Some(diagnostic) = &attempt.process_diagnostic {
        parts.push(first_line(diagnostic));
    } else if attempt.outcome != "completed" || attempt.exit_code.is_some_and(|code| code != 0) {
        let detail = first_line(explanation);
        parts.push(if !detail.is_empty() {
            detail
        } else if let Some(code) = attempt
            .exit_code
            .filter(|code| *code != 0 && attempt.outcome != "timed_out")
        {
            format!("test exited with code {code}")
        } else {
            match attempt.outcome.as_str() {
                "blocked" => "a required test did not pass".to_owned(),
                "platform_error" | "infrastructure_error" => {
                    "infrastructure prevented execution".to_owned()
                }
                "timed_out" => "test timed out".to_owned(),
                "cancelled" => "test was cancelled".to_owned(),
                "interrupted" => "test was interrupted".to_owned(),
                "missing" => "required submission is missing".to_owned(),
                outcome => format!("test outcome: {outcome}"),
            }
        });
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// Produce the ordered instructor-facing expedient value from a complete engine state.
///
/// Test output is not copied: the summary names its files, relative to the run folder.
///
/// # Parameters
/// - `run`: run root containing raw evidence.
/// - `cache`: plans and roster of the run.
/// - `student`: runtime state for the student.
fn expedient_summary(
    run: &Path,
    cache: &RunCache,
    student: &Expedient,
) -> Result<serde_yaml::Value> {
    use serde_yaml::{Mapping, Value};
    let evaluation_plan = &cache.evaluation_plan;
    let mut definition =
        serde_yaml::to_value(&evaluation_plan["definition"]).map_err(|error| error.to_string())?;
    let mut root = Mapping::new();
    let mut identity = Mapping::new();
    // Names and emails corrected before the last regrading replace those of the run.
    let corrected = cache
        .roster
        .iter()
        .find(|row| row["student_id"] == student.student_id);
    let (name, email) = match corrected {
        Some(row) => (
            row["name"].as_str().unwrap_or(&student.student_id),
            row["email"].as_str(),
        ),
        None => (student.name.as_str(), student.email.as_deref()),
    };
    identity.insert(
        Value::from("student_id"),
        Value::from(student.student_id.as_str()),
    );
    identity.insert(Value::from("name"), Value::from(name));
    if let Some(email) = email {
        identity.insert(Value::from("email"), Value::from(email));
    }
    root.insert(Value::from("student"), Value::Mapping(identity));
    root.insert(Value::from("deliveries"), student.assignment.clone());

    let mut tests = Vec::new();
    for node in cache.plan["plan"]["nodes"].as_array().into_iter().flatten() {
        let Some(id) = node["id"].as_str() else {
            continue;
        };
        let Some(attempt) = student
            .tests
            .get(id)
            .and_then(|items| crate::recovery::result_of(items))
        else {
            continue;
        };
        let explanation = if explained_by_thot(attempt) {
            String::from_utf8_lossy(&read_stream(run, &attempt.stderr)?).into_owned()
        } else {
            String::new()
        };
        let files = format!("{}/{}", encode_id(&student.student_id), encode_id(id));
        let mut record = Mapping::new();
        record.insert(Value::from("id"), Value::from(id));
        if let Some(name) = node["name"].as_str() {
            record.insert(Value::from("name"), Value::from(name));
        }
        if let Some(description) = node["description"].as_str() {
            record.insert(Value::from("description"), Value::from(description));
        }
        record.insert(
            Value::from("outcome"),
            Value::from(attempt.outcome.as_str()),
        );
        record.insert(
            Value::from("diagnosis"),
            diagnosis(attempt, &explanation).map_or(Value::Null, Value::from),
        );
        let cut = output_cut(attempt);
        if !cut.is_empty() {
            record.insert(
                Value::from("output_cut"),
                Value::Sequence(cut.into_iter().map(Value::from).collect()),
            );
        }
        record.insert(
            Value::from("exit_code"),
            serde_yaml::to_value(attempt.exit_code).map_err(|error| error.to_string())?,
        );
        if let Some(signal) = attempt.signal {
            record.insert(Value::from("signal"), Value::from(i64::from(signal)));
        }
        if attempt.runner_exit_code.is_some()
            || attempt.runner_signal.is_some()
            || attempt.process_diagnostic.is_some()
        {
            record.insert(
                Value::from("attempt"),
                Value::from(u64::from(attempt.number)),
            );
        }
        if let Some(code) = attempt.runner_exit_code {
            record.insert(
                Value::from("runner_exit_code"),
                Value::from(i64::from(code)),
            );
        }
        if let Some(signal) = attempt.runner_signal {
            record.insert(Value::from("runner_signal"), Value::from(i64::from(signal)));
        }
        record.insert(
            Value::from("stdout"),
            Value::from(format!("{files}/stdout")),
        );
        if has_filter(node) {
            record.insert(
                Value::from("stdout_filtered"),
                Value::from(format!("{files}/{FILTERED_STDOUT}")),
            );
        }
        record.insert(
            Value::from("stderr"),
            Value::from(format!("{files}/stderr")),
        );
        let artifacts = attempt
            .artifacts
            .iter()
            .map(|artifact| Value::from(artifact.stream.path.as_str()))
            .collect();
        record.insert(Value::from("artifacts"), Value::Sequence(artifacts));
        tests.push(Value::Mapping(record));
    }
    root.insert(Value::from("tests"), Value::Sequence(tests));
    let mut evaluation = Mapping::new();
    for (section, operation) in [
        ("checks", "exit_code"),
        ("marks", ""),
        ("rubrics", "weighted_sum"),
        ("grades", "weighted_avg"),
    ] {
        if let Some(order) = evaluation_plan["rules"]["display_order"][section].as_array()
            && let Some(rules) = definition[section].as_mapping_mut()
        {
            let mut ordered = Mapping::new();
            for id in order.iter().filter_map(serde_json::Value::as_str) {
                if let Some(rule) = rules.shift_remove(id) {
                    ordered.insert(Value::from(id), rule);
                }
            }
            ordered.extend(std::mem::take(rules));
            *rules = ordered;
        }
        let value =
            evaluation_section_summary(section, operation, &definition, &student.evaluation);
        evaluation.insert(Value::from(section), value);
    }
    root.insert(Value::from("evaluation"), Value::Mapping(evaluation));
    Ok(Value::Mapping(root))
}

/// Name of the copy of the output that has only the part selected by the professor.
const FILTERED_STDOUT: &str = "stdout.filtered";

fn has_filter(node: &serde_json::Value) -> bool {
    node["filter_grep"].is_string() || node["filter_jsonpath"].is_string()
}

/// Select the part of the output that the professor asked to see.
///
/// Raw bytes remain unchanged in the test evidence directory and attempt log.
/// Invalid JSON or a missing selected field falls back to the full captured text.
///
/// # Parameters
/// - `captured`: lossy UTF-8 view of the latest captured stdout bytes.
/// - `node`: frozen workflow node containing optional `filter_grep` or `filter_jsonpath`.
fn filtered_stdout(captured: &str, node: &serde_json::Value) -> String {
    let mut output = captured.to_owned();
    if let Some(pattern) = node["filter_grep"].as_str()
        && let Ok(regex) = regex::Regex::new(pattern)
    {
        output = output
            .lines()
            .filter(|line| regex.is_match(line))
            .collect::<Vec<_>>()
            .join("\n");
    }
    if let Some(path) = node["filter_jsonpath"].as_str()
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(&output)
    {
        let selected = path
            .strip_prefix("$.")
            .map(|path| path.split('.').fold(&value, |value, field| &value[field]));
        if let Some(selected) = selected.filter(|value| !value.is_null())
            && let Ok(rendered) = serde_json::to_string(selected)
        {
            output = rendered;
        }
    }
    output
}

/// Build one ordered evaluation section with plain operation, result, and test IDs.
///
/// # Parameters
/// - `section`: evaluation section to summarize.
/// - `default_operation`: operation name used when the rule omits an explicit operation.
/// - `definition`: frozen source assessment preserving instructor-authored order.
/// - `evaluation`: committed result sections for this student.
fn evaluation_section_summary(
    section: &str,
    default_operation: &str,
    definition: &serde_yaml::Value,
    evaluation: &serde_yaml::Value,
) -> serde_yaml::Value {
    use serde_yaml::{Mapping, Value};
    let mut records = Vec::new();
    if let Some(rules) = definition[section].as_mapping() {
        for (key, rule) in rules {
            let Some(id) = key.as_str() else { continue };
            let mut record = Mapping::new();
            record.insert(Value::from("id"), Value::from(id));
            if let Some(name) = rule["name"].as_str() {
                record.insert(Value::from("name"), Value::from(name));
            }
            if let Some(description) = rule["description"].as_str() {
                record.insert(Value::from("description"), Value::from(description));
            }
            let operation = rule["operation"]
                .as_str()
                .or_else(|| rule["calculation"].as_str())
                .unwrap_or(default_operation);
            record.insert(Value::from("operation"), Value::from(operation));
            record.insert(
                Value::from("result"),
                evaluation[section]
                    .get(id)
                    .and_then(|value| value.get("value"))
                    .filter(|value| value.is_number())
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            let mut tests = Vec::new();
            match section {
                "checks" => tests.extend(
                    rule["tests"]
                        .as_sequence()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(Value::from),
                ),
                "marks" => {
                    tests.extend(
                        rule["tests"]
                            .as_sequence()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(Value::from),
                    );
                    for (_, binding) in rule["values"].as_mapping().into_iter().flatten() {
                        if let Some(test) = binding["test"].as_str() {
                            tests.push(Value::from(test));
                        }
                    }
                }
                "rubrics" => {
                    for criterion in rule["criteria"].as_sequence().into_iter().flatten() {
                        if let Some(check) = criterion["input"].as_str() {
                            tests.extend(
                                definition["checks"][check]["tests"]
                                    .as_sequence()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(Value::as_str)
                                    .map(Value::from),
                            );
                        }
                    }
                }
                "grades" => {
                    for rubric in rule["rubrics"]
                        .as_sequence()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        if let Some(criteria) =
                            definition["rubrics"][rubric]["criteria"].as_sequence()
                        {
                            for criterion in criteria {
                                if let Some(check) = criterion["input"].as_str() {
                                    tests.extend(
                                        definition["checks"][check]["tests"]
                                            .as_sequence()
                                            .into_iter()
                                            .flatten()
                                            .filter_map(Value::as_str)
                                            .map(Value::from),
                                    );
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            tests.dedup();
            record.insert(Value::from("tests"), Value::Sequence(tests));
            records.push(Value::Mapping(record));
        }
    }
    Value::Sequence(records)
}

/// Engine-owned command. Raw streams stay byte-exact and outside YAML summaries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttemptCommit {
    pub student: String,
    pub test: String,
    pub number: u32,
    pub prerequisites: Vec<serde_yaml::Value>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<thot_core::run_files::ReasonCode>,
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub standalone: bool,
    #[serde(default)]
    pub signal: Option<i32>,
    #[serde(default)]
    pub process_diagnostic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_result: Option<thot_core::native_test::ChildResult>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub artifacts: Vec<ArtifactCommit>,
    pub evaluation: serde_yaml::Value,
}

#[derive(Debug, Serialize)]
pub struct Acknowledgment {
    pub run_id: String,
    pub committed_attempts: usize,
}

/// Saved data kept in memory while a run is open, so that saving a result reads nothing else.
///
/// It is only a copy. `RunWriter::load` builds it again from the files when it is missing.
struct RunCache {
    plan: Arc<serde_json::Value>,
    evaluation_plan: serde_json::Value,
    active: Option<ActiveEvaluationRevision>,
    /// Students of the last regrading, if there was one.
    roster: Vec<serde_json::Value>,
    students: BTreeMap<String, Expedient>,
    /// Digest of the plan, once it has been checked.
    execution_digest: Option<String>,
}

/// Part of a student's data that changed and has to be written.
#[derive(Clone, Copy, PartialEq)]
enum Change<'a> {
    /// Progress and deliveries, which the student file does not show.
    Progress,
    /// A new attempt of one test.
    Test(&'a str),
    Evaluation,
    Everything,
}

pub struct RunWriter {
    path: PathBuf,
    _lock: File,
    status: Status,
    cache: Option<RunCache>,
}

impl RunWriter {
    pub fn begin(
        project: &Path,
        cache: &Path,
        runtime: &Path,
        group: Option<&str>,
    ) -> Result<Self> {
        for (path, volatile) in [(project, false), (cache, false), (runtime, true)] {
            preflight(path, volatile)?;
        }
        Self::reserve(project, group, Utc::now())
    }

    fn reserve(project: &Path, group: Option<&str>, now: DateTime<Utc>) -> Result<Self> {
        let runs = io(project.canonicalize())?.join("runs");
        directory(&runs)?;
        let base = format!("run_{}", now.format("%Y%m%d_%H%M%S_%3f"));
        let mut suffix = None;
        let path = loop {
            let name = suffix.map_or_else(|| base.clone(), |suffix| format!("{base}_{suffix}"));
            let candidate = runs.join(name);
            match fs::create_dir(&candidate) {
                Ok(()) => {
                    io(fs::set_permissions(
                        &candidate,
                        fs::Permissions::from_mode(0o700),
                    ))?;
                    sync(&runs)?;
                    break candidate;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    suffix = Some(suffix.map_or(0u64, |suffix| suffix + 1))
                }
                Err(error) => return Err(format!("{}: {error}", candidate.display())),
            }
        };
        let lock = writer_lock(&path)?;
        let status = Status {
            schema_version: STATUS_SCHEMA.into(),
            run_id: path.file_name().unwrap().to_str().unwrap().into(),
            group: group.map(str::to_owned),
            state: State::Starting,
            updated_at: now,
            committed_attempts: 0,
            error: None,
            attention: None,
            before_retry: None,
            retry_error: None,
        };
        let mut writer = Self {
            path,
            _lock: lock,
            status,
            cache: None,
        };
        for relative in [
            "snapshots",
            "runtime",
            "runtime/staging",
            "runtime/overlays",
        ] {
            directory(&writer.path.join(relative))?;
        }
        writer.yaml(
            "runtime/ownership.yaml",
            &serde_json::json!({
                "schema_version": "thot.ownership/v2",
                "run_id": writer.status.run_id,
                "owner_uid": unsafe { libc::geteuid() },
                "resources": [],
                "staging": "runtime/staging",
                "overlays": "runtime/overlays"
            }),
        )?;
        writer.persist_status()?;
        Ok(writer)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Return the present location of the project that contains the run.
    pub fn project(&self) -> Result<PathBuf> {
        project_of(&self.path)
    }
    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Save the next state of the run.
    ///
    /// # Parameters
    /// - `state`: next state; an invalid order is rejected.
    /// - `error`: why the class could not be processed, for a failed run.
    /// - `attention`: students whose results are incomplete, for a completed run.
    pub fn transition(
        &mut self,
        state: State,
        error: Option<String>,
        attention: Option<Attention>,
    ) -> Result<Acknowledgment> {
        if self.status.before_retry.is_some() && state.terminal() {
            return self.abandon_retry(error);
        }
        // The answer to an abandoned retry was lost, so it is asked for again.
        if self.status.retry_error.is_some() && self.status.state.terminal() && state.terminal() {
            return Ok(self.ack());
        }
        let allowed = matches!(
            (&self.status.state, &state),
            (
                State::Starting,
                State::Validating | State::Failed | State::Cancelled
            ) | (
                State::Validating,
                State::AwaitingAuthorization | State::Running | State::Failed | State::Cancelled
            ) | (
                State::AwaitingAuthorization,
                State::Running | State::Failed | State::Cancelled
            ) | (
                State::Running,
                State::Completed | State::Failed | State::Cancelled
            )
        );
        if !allowed {
            return Err("invalid run state transition".into());
        }
        let mut next = self.status.clone();
        next.state = state;
        next.error = error;
        next.attention = attention;
        next.updated_at = Utc::now();
        self.yaml("status.yaml", &next)?;
        self.status = next;
        if self.status.state.terminal() {
            self.finish_retry()?;
        }
        Ok(self.ack())
    }

    /// Open a finished run to complete it. Until the retry is applied, nothing else changes.
    pub fn begin_retry(&mut self) -> Result<()> {
        if !self.status.state.terminal() {
            return Err(format!(
                "run {} has not finished; use thot status",
                self.status.run_id
            ));
        }
        if !self.path.join("snapshots/effective-plan.yaml").exists() {
            return Err("the run ended before its plan was saved, so it has nothing to complete; use thot run".into());
        }
        require_no_resources(&self.path)?;
        for folder in ["runtime", "runtime/staging", "runtime/overlays"] {
            directory(&self.path.join(folder))?;
        }
        let staged = self.path.join(STAGED_PLAN);
        if staged.exists() {
            io(fs::remove_dir_all(&staged))?;
        }
        let mut next = self.status.clone();
        next.before_retry = Some(Ended {
            state: next.state,
            updated_at: next.updated_at,
            error: next.error.take(),
            attention: next.attention.take(),
        });
        next.state = State::Starting;
        next.retry_error = None;
        self.status = next;
        self.persist_status()
    }

    /// Give the run back the end that it had, because the retry did not start.
    ///
    /// # Parameters
    /// - `error`: why it did not start. Without one, the professor cancelled it.
    fn abandon_retry(&mut self, error: Option<String>) -> Result<Acknowledgment> {
        if self.path.join(PENDING_RETRY).exists() {
            return Err(
                "the retry was already being applied; it continues when the run is opened again"
                    .into(),
            );
        }
        let mut next = self.status.clone();
        let ended = next.before_retry.take().ok_or("no retry is starting")?;
        next.state = ended.state;
        next.updated_at = ended.updated_at;
        next.error = ended.error;
        next.attention = ended.attention;
        next.retry_error = Some(error.unwrap_or_else(|| RETRY_CANCELLED.into()));
        self.yaml("status.yaml", &next)?;
        self.status = next;
        Ok(self.ack())
    }

    /// Save how the retry in progress ended, if the run has one.
    fn finish_retry(&self) -> Result<()> {
        let mut saved = retries(&self.path)?;
        let Some(last) = saved.last_mut().filter(|last| last.finished_at.is_none()) else {
            return Ok(());
        };
        last.finished_at = Some(self.status.updated_at);
        last.state = serde_json::to_value(&self.status.state)
            .ok()
            .and_then(|state| state.as_str().map(str::to_owned));
        self.save_retries(saved)
    }

    fn save_retries(&self, retries: Vec<RetryRecord>) -> Result<()> {
        self.yaml(
            RETRIES,
            &Retries {
                schema_version: RETRIES_SCHEMA.into(),
                retries,
            },
        )
    }

    /// Change a finished run so that the listed tests can be executed, and set it running.
    ///
    /// The change is saved first and then applied. If it is interrupted, it is applied again
    /// from the beginning when the run is opened.
    ///
    /// # Parameters
    /// - `plan`: plan of the whole run with the current project. Its files are in the staging
    ///   folder.
    /// - `retry`: tests to execute and the reasons.
    /// - `approval`: authorization of the professor, when the plan has risks.
    pub fn reopen_for_retry(
        &mut self,
        plan: serde_json::Value,
        retry: crate::retry::RetryPlan,
        approval: Option<&crate::control::Authorization>,
    ) -> Result<Acknowledgment> {
        // The engine sends the same request again if it does not receive the answer.
        if self.status.state == State::Running {
            let applied: serde_json::Value =
                read_yaml(&self.path.join("snapshots/effective-plan.yaml"))?;
            return if applied["digest"] == plan["digest"] {
                Ok(self.ack())
            } else {
                Err("another plan is already running".into())
            };
        }
        let ended = self
            .status
            .before_retry
            .as_ref()
            .ok_or("the run was not opened for a retry")?;
        if !matches!(
            self.status.state,
            State::Validating | State::AwaitingAuthorization
        ) {
            return Err("a retry has to be validated first".into());
        }
        if plan["digest"].as_str() != Some(&crate::planning::execution_plan_digest(&plan)?) {
            return Err("the plan of the retry has a wrong digest".into());
        }
        let staged = self.path.join(STAGED_PLAN);
        for file in crate::planning::plan_files(&plan["plan"])? {
            file.read_verified(&staged, MAX_NATIVE_MODULE_BYTES)?;
            sync(&file.file.resolve(&staged))?;
        }
        let approval = match approval {
            Some(approval) => serde_yaml::to_value(approval),
            None => serde_yaml::to_value(Vec::<String>::new()),
        };
        let pending = PendingRetry {
            record: RetryRecord {
                started_at: Utc::now(),
                run_finished_at: ended.updated_at,
                finished_at: None,
                state: None,
                plan: retry,
            },
            plan: serde_yaml::to_value(plan).map_err(|error| error.to_string())?,
            approval: approval.map_err(|error| error.to_string())?,
        };
        self.yaml(PENDING_RETRY, &pending)?;
        self.apply_retry(pending)?;
        Ok(self.ack())
    }

    /// Apply a saved retry. Every step can be repeated without a different result.
    fn apply_retry(&mut self, pending: PendingRetry) -> Result<()> {
        self.cache = None;
        let compiled = serde_json::to_value(&pending.plan).map_err(|error| error.to_string())?;
        let retry = &pending.record.plan;
        self.save_plan_files(&compiled["plan"])?;
        let previous_rules = crate::grading::evaluation_plan(&self.path)?;
        let rules = serde_json::to_value(crate::planning::evaluation_plan_snapshot(&compiled)?)
            .map_err(|error| error.to_string())?;
        let digests = (
            compiled["digest"].as_str().ok_or("plan digest missing")?,
            rules["digest"].as_str().ok_or("rules digest missing")?,
        );
        let mut known: BTreeMap<_, _> = expedients(&self.path)?
            .into_iter()
            .map(|student| (student.student_id.clone(), student))
            .collect();
        for row in compiled["plan"]["students"]
            .as_array()
            .ok_or("plan students missing")?
        {
            let id = row["student_id"].as_str().ok_or("student ID missing")?;
            let changed = retry.changed_submissions.contains(id);
            let mut student = known
                .remove(id)
                .filter(|_| !changed)
                .unwrap_or_else(|| Expedient::without_results(id));
            if row[crate::retry::LEFT_PROJECT] != true {
                student.name = row["name"].as_str().unwrap_or(id).into();
                student.email = row["email"].as_str().map(str::to_owned);
                student.assignment =
                    serde_yaml::to_value(&row["assignments"]).map_err(|error| error.to_string())?;
            }
            for date in retry.new_dates.iter().filter(|date| date.student == id) {
                if let Some(record) = student.availability.get_mut(&date.delivery) {
                    record.modified_at = Some(date.modified_at.clone());
                }
            }
            let staging = self.path.join("runtime/staging").join(encode_id(id));
            for (delivery, record) in &mut student.availability {
                let copy = staging
                    .join(encode_id(delivery))
                    .join(format!("attempt-{}", record.attempt));
                // `thot cleanup` removes the copies without releasing them.
                record.released |= record.available && !copy.exists();
            }
            let mut reviews = crate::grading::reviews(&student)?;
            reviews.retain(|check, _| {
                previous_rules["definition"]["checks"][check]
                    == rules["definition"]["checks"][check]
            });
            student.evaluation = if reviews.is_empty() {
                serde_yaml::Value::Null
            } else {
                serde_yaml::to_value(crate::grading::only_reviews(id, digests, reviews))
                    .map_err(|error| error.to_string())?
            };
            let folder = self.path.join(encode_id(id));
            directory(&folder)?;
            self.yaml(&format!("{}/runtime.yaml", encode_id(id)), &student)?;
            let summary = format!("{}.yaml", student_expedient_filename(id));
            if !self.path.join(&summary).exists() {
                // Enough to find the student. The complete file is written below.
                self.yaml(
                    &summary,
                    &serde_json::json!({"student": {"student_id": id}}),
                )?;
            }
            if changed {
                for entry in io(fs::read_dir(&folder))? {
                    let path = io(entry)?.path();
                    if io(fs::symlink_metadata(&path))?.is_dir() {
                        io(fs::remove_dir_all(&path))?;
                    }
                }
                if staging.exists() {
                    io(fs::remove_dir_all(&staging))?;
                }
            }
        }
        self.save_snapshots(&pending.plan)?;
        self.yaml("snapshots/approvals.yaml", &pending.approval)?;
        for file in [
            "snapshots/evaluation-revision.yaml",
            "runtime/recovery.yaml",
        ] {
            let file = self.path.join(file);
            if file.exists() {
                io(fs::remove_file(&file))?;
                sync(file.parent().ok_or("missing parent")?)?;
            }
        }
        let mut manifest: serde_json::Value = read_yaml(&self.path.join("runtime/ownership.yaml"))?;
        let fields = manifest
            .as_object_mut()
            .ok_or("ownership manifest is invalid")?;
        // All were removed, and they can belong to another image.
        fields.insert("resources".into(), serde_json::json!([]));
        fields.remove("cleaned");
        fields.remove("cleaned_at");
        self.yaml("runtime/ownership.yaml", &manifest)?;
        let mut saved = retries(&self.path)?;
        if saved
            .last()
            .is_none_or(|last| last.started_at != pending.record.started_at)
        {
            saved.push(pending.record);
            self.save_retries(saved)?;
        }
        self.status.state = State::Running;
        self.status.error = None;
        self.status.attention = None;
        self.status.before_retry = None;
        self.status.retry_error = None;
        self.persist_status()?;
        // Reading a running run also writes the files made from the saved results.
        self.load()?;
        let staged = self.path.join(STAGED_PLAN);
        if staged.exists() {
            io(fs::remove_dir_all(&staged))?;
        }
        io(fs::remove_file(self.path.join(PENDING_RETRY)))?;
        sync(&self.path.join("snapshots"))
    }

    pub fn freeze(&mut self, plan: &CompiledPlan) -> Result<Acknowledgment> {
        plan.stage_files(&self.path.join(STAGED_PLAN))?;
        self.freeze_value(serde_yaml::to_value(plan).map_err(|error| error.to_string())?)
    }

    /// Copy the files of a plan from the staging folder to the run, after checking them.
    ///
    /// # Parameters
    /// - `plan`: plan that names the files.
    fn save_plan_files(&self, plan: &serde_json::Value) -> Result<()> {
        let staged = self.path.join(STAGED_PLAN);
        for reference in crate::planning::plan_files(plan)? {
            if reference
                .read_verified(&self.path, MAX_NATIVE_MODULE_BYTES)
                .is_ok()
            {
                continue;
            }
            let content = reference.read_verified(&staged, MAX_NATIVE_MODULE_BYTES)?;
            let mut folder = self.path.clone();
            let (parent, _) = reference
                .file
                .as_str()
                .rsplit_once('/')
                .ok_or("a file of the plan has no folder")?;
            for part in parent.split('/') {
                folder.push(part);
                directory(&folder)?;
            }
            atomic(&reference.file.resolve(&self.path), &content)?;
        }
        Ok(())
    }

    /// Save the parts of a plan that the run needs to be repeated, recovered and graded.
    fn save_snapshots(&self, value: &serde_yaml::Value) -> Result<()> {
        let source = &value["plan"];
        let tools = serde_yaml::to_value(serde_json::json!({
            "platform": serde_json::to_value(&source["platform"]).map_err(|error| error.to_string())?,
            "operations": serde_json::to_value(&source["operations"]).map_err(|error| error.to_string())?
        })).map_err(|error| error.to_string())?;
        let compiled = serde_json::to_value(value).map_err(|error| error.to_string())?;
        for (file, value) in [
            ("project", &source["snapshots"]["project"]),
            ("instance", &source["snapshots"]["instance"]),
            ("definition", &source["snapshots"]["assessment"]),
            ("origins", &source["origins"]),
            ("environment", &source["environment"]),
            ("tool-identities", &tools),
        ] {
            self.yaml(&format!("snapshots/{file}.yaml"), value)?;
        }
        self.yaml(
            "snapshots/evaluation-plan.yaml",
            &crate::planning::evaluation_plan_snapshot(&compiled)?,
        )?;
        let mut execution_plan = value.clone();
        execution_plan["schema_version"] = serde_yaml::Value::from(RUN_PLAN_SCHEMA);
        execution_plan
            .as_mapping_mut()
            .ok_or("compiled plan envelope must be a mapping")?
            .remove(serde_yaml::Value::from("evaluation_digest"));
        execution_plan["plan"]
            .as_mapping_mut()
            .ok_or("compiled plan data must be a mapping")?
            .remove(serde_yaml::Value::from("evaluation"));
        self.yaml("snapshots/effective-plan.yaml", &execution_plan)
    }

    /// Save the approved plan, its files and an empty record for each student.
    ///
    /// The files of the plan must already be in the staging folder of the run.
    ///
    /// # Parameters
    /// - `value`: compiled plan.
    pub fn freeze_value(&mut self, value: serde_yaml::Value) -> Result<Acknowledgment> {
        if self.status.state != State::Validating {
            return Err("snapshots require validating state".into());
        }
        let existing = self.path.join("snapshots/effective-plan.yaml");
        if existing.exists() {
            let previous: serde_yaml::Value = read_yaml(&existing)?;
            if previous["digest"] != value["digest"] {
                return Err("run already has a different frozen plan".into());
            }
            self.status.group = previous["plan"]["group"].as_str().map(str::to_owned);
            self.persist_status()?;
            return Ok(self.ack());
        }
        let source = &value["plan"];
        let compiled = serde_json::to_value(&value).map_err(|error| error.to_string())?;
        self.save_plan_files(&compiled["plan"])?;
        self.yaml("snapshots/approvals.yaml", &Vec::<String>::new())?;
        self.save_snapshots(&value)?;
        let staged = self.path.join(STAGED_PLAN);
        if staged.exists() {
            io(fs::remove_dir_all(&staged))?;
        }
        for student in source["students"]
            .as_sequence()
            .ok_or("plan students missing")?
        {
            let id = student["student_id"]
                .as_str()
                .ok_or("plan student ID missing")?;
            self.save_expedient(
                Expedient {
                    nodes: BTreeMap::new(),
                    schema_version: "thot.expedient/v2".into(),
                    student_id: id.into(),
                    name: student["name"].as_str().unwrap_or(id).into(),
                    email: student["email"].as_str().map(str::to_owned),
                    assignment: student["assignments"].clone(),
                    availability: BTreeMap::new(),
                    tests: BTreeMap::new(),
                    evaluation: serde_yaml::Value::Null,
                },
                Change::Everything,
            )?;
        }
        self.status.group = source["group"].as_str().map(str::to_owned);
        self.persist_status()?;
        Ok(self.ack())
    }

    /// Recompute and atomically publish one complete evaluation revision.
    ///
    /// # Parameters
    /// - `candidate`: plan compiled from the current project.
    ///
    /// # Returns
    /// The accepted differences between the project of the run and the current project. When a
    /// difference makes the saved results unusable, nothing is changed and the error lists them.
    pub fn reevaluate(
        &mut self,
        candidate: &impl Serialize,
    ) -> Result<crate::planning::reevaluation::ChangeReport> {
        self.require_regradable()?;
        let frozen = crate::recovery::frozen(&self.path)?;
        let candidate_json = serde_json::to_value(candidate).map_err(|error| error.to_string())?;
        let students = expedients(&self.path)?;
        let changes = crate::planning::reevaluation::reevaluation_changes(
            &frozen,
            &candidate_json,
            &students,
        )?;
        changes.require_compatible()?;
        let roster = candidate_json["plan"]["students"]
            .as_array()
            .ok_or("current plan has no students")?;
        let evaluation_plan = crate::planning::evaluation_plan_snapshot(&candidate_json)?;
        if candidate_json["evaluation_digest"].as_str() != Some(&evaluation_plan.digest) {
            return Err("compiled evaluation plan digest is invalid".into());
        }
        let previous = crate::grading::evaluation_plan(&self.path)?;
        for student in &students {
            if student.evaluation.is_null() {
                continue;
            }
            let evaluation: crate::grading::StudentEvaluation =
                serde_yaml::from_value(student.evaluation.clone())
                    .map_err(|error| error.to_string())?;
            for check_id in evaluation.reviews.keys() {
                if previous["definition"]["checks"][check_id]
                    != evaluation_plan.definition["checks"][check_id]
                {
                    return Err(format!(
                        "evaluation update changes reviewed check {check_id:?}; its saved decision cannot be reused"
                    ));
                }
            }
        }
        let evaluation_plan =
            serde_json::to_value(evaluation_plan).map_err(|error| error.to_string())?;
        let evaluations =
            crate::grading::evaluate_run_fresh_with_plan(&self.path, &evaluation_plan, roster)?;
        let expected = roster
            .iter()
            .filter_map(|student| student["student_id"].as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let actual = evaluations
            .iter()
            .map(|evaluation| evaluation.student_id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        if expected != actual || actual.len() != evaluations.len() {
            return Err("candidate evaluation does not cover every student exactly once".into());
        }
        let revision_id = uuid::Uuid::new_v4().simple().to_string();
        directory(&self.path.join("evaluation-revisions"))?;
        let revision = self.path.join("evaluation-revisions").join(&revision_id);
        directory(&revision)?;
        directory(&revision.join("students"))?;
        self.yaml(
            &format!("evaluation-revisions/{revision_id}/evaluation-plan.yaml"),
            &evaluation_plan,
        )?;
        self.yaml(
            &format!("evaluation-revisions/{revision_id}/roster.yaml"),
            &Roster {
                schema_version: ROSTER_SCHEMA.into(),
                students: roster.clone(),
            },
        )?;
        self.yaml(
            &format!("evaluation-revisions/{revision_id}/changes.yaml"),
            &serde_json::json!({
                "schema_version": CHANGES_SCHEMA,
                "accepted": changes.accepted,
            }),
        )?;
        for evaluation in evaluations {
            if evaluation.schema_version != "thot.evaluation/v1"
                || evaluation.execution_plan_digest != crate::recovery::execution_digest(&frozen)?
                || evaluation.evaluation_plan_digest
                    != evaluation_plan["digest"].as_str().unwrap_or_default()
            {
                return Err(format!(
                    "candidate evaluation identity is invalid for {}",
                    evaluation.student_id
                ));
            }
            self.yaml(
                &format!(
                    "evaluation-revisions/{revision_id}/students/{}.yaml",
                    encode_id(&evaluation.student_id)
                ),
                &evaluation,
            )?;
        }
        self.yaml(
            "snapshots/evaluation-revision.yaml",
            &ActiveEvaluationRevision {
                schema_version: "thot.evaluation-revision/v1".into(),
                revision_id,
                evaluation_plan_digest: evaluation_plan["digest"]
                    .as_str()
                    .ok_or("candidate evaluation digest missing")?
                    .into(),
            },
        )?;
        // The copy in memory has the previous rules and results.
        self.cache = None;
        Ok(changes)
    }

    /// Check that the run has final results that can be graded again.
    pub fn require_regradable(&self) -> Result<()> {
        match self.status.state {
            State::Completed | State::Failed => Ok(()),
            State::Cancelled => Err(
                "a cancelled run cannot be graded again because some tests were not run; \
                 use thot run retry to complete it"
                    .into(),
            ),
            _ => Err("a run can be graded again only after it finishes".into()),
        }
    }

    pub fn node(
        &mut self,
        student: &str,
        test: &str,
        progress: NodeProgress,
    ) -> Result<Acknowledgment> {
        if self.status.state != State::Running {
            return Err("node dispatch requires running state".into());
        }
        let plan = self.load()?.plan.clone();
        if !plan["plan"]["nodes"]
            .as_array()
            .is_some_and(|nodes| nodes.iter().any(|node| node["id"].as_str() == Some(test)))
        {
            return Err("unknown frozen workflow node".into());
        }
        let mut expedient = self.student(student)?;
        expedient.nodes.insert(test.into(), progress);
        self.save_expedient(expedient, Change::Progress)?;
        Ok(self.ack())
    }
    /// Acquire or replay a delivery only for the active frozen workflow attempt.
    ///
    /// The local agent does the same three steps separately, because the download can be long.
    ///
    /// # Parameters
    /// - `request`: assigned delivery and limits of the download.
    pub fn acquire(&mut self, request: &AcquireRequest) -> Result<serde_json::Value> {
        match self.begin_acquisition(request)? {
            Acquisition::Known(answer) => Ok(answer),
            Acquisition::Download(download) => self.finish_acquisition(download.run()?),
        }
    }

    /// Compare a request with the frozen plan, and return its answer if it is already saved.
    ///
    /// # Parameters
    /// - `request`: assigned delivery and limits of the download.
    pub(crate) fn begin_acquisition(&mut self, request: &AcquireRequest) -> Result<Acquisition> {
        let AcquireRequest {
            student,
            test,
            delivery,
            source,
            attempt,
            timeout_ms,
            ref cancel,
        } = *request;
        let plan = self.load()?.plan.clone();
        let plan = &plan["plan"];
        let expedient = self.student(student)?;
        let node = plan["nodes"]
            .as_array()
            .and_then(|nodes| nodes.iter().find(|node| node["id"].as_str() == Some(test)))
            .ok_or("unknown acquisition node")?;
        if self.status.state != State::Running
            || node["operation"] != "delivery/acquire"
            || node["parameters"]["delivery"]["delivery_id"].as_str() != Some(delivery)
            || !expedient
                .nodes
                .get(test)
                .is_some_and(|node| node.eligible && node.attempt == attempt)
        {
            return Err("acquisition does not match the active frozen node".into());
        }
        let assignment = &expedient.assignment[delivery];
        if assignment["source"].as_str() != Some(source) {
            return Err("acquisition source identity mismatch".into());
        }
        let locator = assignment["locator"]
            .as_str()
            .ok_or("assignment locator missing")?;
        let group = plan["group"].as_str().ok_or("frozen group missing")?;
        let source_config = &plan["sources"][source];
        let source_kind = acquisition_source_kind(source_config)?;
        let limits = &plan["settings"]["delivery"];
        let path = self
            .path
            .join("runtime/staging")
            .join(encode_id(student))
            .join(encode_id(delivery))
            .join(format!("attempt-{attempt}"));
        let timeout = node["settings"]["timeout_seconds"]
            .as_u64()
            .ok_or("node timeout missing")?;
        if timeout_ms == 0 || timeout_ms > timeout.saturating_mul(1000) {
            return Err("acquisition deadline exceeds frozen node limit".into());
        }
        if let Some(record) = expedient
            .availability
            .get(delivery)
            .filter(|record| record.attempt == attempt)
        {
            if record.group != group || record.source != source || record.locator != locator {
                return Err("retained acquisition identity mismatch".into());
            }
            if record.available {
                let expected = thot_delivery::Receipt {
                    bytes: record
                        .bytes
                        .ok_or("retained acquisition byte count missing")?,
                    sha256: record
                        .sha256
                        .clone()
                        .ok_or("retained acquisition digest missing")?,
                };
                thot_delivery::verify_staged(&path, &expected)?;
                return Ok(Acquisition::Known(
                    serde_json::json!({"available":true,"attempt":attempt,"bytes":expected.bytes,"sha256":expected.sha256,"path":path}),
                ));
            }
            let (outcome, reason) = record
                .reason
                .as_deref()
                .unwrap_or("platform_error: acquisition failed")
                .split_once(": ")
                .unwrap_or(("platform_error", "acquisition failed"));
            return Ok(Acquisition::Known(unavailable(
                outcome,
                reason,
                record.retryable,
            )));
        }
        let delivery_limits = thot_core::DeliveryLimits {
            max_bytes: limits["max_bytes"]
                .as_u64()
                .ok_or("delivery max_bytes missing")?,
            max_files: limits["max_files"]
                .as_u64()
                .ok_or("delivery max_files missing")? as usize,
        };
        let origin = match source_kind {
            "local" => Origin::Local {
                project: self.project()?,
                source_directory: assignment["source_directory"]
                    .as_str()
                    .ok_or("frozen local source directory missing")?
                    .into(),
                directory: plan["deliveries"][delivery]["kind"] == "directory",
            },
            _ => {
                if plan["deliveries"][delivery]["kind"] == "directory" {
                    return Err("directory deliveries currently require a local source".into());
                }
                Origin::Drive {
                    folder_url: source_config["folder_url"]
                        .as_str()
                        .ok_or("frozen Drive folder URL missing")?
                        .into(),
                    file_id: locator
                        .strip_prefix("gdrive:")
                        .ok_or("frozen Drive locator is invalid")?
                        .into(),
                }
            }
        };
        Ok(Acquisition::Download(Box::new(Download {
            student: student.into(),
            delivery: delivery.into(),
            origin,
            path,
            limits: delivery_limits,
            stop: thot_delivery::Stop::after(
                std::time::Duration::from_millis(timeout_ms),
                cancel.clone(),
            ),
            record: Availability {
                group: group.into(),
                source: source.into(),
                locator: locator.into(),
                attempt,
                available: false,
                sha256: None,
                provider_id: None,
                name: assignment["name"].as_str().map(str::to_owned),
                revision: None,
                bytes: None,
                created_at: None,
                modified_at: None,
                mime_type: None,
                source_checksum: None,
                released: false,
                release_error: None,
                reason: None,
                retryable: false,
            },
        })))
    }

    /// Save the result of a download and return the answer for the engine.
    ///
    /// A cancelled download is not saved, because it says nothing about the delivery.
    ///
    /// # Parameters
    /// - `downloaded`: result of the thread that did the download.
    pub(crate) fn finish_acquisition(
        &mut self,
        downloaded: Downloaded,
    ) -> Result<serde_json::Value> {
        if let Some(mut record) = downloaded.record {
            // Results of two submissions are never mixed.
            let expedient = self.student(&downloaded.student)?;
            let same = expedient
                .availability
                .get(&downloaded.delivery)
                .is_none_or(|previous| {
                    !previous.available || !record.available || previous.sha256 == record.sha256
                });
            if !same {
                let copy = downloaded.answer["path"].as_str().map(PathBuf::from);
                if let Some(copy) = copy.filter(|copy| copy.starts_with(&self.path)) {
                    io(fs::remove_file(copy))?;
                }
                return Ok(unavailable(
                    "platform_error",
                    "the submission changed while its saved results were being completed; use thot run retry",
                    false,
                ));
            }
            // A failed download does not hide that the saved results used a copy.
            if let Some(previous) = expedient.availability.get(&downloaded.delivery)
                && previous.available
                && !record.available
            {
                record = Availability {
                    attempt: record.attempt,
                    released: true,
                    ..previous.clone()
                };
            }
            self.record_availability(&downloaded.student, &downloaded.delivery, record)?;
        }
        Ok(downloaded.answer)
    }

    /// Remove one verified staging copy after its frozen workflow release node.
    ///
    /// # Parameters
    /// - `student`: student identity whose frozen assignment is being released.
    /// - `test`: release node ID whose current attempt is being dispatched.
    /// - `delivery`: logical delivery ID from that assignment.
    /// - `attempt`: current release node attempt.
    /// - `acquisition_attempt`: acquisition attempt whose exact staging path is removed.
    pub fn release(
        &mut self,
        student: &str,
        test: &str,
        delivery: &str,
        attempt: u32,
        acquisition_attempt: u32,
    ) -> Result<Acknowledgment> {
        if self.status.state != State::Running || attempt == 0 || acquisition_attempt == 0 {
            return Err("release requires a running assessment and a positive attempt".into());
        }
        let plan = self.load()?.plan.clone();
        let release_node = plan["plan"]["nodes"]
            .as_array()
            .and_then(|nodes| {
                nodes.iter().find(|node| {
                    node["id"].as_str() == Some(test)
                        && node["operation"] == "delivery/release"
                        && node["parameters"]["delivery"]["delivery_id"].as_str() == Some(delivery)
                })
            })
            .ok_or("release does not match a frozen release node")?;
        let mut expedient = self.student(student)?;
        if !expedient
            .nodes
            .get(test)
            .is_some_and(|node| node.eligible && node.attempt == attempt)
        {
            return Err("release node is not the active frozen workflow attempt".into());
        }
        let record = expedient
            .availability
            .get(delivery)
            .cloned()
            .ok_or("delivery has no acquisition receipt")?;
        if expedient.student_id != student
            || record.attempt != acquisition_attempt
            || !record.available
        {
            return Err("release does not match an available frozen acquisition".into());
        }
        if record.released {
            return Ok(self.ack());
        }
        let path = self
            .path
            .join("runtime/staging")
            .join(encode_id(student))
            .join(encode_id(delivery))
            .join(format!("attempt-{acquisition_attempt}"));
        let receipt = thot_delivery::Receipt {
            bytes: record.bytes.ok_or("acquisition byte count missing")?,
            sha256: record.sha256.clone().ok_or("acquisition digest missing")?,
        };
        if record.release_error.as_deref() == Some("release_pending") && !path.exists() {
            let record = expedient.availability.get_mut(delivery).unwrap();
            record.released = true;
            record.release_error = None;
            self.save_expedient(expedient, Change::Progress)?;
            return Ok(self.ack());
        }
        if let Err(error) = thot_delivery::verify_staged(&path, &receipt) {
            expedient
                .availability
                .get_mut(delivery)
                .unwrap()
                .release_error = Some(error.to_string());
            self.save_expedient(expedient, Change::Progress)?;
            return Err(format!("staging copy failed release verification: {error}"));
        }
        expedient
            .availability
            .get_mut(delivery)
            .unwrap()
            .release_error = Some("release_pending".into());
        self.save_expedient(expedient.clone(), Change::Progress)?;
        if let Err(error) = fs::remove_file(&path) {
            expedient
                .availability
                .get_mut(delivery)
                .unwrap()
                .release_error = Some(error.to_string());
            self.save_expedient(expedient, Change::Progress)?;
            return Err(error.to_string());
        }
        sync(path.parent().ok_or("staging path has no parent")?)?;
        let record = expedient.availability.get_mut(delivery).unwrap();
        record.released = true;
        record.release_error = None;
        let _ = release_node;
        self.save_expedient(expedient, Change::Progress)?;
        Ok(self.ack())
    }

    /// Persist a validated instructor decision for one frozen review check.
    ///
    /// # Parameters
    /// - `student_id`: student identity from this run's frozen roster.
    /// - `check_id`: frozen check whose predicate requires instructor review.
    /// - `review`: immutable reviewer identity, decision, timestamp, and optional note.
    pub fn record_review(
        &mut self,
        student_id: &str,
        check_id: &str,
        review: crate::grading::ReviewRecord,
    ) -> Result<()> {
        if !matches!(self.status.state, State::Completed | State::Failed) {
            return Err("reviews require a completed or failed run".into());
        }
        let evaluation_plan = crate::grading::evaluation_plan(&self.path)?;
        let rules: crate::planning::evaluation::Evaluation =
            serde_json::from_value(evaluation_plan["rules"].clone())
                .map_err(|error| format!("evaluation plan: {error}"))?;
        if !rules.checks.get(check_id).is_some_and(|check| {
            matches!(
                check.predicate,
                crate::planning::evaluation::Predicate::Review { .. }
            )
        }) {
            return Err("check is not an instructor review in the frozen plan".into());
        }
        if review.reviewer.is_empty()
            || review.reviewer.len() > 128
            || review.reviewer.bytes().any(|byte| byte.is_ascii_control())
            || review.comment.as_ref().is_some_and(|comment| {
                comment.len() > 4000
                    || comment.chars().any(|character| {
                        character.is_control() && !matches!(character, '\n' | '\t')
                    })
            })
        {
            return Err("review identity or comment is invalid or too long".into());
        }
        let active = active_evaluation_revision(&self.path)?;
        if revision_roster(&self.path, active.as_ref())?
            .is_some_and(|roster| !roster.iter().any(|row| row["student_id"] == student_id))
        {
            return Err(format!(
                "student {student_id:?} is not in the roster of the last regrading"
            ));
        }
        let mut student = self
            .student(student_id)
            .map_err(|_| format!("student {student_id:?} has no results in this run"))?;
        let mut evaluation = if student.evaluation.is_null() {
            crate::grading::evaluate_run(&self.path)?
                .into_iter()
                .find(|value| value.student_id == student_id)
                .ok_or("review student is not in this run")?
        } else {
            serde_yaml::from_value(student.evaluation.clone()).map_err(|error| error.to_string())?
        };
        if let Some(previous) = evaluation.reviews.get(check_id) {
            if previous.decision == review.decision
                && previous.reviewer == review.reviewer
                && previous.comment == review.comment
            {
                return Ok(());
            }
            return Err("an instructor decision is already recorded for this check".into());
        }
        evaluation.reviews.insert(check_id.into(), review);
        student.evaluation = serde_yaml::to_value(evaluation).map_err(|error| error.to_string())?;
        self.save_expedient(student, Change::Evaluation)
    }

    /// Persist an evaluation derived from this run's frozen plan and committed evidence.
    ///
    /// # Parameters
    /// - `evaluation`: complete student evaluation whose plan/student identity is verified.
    pub fn commit_evaluation(
        &mut self,
        evaluation: crate::grading::StudentEvaluation,
    ) -> Result<()> {
        self.persist_evaluation(evaluation, false)
    }

    /// Replace a student's evaluation after explicitly rerunning the evaluation phase.
    ///
    /// # Parameters
    /// - `evaluation`: freshly recomputed result tied to this run's execution and evaluation digests.
    pub fn replace_evaluation(
        &mut self,
        evaluation: crate::grading::StudentEvaluation,
    ) -> Result<()> {
        self.persist_evaluation(evaluation, true)
    }

    /// Validate and persist an evaluation, optionally allowing deliberate recomputation.
    ///
    /// # Parameters
    /// - `evaluation`: complete evaluation for one run student.
    /// - `allow_recompute`: permit replacing previously resolved scores when true.
    fn persist_evaluation(
        &mut self,
        evaluation: crate::grading::StudentEvaluation,
        allow_recompute: bool,
    ) -> Result<()> {
        if !matches!(
            self.status.state,
            State::Running | State::Completed | State::Failed
        ) {
            return Err("evaluation requires a running or reviewable run".into());
        }
        if allow_recompute && !matches!(self.status.state, State::Completed | State::Failed) {
            return Err("evaluation replacement requires a terminal run".into());
        }
        let execution_digest = self.execution_digest()?;
        if evaluation.schema_version != "thot.evaluation/v1"
            || execution_digest != evaluation.execution_plan_digest
            || self.load()?.evaluation_plan["digest"].as_str()
                != Some(evaluation.evaluation_plan_digest.as_str())
        {
            return Err("evaluation belongs to another execution or evaluation plan".into());
        }
        let mut student = self.student(&evaluation.student_id)?;
        let value = serde_yaml::to_value(evaluation).map_err(|e| e.to_string())?;
        if !student.evaluation.is_null() {
            let previous: crate::grading::StudentEvaluation =
                serde_yaml::from_value(student.evaluation.clone()).map_err(|e| e.to_string())?;
            let next: crate::grading::StudentEvaluation =
                serde_yaml::from_value(value.clone()).map_err(|e| e.to_string())?;
            let rules = &self.load()?.evaluation_plan["rules"]["checks"];
            let repeated = |id: &str, review: &crate::grading::ReviewRecord| {
                serde_json::from_value::<Vec<String>>(rules[id]["tests"].clone())
                    .is_ok_and(|tests| !crate::grading::review_is_current(&student, &tests, review))
            };
            let kept = previous.reviews.iter().all(|(id, review)| {
                next.reviews
                    .get(id)
                    .map_or_else(|| repeated(id, review), |saved| saved == review)
            });
            if !kept
                || next
                    .reviews
                    .keys()
                    .any(|id| !previous.reviews.contains_key(id))
            {
                return Err("instructor review decisions are immutable".into());
            }
            if !allow_recompute {
                for (old, new) in [
                    (&previous.checks, &next.checks),
                    (&previous.rubrics, &next.rubrics),
                    (&previous.grades, &next.grades),
                ] {
                    for (id, result) in old {
                        if result.state == crate::grading::State::Resolved
                            && new.get(id) != Some(result)
                        {
                            return Err(
                                "student evaluation already committed with different results"
                                    .into(),
                            );
                        }
                    }
                }
            }
            if student.evaluation == value {
                return Ok(());
            }
        }
        student.evaluation = value;
        self.save_expedient(student, Change::Evaluation)
    }

    pub fn recovery_restart(&self, limit: u32) -> Result<bool> {
        let file = self.path.join("runtime/recovery.yaml");
        let previous = if file.exists() {
            read_yaml::<serde_json::Value>(&file)?["restarts"]
                .as_u64()
                .unwrap_or(0)
        } else {
            0
        };
        let exhausted = previous >= u64::from(limit);
        self.yaml(
            "runtime/recovery.yaml",
            &serde_json::json!({"restarts":previous+1,"limit":limit,"exhausted":exhausted}),
        )?;
        Ok(exhausted)
    }
    pub fn unfinished(&mut self, outcome: &str, all: bool) -> Result<()> {
        if !["interrupted", "cancelled"].contains(&outcome) {
            return Err("invalid unfinished outcome".into());
        }
        // A retry leaves alone the tests that it was not asked for.
        let retry = retries(&self.path)?.pop();
        let cache = self.load()?;
        let plan = cache.plan.clone();
        for student in cache.students.values().cloned().collect::<Vec<_>>() {
            for node in plan["plan"]["nodes"]
                .as_array()
                .ok_or("frozen nodes missing")?
            {
                let test = node["id"].as_str().ok_or("node id missing")?;
                let progress = student.nodes.get(test);
                let latest = student
                    .tests
                    .get(test)
                    .and_then(|a| a.iter().max_by_key(|a| a.number));
                let number = progress.map(|p| p.attempt).unwrap_or(1);
                let asked = retry.as_ref().is_none_or(|retry| {
                    crate::recovery::asked_after(retry, &student.student_id).contains_key(test)
                });
                if progress.is_none() && !asked {
                    continue;
                }
                if latest.is_some_and(|a| a.number >= number) || (!all && progress.is_none()) {
                    continue;
                }
                self.commit_attempt(AttemptCommit {
                    student: student.student_id.clone(),
                    test: test.into(),
                    number,
                    prerequisites: node["requires"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|r| serde_yaml::to_value(r).unwrap())
                        .collect(),
                    started_at: progress.and_then(|p| p.started_at).unwrap_or_else(Utc::now),
                    finished_at: Utc::now(),
                    outcome: outcome.into(),
                    reason_code: Some(if outcome == "cancelled" {
                        thot_core::run_files::ReasonCode::Cancelled
                    } else {
                        thot_core::run_files::ReasonCode::Interrupted
                    }),
                    exit_code: Some(if outcome == "cancelled" { 130 } else { 143 }),
                    standalone: false,
                    signal: None,
                    process_diagnostic: None,
                    runner_exit_code: None,
                    runner_signal: None,
                    child_result: None,
                    stdout: vec![],
                    stderr: format!("work {outcome} before a committed observation").into_bytes(),
                    stdout_truncated: false,
                    stderr_truncated: false,
                    artifacts: vec![],
                    evaluation: serde_yaml::Value::Null,
                })?;
            }
        }
        Ok(())
    }

    pub fn record_resource(
        &self,
        resource: &thot_core::sandbox_contracts::provider::OwnedResource,
    ) -> Result<()> {
        self.record_resource_inner(resource, false)
    }
    pub fn record_reconciled_resource(
        &self,
        resource: &thot_core::sandbox_contracts::provider::OwnedResource,
    ) -> Result<()> {
        self.record_resource_inner(resource, true)
    }
    /// Validate provider-specific ownership paths and persist one resource lifecycle transition.
    ///
    /// # Parameters
    /// - `self`: run writer owning the runtime and frozen status.
    /// - `resource`: provider-owned resource identity and current lifecycle state.
    /// - `cleanup`: whether a terminal run may record a reconciliation update.
    fn record_resource_inner(
        &self,
        resource: &thot_core::sandbox_contracts::provider::OwnedResource,
        cleanup: bool,
    ) -> Result<()> {
        if (self.status.state != State::Running && !(cleanup && self.status.state.terminal()))
            || resource.run_id != self.status.run_id
        {
            return Err("resource intent does not belong to the running assessment".into());
        }
        let uuid = uuid::Uuid::parse_str(&resource.uuid).map_err(|error| error.to_string())?;
        if uuid.to_string() != resource.uuid || resource.domain != format!("thot-{uuid}") {
            return Err("noncanonical resource UUID".into());
        }
        let directory = format!("runtime/overlays/{}", resource.uuid);
        let cache = match resource.provider {
            Some(thot_core::sandbox_contracts::ProviderKind::KvmDebian) => "debian",
            Some(thot_core::sandbox_contracts::ProviderKind::KvmAlpine) | None => "alpine",
            Some(thot_core::sandbox_contracts::ProviderKind::Docker)
            | Some(thot_core::sandbox_contracts::ProviderKind::Host) => {
                return Err("provider has no qualified cache namespace".into());
            }
        };
        thot_core::sandbox_contracts::validate_sha256(&resource.cache_key)
            .map_err(|error| error.to_string())?;
        if resource.overlay.as_str() != format!("{directory}/disk.qcow2")
            || resource.seed.as_str() != format!("{directory}/seed.iso")
            || resource.baseline.as_str()
                != format!("{cache}/{}/baseline.qcow2", resource.cache_key)
            || resource.cache_lease.as_str()
                != format!(
                    "{cache}/leases/{}/{}.json",
                    resource.cache_key, resource.uuid
                )
        {
            return Err("resource paths are outside the owning run or cache".into());
        }
        if !self
            .cache
            .as_ref()
            .is_some_and(|cache| cache.students.contains_key(&resource.student_id))
        {
            read_expedient(
                &self.path,
                &student_expedient_filename(&resource.student_id),
            )?;
        }
        let mut manifest: serde_json::Value = read_yaml(&self.path.join("runtime/ownership.yaml"))?;
        let resources = manifest["resources"]
            .as_array_mut()
            .ok_or("ownership manifest has no resources list")?;
        let value = serde_json::to_value(resource).map_err(|error| error.to_string())?;
        if let Some(previous) = resources
            .iter_mut()
            .find(|previous| previous["uuid"].as_str() == Some(&resource.uuid))
        {
            let old = previous["state"].as_str().ok_or("resource state missing")?;
            let allowed = old == resource.state
                || matches!(
                    (old, resource.state.as_str()),
                    ("intent", "active" | "destroying")
                        | ("active", "authenticated" | "destroying")
                        | ("authenticated", "destroying")
                        | ("destroying", "removed")
                );
            if !allowed
                || previous["overlay"] != value["overlay"]
                || previous["student_id"] != value["student_id"]
                || previous["domain"] != value["domain"]
                || previous["baseline"] != value["baseline"]
            {
                return Err("resource identity or lifecycle transition changed".into());
            }
            *previous = value;
        } else {
            if resource.state != "intent" {
                return Err("resource must be recorded before creation".into());
            }
            resources.push(value);
        }
        self.yaml("runtime/ownership.yaml", &manifest)
    }

    pub fn mark_cleaned(&self) -> Result<()> {
        if !self.status.state.terminal() {
            return Err("cannot clean an unfinished run".into());
        }
        let mut manifest: serde_json::Value = read_yaml(&self.path.join("runtime/ownership.yaml"))?;
        if manifest["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["state"] != "removed")
        {
            return Err("owned resources remain; runtime preserved".into());
        }
        manifest["cleaned"] = true.into();
        manifest["cleaned_at"] = Utc::now().to_rfc3339().into();
        self.yaml("runtime/ownership.yaml", &manifest)
    }
    pub fn record_approval(&self, approval: &impl Serialize) -> Result<()> {
        if self.status.state != State::AwaitingAuthorization {
            return Err("approval requires pending authorization".into());
        }
        self.yaml("snapshots/approvals.yaml", approval)
    }

    pub fn record_availability(
        &mut self,
        student: &str,
        delivery: &str,
        record: Availability,
    ) -> Result<Acknowledgment> {
        if self.status.state != State::Running {
            return Err("availability requires a running assessment".into());
        }
        let mut expedient = self.student(student)?;
        if expedient.assignment.get(delivery).is_none() {
            return Err("availability does not match the frozen assignment".into());
        }
        let assignment = &expedient.assignment[delivery];
        if assignment["source"].as_str() != Some(&record.source)
            || assignment["locator"].as_str() != Some(&record.locator)
            || self.status.group.as_deref() != Some(&record.group)
            || record.attempt == 0
            || record.available != record.sha256.is_some()
        {
            return Err("availability provenance does not match the frozen assignment".into());
        }
        if let Some(digest) = &record.sha256 {
            thot_core::sandbox_contracts::validate_sha256(digest)
                .map_err(|error| error.to_string())?;
        }
        if let Some(previous) = expedient.availability.get(delivery)
            && (previous.attempt > record.attempt
                || previous.attempt == record.attempt && previous != &record)
        {
            return Err("availability attempt already committed".into());
        }
        expedient.availability.insert(delivery.into(), record);
        self.save_expedient(expedient, Change::Progress)?;
        Ok(self.ack())
    }

    /// The local agent holds this writer exclusively and serializes engine commands.
    pub fn commit_attempt(&mut self, commit: AttemptCommit) -> Result<Acknowledgment> {
        if self.status.state != State::Running
            || commit.number == 0
            || commit.student.is_empty()
            || commit.test.is_empty()
            || commit.finished_at < commit.started_at
        {
            return Err("invalid attempt or run state".into());
        }
        let student = encode_id(&commit.student);
        let test = encode_id(&commit.test);
        let relative = format!("{student}/{test}/attempt-{}", commit.number);
        let plan = self.load()?.plan.clone();
        let mut expedient = self.student(&commit.student)?;
        let stream = |name: &str, bytes: &[u8], truncated| Stream {
            path: format!("{relative}/{name}"),
            bytes: bytes.len() as u64,
            truncated,
            sha256: format!("{:x}", Sha256::digest(bytes)),
        };
        let artifacts = validate_artifact_commits(
            &plan,
            &commit.test,
            &relative,
            &commit.artifacts,
            commit.outcome == "completed"
                && (!commit.standalone || commit.runner_exit_code.or(commit.exit_code) == Some(0)),
        )?;
        if let Some(child) = &commit.child_result {
            use thot_core::native_test::{CHILD_RESULT_ROLE, ChildResult};
            let record = commit
                .artifacts
                .iter()
                .find(|artifact| artifact.role == CHILD_RESULT_ROLE)
                .ok_or("child result has no committed artifact")?;
            if !commit.standalone
                || commit.runner_exit_code != Some(0)
                || child != &ChildResult::decode(&record.bytes)?
                || child.exit_code != commit.exit_code
                || child.signal != commit.signal
            {
                return Err("child result contradicts the attempt evidence".into());
            }
        }
        let exit_code = if commit.standalone {
            commit.exit_code
        } else {
            reported_exit_code(&commit.outcome, commit.exit_code)
        };
        let attempt = Attempt {
            number: commit.number,
            prerequisites: commit.prerequisites,
            started_at: commit.started_at,
            finished_at: commit.finished_at,
            outcome: commit.outcome,
            reason_code: commit.reason_code,
            exit_code,
            signal: commit.signal,
            process_diagnostic: commit.process_diagnostic,
            runner_exit_code: commit.runner_exit_code,
            runner_signal: commit.runner_signal,
            child_result: commit.child_result,
            stdout: stream("stdout", &commit.stdout, commit.stdout_truncated),
            stderr: stream("stderr", &commit.stderr, commit.stderr_truncated),
            artifacts,
            evaluation: commit.evaluation,
        };
        if let Some(previous) = expedient
            .tests
            .get(&commit.test)
            .and_then(|attempts| attempts.iter().find(|old| old.number == commit.number))
        {
            if previous != &attempt {
                return Err("attempt identity already committed with different evidence".into());
            }
            verify_stream(&self.path, &previous.stdout)?;
            verify_stream(&self.path, &previous.stderr)?;
            for artifact in &previous.artifacts {
                verify_stream(&self.path, &artifact.stream)?;
            }
        } else {
            let attempts = expedient.tests.entry(commit.test.clone()).or_default();
            if attempts
                .last()
                .is_some_and(|old| old.number >= attempt.number)
            {
                return Err("attempt numbers must increase".into());
            }
            directory(&self.path.join(&student))?;
            directory(&self.path.join(&student).join(&test))?;
            // Files left before the expedient commit are orphans and can be republished.
            directory(&self.path.join(&relative))?;
            atomic(&self.path.join(&relative).join("stdout"), &commit.stdout)?;
            atomic(&self.path.join(&relative).join("stderr"), &commit.stderr)?;
            if !commit.artifacts.is_empty() {
                for (data, artifact) in commit.artifacts.iter().zip(&attempt.artifacts) {
                    let artifact_path = self.path.join(&artifact.stream.path);
                    if let Some(parent) = artifact_path.parent() {
                        directory(parent)?;
                    }
                    atomic(&artifact_path, &data.bytes)?;
                }
            }
            attempts.push(attempt);
            self.save_expedient(expedient, Change::Test(&commit.test))?;
            self.status.committed_attempts += 1;
            self.persist_status()?;
        }
        Ok(self.ack())
    }

    /// Return the saved data of the run, reading it from the files the first time.
    ///
    /// Reading also finishes a save that was interrupted: the runtime record of a student is
    /// written first, and the files made from it are written again if they do not match.
    fn load(&mut self) -> Result<&RunCache> {
        if self.cache.is_none() {
            let active = active_evaluation_revision(&self.path)?;
            let students: BTreeMap<_, _> = expedients_at_revision(&self.path, active.as_ref())?
                .into_iter()
                .map(|student| (student.student_id.clone(), student))
                .collect();
            let cache = RunCache {
                plan: Arc::new(read_yaml(&self.path.join("snapshots/effective-plan.yaml"))?),
                evaluation_plan: crate::grading::evaluation_plan(&self.path)?,
                roster: revision_roster(&self.path, active.as_ref())?.unwrap_or_default(),
                active,
                students,
                execution_digest: None,
            };
            if self.status.state == State::Running {
                for student in cache.students.values() {
                    self.publish(&cache, student, Change::Everything)?;
                }
            }
            let committed = cache
                .students
                .values()
                .flat_map(|student| student.tests.values())
                .map(Vec::len)
                .sum();
            if self.status.committed_attempts != committed {
                self.status.committed_attempts = committed;
                self.persist_status()?;
            }
            self.cache = Some(cache);
        }
        self.cache
            .as_ref()
            .ok_or_else(|| "the run is not loaded".into())
    }

    /// Return the saved data of one student.
    fn student(&mut self, id: &str) -> Result<Expedient> {
        self.load()?
            .students
            .get(id)
            .cloned()
            .ok_or_else(|| format!("student {id:?} is not in this run"))
    }

    /// Check the saved plan once and return its digest.
    fn execution_digest(&mut self) -> Result<String> {
        if let Some(digest) = &self.load()?.execution_digest {
            return Ok(digest.clone());
        }
        let digest = crate::recovery::execution_digest(&crate::recovery::frozen(&self.path)?)?;
        if let Some(cache) = &mut self.cache {
            cache.execution_digest = Some(digest.clone());
        }
        Ok(digest)
    }

    pub fn reopen(path: &Path, cache: &Path, runtime: &Path) -> Result<Self> {
        for (path, volatile) in [(path, false), (cache, false), (runtime, true)] {
            preflight(path, volatile)?;
        }
        Self::open(path)
    }

    /// Open a saved run in a test, without the storage checks of the real host.
    #[cfg(test)]
    pub(crate) fn reopen_for_test(path: &Path) -> Result<Self> {
        Self::open(path)
    }

    fn open(path: &Path) -> Result<Self> {
        let lock = writer_lock(path)?;
        let status = read_status(path)?;
        project_of(path)?;
        let mut writer = Self {
            path: io(path.canonicalize())?,
            _lock: lock,
            status,
            cache: None,
        };
        let pending = path.join(PENDING_RETRY);
        if pending.exists() {
            writer.apply_retry(read_yaml(&pending)?)?;
        }
        for student in expedients(path)? {
            for attempt in student.tests.values().flatten() {
                verify_stream(path, &attempt.stdout)?;
                verify_stream(path, &attempt.stderr)?;
                for artifact in &attempt.artifacts {
                    verify_stream(path, &artifact.stream)?;
                }
            }
        }
        // A run that failed before its plan was saved has nothing else to read.
        if path.join("snapshots/effective-plan.yaml").exists() {
            writer.load()?;
        }
        Ok(writer)
    }
    fn persist_status(&mut self) -> Result<()> {
        self.status.updated_at = Utc::now();
        self.yaml("status.yaml", &self.status)
    }
    fn yaml(&self, relative: &str, value: &impl Serialize) -> Result<()> {
        atomic(
            &self.path.join(relative),
            serde_yaml::to_string(value)
                .map_err(|error| error.to_string())?
                .as_bytes(),
        )
    }
    /// Save the changed part of a student's data.
    ///
    /// The runtime record is written first and decides what was saved. After an error the copy in
    /// memory is discarded, so the next step reads the files and finishes what is missing.
    ///
    /// # Parameters
    /// - `student`: complete runtime state to persist.
    /// - `change`: what is different from the state saved before.
    fn save_expedient(&mut self, student: Expedient, change: Change) -> Result<()> {
        self.load()?;
        let mut cache = self.cache.take().ok_or("the run is not loaded")?;
        let encoded = encode_id(&student.student_id);
        directory(&self.path.join(&encoded))?;
        atomic(
            &runtime_student_path(&self.path, &encoded),
            serde_yaml::to_string(&student)
                .map_err(|error| error.to_string())?
                .as_bytes(),
        )?;
        self.publish(&cache, &student, change)?;
        cache.students.insert(student.student_id.clone(), student);
        self.cache = Some(cache);
        Ok(())
    }

    /// Write the files that people read, made from a student's runtime record.
    ///
    /// # Parameters
    /// - `cache`: plans and roster of the run.
    /// - `student`: saved runtime state.
    /// - `change`: what is different. Other files are not read or written.
    fn publish(&self, cache: &RunCache, student: &Expedient, change: Change) -> Result<()> {
        if change == Change::Progress {
            return Ok(());
        }
        let student_directory = self.path.join(encode_id(&student.student_id));
        for (test, attempts) in &student.tests {
            if change == Change::Everything || change == Change::Test(test) {
                self.publish_test(cache, &student_directory, test, attempts)?;
            }
        }
        let summary = expedient_summary(&self.path, cache, student)?;
        refresh(
            &self.path.join(format!(
                "{}.yaml",
                student_expedient_filename(&student.student_id)
            )),
            serde_yaml::to_string(&summary)
                .map_err(|error| error.to_string())?
                .as_bytes(),
        )?;
        if change == Change::Evaluation
            && !student.evaluation.is_null()
            && let Some(active) = &cache.active
        {
            atomic(
                &evaluation_revision_student_path(
                    &self.path,
                    &active.revision_id,
                    &student.student_id,
                ),
                serde_yaml::to_string(&student.evaluation)
                    .map_err(|error| error.to_string())?
                    .as_bytes(),
            )?;
        }
        Ok(())
    }

    /// Write the output of the attempt that gives the result of a test and the list of all its attempts.
    fn publish_test(
        &self,
        cache: &RunCache,
        student_directory: &Path,
        test: &str,
        attempts: &[Attempt],
    ) -> Result<()> {
        let folder = student_directory.join(encode_id(test));
        directory(&folder)?;
        if let Some(latest) = crate::recovery::result_of(attempts) {
            let stdout = read_stream(&self.path, &latest.stdout)?;
            refresh(&folder.join("stdout"), &stdout)?;
            refresh(
                &folder.join("stderr"),
                &read_stream(&self.path, &latest.stderr)?,
            )?;
            let node = cache.plan["plan"]["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|node| node["id"] == test);
            if let Some(node) = node.filter(|node| has_filter(node)) {
                let selected = filtered_stdout(&String::from_utf8_lossy(&stdout), node);
                refresh(&folder.join(FILTERED_STDOUT), selected.as_bytes())?;
            }
        }
        let history = attempts
            .iter()
            .map(serde_json::to_string)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?
            .join("\n");
        refresh(&folder.join(format!("{test}.log")), history.as_bytes())
    }

    fn ack(&self) -> Acknowledgment {
        Acknowledgment {
            run_id: self.status.run_id.clone(),
            committed_attempts: self.status.committed_attempts,
        }
    }
}

#[cfg(test)]
pub(crate) fn test_reserve(project: &Path) -> Result<RunWriter> {
    RunWriter::reserve(project, Some("demo"), Utc::now())
}

/// Create a running run with one acquisition test, for tests of the local agent.
///
/// # Parameters
/// - `project`: folder that contains `instances/demo/deliveries/work.bin`.
/// - `student`: only student of the run, who delivered that file.
#[cfg(test)]
pub(crate) fn running_for_test(project: &Path, student: &str) -> RunWriter {
    let mut writer = test_reserve(project).unwrap();
    writer.transition(State::Validating, None, None).unwrap();
    let plan = serde_json::json!({"plan":{
        "group":"demo",
        "nodes":[{
            "id":"get","operation":"delivery/acquire",
            "parameters":{"delivery":{"delivery_id":"work"}},
            "settings":{"timeout_seconds":60}
        }],
        "sources":{"submissions":{"kind":"local","path":"deliveries"}},
        "settings":{"delivery":{"max_bytes":1u64 << 36,"max_files":1}},
        "evaluation":{}
    }});
    writer.yaml("snapshots/effective-plan.yaml", &plan).unwrap();
    writer
        .yaml(
            "snapshots/evaluation-plan.yaml",
            &crate::planning::evaluation_plan_snapshot(&plan).unwrap(),
        )
        .unwrap();
    directory(&writer.path.join(encode_id(student))).unwrap();
    writer
        .yaml(
            &format!("{}.yaml", encode_id(student)),
            &serde_json::json!({"student": {"student_id": student}}),
        )
        .unwrap();
    let mut expedient = Expedient::without_results(student);
    expedient.assignment = serde_yaml::to_value(serde_json::json!({"work":{
        "source":"submissions","source_directory":"deliveries","locator":"file:work.bin"
    }}))
    .unwrap();
    writer
        .yaml(&format!("{}/runtime.yaml", encode_id(student)), &expedient)
        .unwrap();
    writer.transition(State::Running, None, None).unwrap();
    writer
}

fn writer_lock(path: &Path) -> Result<File> {
    let file = io(OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path.join("runtime-writer.lock")))?;
    file.try_lock()
        .map_err(|error| format!("{}: writer already active: {error}", path.display()))?;
    Ok(file)
}
use std::os::unix::fs::OpenOptionsExt;
fn directory(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {
            io(fs::set_permissions(path, fs::Permissions::from_mode(0o700)))?;
            sync(path.parent().unwrap())?;
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::AlreadyExists
                && io(fs::symlink_metadata(path))?.is_dir() => {}
        Err(error) => return Err(format!("{}: {error}", path.display())),
    }
    Ok(())
}
fn sync(path: &Path) -> Result<()> {
    io(io(File::open(path))?.sync_all())
}
fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or("missing parent")?;
    let temporary = parent.join(format!(".partial-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = io(OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temporary))?;
        io(file.write_all(bytes))?;
        io(file.set_permissions(fs::Permissions::from_mode(0o400)))?;
        io(file.sync_all())?;
        io(fs::rename(&temporary, path))?;
        sync(parent)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
/// Write a file only if its content is different.
fn refresh(path: &Path, bytes: &[u8]) -> Result<()> {
    let same = fs::symlink_metadata(path)
        .is_ok_and(|saved| saved.is_file() && saved.len() == bytes.len() as u64)
        && fs::read(path).is_ok_and(|saved| saved == bytes);
    if same { Ok(()) } else { atomic(path, bytes) }
}
pub fn read_status(path: &Path) -> Result<Status> {
    let saved: serde_yaml::Value = read_yaml(&path.join("status.yaml"))?;
    require_supported_schema(
        saved["schema_version"].as_str().unwrap_or_default(),
        STATUS_SCHEMA,
        path,
    )?;
    let status: Status = serde_yaml::from_value(saved)
        .map_err(|error| format!("{}: {error}", path.join("status.yaml").display()))?;
    if path.file_name().and_then(|name| name.to_str()) != Some(&status.run_id) {
        return Err("the run folder does not have the name of its run ID".into());
    }
    Ok(status)
}
fn read_yaml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_yaml::from_reader(io(OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path))?)
    .map_err(|error| format!("{}: {error}", path.display()))
}
pub fn expedients(path: &Path) -> Result<Vec<Expedient>> {
    let active = active_evaluation_revision(path)?;
    expedients_at_revision(path, active.as_ref())
}

pub(crate) fn expedients_at_revision(
    path: &Path,
    active: Option<&ActiveEvaluationRevision>,
) -> Result<Vec<Expedient>> {
    let mut records = Vec::new();
    for entry in io(fs::read_dir(path))? {
        let entry = io(entry)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or("non-UTF-8 run filename")?;
        if name != "status.yaml" && name.ends_with(".yaml") && !name.starts_with('.') {
            let filename = name.strip_suffix(".yaml").unwrap();
            let summary: serde_yaml::Value = read_yaml(&entry.path())?;
            let Some(id) = summary["student"]["student_id"]
                .as_str()
                .or(summary["student_id"].as_str())
            else {
                continue;
            };
            if filename != student_expedient_filename(id) && filename != encode_id(id) {
                return Err(format!(
                    "expedient filename does not match student ID in {name}"
                ));
            }
            let record = read_expedient_revision(path, filename, active)?;
            if record.student_id != id {
                return Err("expedient identity mismatch".into());
            }
            records.push(record);
        }
    }
    records.sort_by(|a, b| a.student_id.cmp(&b.student_id));
    // Older runs can have two summaries pointing to the same runtime record.
    records.dedup_by(|a, b| a.student_id == b.student_id);
    Ok(records)
}
/// Verify the exact bytes used for evaluation, without following evidence symlinks.
pub fn read_stream(root: &Path, stream: &Stream) -> Result<Vec<u8>> {
    thot_core::run_files::read_verified(root, &stream.path, stream.bytes, &stream.sha256)
        .map_err(|error| format!("{}: {error}", stream.path))
}

fn verify_stream(root: &Path, stream: &Stream) -> Result<()> {
    thot_core::on_demand::validate_local_path(&stream.path, "stream path")?;
    let mut path = root.to_path_buf();
    for part in stream.path.split('/') {
        path.push(part);
        if io(fs::symlink_metadata(&path))?.is_symlink() {
            return Err("symlink in evidence path".into());
        }
    }
    let mut file = io(File::open(&path))?;
    let mut digest = Sha256::new();
    let bytes = io(std::io::copy(&mut file, &mut digest))?;
    if bytes != stream.bytes || format!("{:x}", digest.finalize()) != stream.sha256 {
        return Err(format!("{}: evidence digest mismatch", path.display()));
    }
    Ok(())
}

/// Verify output files against the frozen operation contract and assign durable run paths.
///
/// # Parameters
/// - `plan`: frozen plan of the run.
/// - `test`: workflow node whose native operation produced the files.
/// - `attempt_relative`: safe relative path of this attempt's evidence directory.
/// - `artifacts`: verified artifact bytes received from the guest agent.
fn validate_artifact_commits(
    plan: &serde_json::Value,
    test: &str,
    attempt_relative: &str,
    artifacts: &[ArtifactCommit],
    require_required: bool,
) -> Result<Vec<Artifact>> {
    let nodes = plan["plan"]["nodes"]
        .as_array()
        .ok_or("frozen plan has no workflow nodes")?;
    let node = nodes
        .iter()
        .find(|node| node["id"].as_str() == Some(test))
        .ok_or("artifact attempt is not in the frozen workflow")?;
    let operation = node["operation"]
        .as_str()
        .ok_or("artifact attempt operation is missing")?;
    let declaration = &plan["plan"]["operations"][operation];
    let standalone = !declaration["interface"].is_null();
    let specs: Vec<thot_core::native_test::OutputSpec> =
        if !declaration["standalone_outputs"].is_null() {
            let outputs = serde_json::from_value(declaration["standalone_outputs"].clone())
                .map_err(|error| format!("invalid frozen artifact declarations: {error}"))?;
            thot_core::native_test::standalone_transfer_specs(&outputs)?
        } else if declaration["output_specs"].is_null() {
            Vec::new()
        } else {
            serde_json::from_value(declaration["output_specs"].clone())
                .map_err(|error| format!("invalid frozen artifact declarations: {error}"))?
        };
    if (!specs.is_empty() && thot_core::native_test::validate_output_specs(&specs).is_err())
        || (specs.is_empty() && !artifacts.is_empty())
    {
        return Err("artifacts do not match the frozen operation contract".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut committed = Vec::new();
    for artifact in artifacts {
        let spec = specs
            .iter()
            .find(|spec| spec.role == artifact.role && spec.path == artifact.source_path)
            .ok_or("guest returned an undeclared artifact")?;
        if (!standalone && artifact.bytes.is_empty())
            || artifact.bytes.len() as u64 > spec.max_bytes
            || !seen.insert(artifact.role.as_str())
        {
            return Err("guest artifact is empty, oversized, or duplicated".into());
        }
        let test_relative = attempt_relative
            .rsplit_once("/attempt-")
            .map(|(directory, _)| directory)
            .ok_or("artifact attempt path is invalid")?;
        let extension = Path::new(&spec.path)
            .extension()
            .and_then(|value| value.to_str())
            .filter(|value| {
                !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
            });
        let filename = match extension {
            Some(extension) => format!(
                "{}.attempt-{}.{}",
                encode_id(&artifact.role),
                attempt_relative
                    .rsplit_once("attempt-")
                    .map(|(_, number)| number)
                    .unwrap_or("1"),
                extension
            ),
            None => format!(
                "{}.attempt-{}",
                encode_id(&artifact.role),
                attempt_relative
                    .rsplit_once("attempt-")
                    .map(|(_, number)| number)
                    .unwrap_or("1")
            ),
        };
        let relative = format!("{test_relative}/{filename}");
        thot_core::on_demand::validate_local_path(&relative, "artifact path")?;
        let stream = Stream {
            path: relative,
            bytes: artifact.bytes.len() as u64,
            truncated: false,
            sha256: format!("{:x}", Sha256::digest(&artifact.bytes)),
        };
        committed.push(Artifact {
            role: artifact.role.clone(),
            source_path: artifact.source_path.clone(),
            stream,
        });
    }
    if require_required
        && specs
            .iter()
            .any(|spec| spec.required && !seen.contains(spec.role.as_str()))
    {
        return Err("guest omitted a required artifact".into());
    }
    Ok(committed)
}
pub fn select(project: &Path, id: Option<&str>) -> Result<PathBuf> {
    let runs = project.join("runs");
    if let Some(id) = id {
        if !valid_run_id(id) {
            return Err("invalid run ID".into());
        }
        let path = runs.join(id);
        read_status(&path)?;
        return Ok(path);
    }
    let mut paths = Vec::new();
    for entry in io(fs::read_dir(&runs))? {
        let entry = io(entry)?;
        if entry.file_name().to_str().is_some_and(valid_run_id)
            && entry.path().join("status.yaml").is_file()
        {
            paths.push(entry.path());
        }
    }
    paths.sort_by_key(|path| {
        let name = path.file_name().unwrap().to_str().unwrap();
        (
            name[..23].to_owned(),
            name.get(24..).and_then(|suffix| suffix.parse::<u64>().ok()),
        )
    });
    paths.pop().ok_or("no persisted run found".into())
}
pub fn preflight(path: &Path, volatile: bool) -> Result<()> {
    let result = (|| {
        let canonical = io(path.canonicalize())?;
        let mounts = io(fs::read_to_string("/proc/self/mountinfo"))?;
        let mut selected = None;
        for line in mounts.lines() {
            let Some((fields, filesystem)) = line.split_once(" - ") else {
                continue;
            };
            let fields: Vec<_> = fields.split_whitespace().collect();
            if fields.len() < 6 {
                continue;
            }
            let mount = PathBuf::from(
                fields[4]
                    .replace("\\040", " ")
                    .replace("\\011", "\t")
                    .replace("\\134", "\\"),
            );
            if canonical.starts_with(&mount)
                && selected
                    .as_ref()
                    .is_none_or(|(old, _, _): &(PathBuf, String, String)| {
                        mount.components().count() > old.components().count()
                    })
            {
                selected = Some((
                    mount,
                    filesystem
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                    fields[2].to_owned(),
                ));
            }
        }
        let (_, filesystem, device) = selected.ok_or("cannot identify mount")?;
        if !matches!(
            filesystem.as_str(),
            "ext4" | "ext3" | "xfs" | "btrfs" | "zfs"
        ) && !(volatile && filesystem == "tmpfs")
        {
            return Err(format!("unsupported filesystem {filesystem}"));
        }
        let block = PathBuf::from("/sys/dev/block").join(device);
        if block.exists() {
            let actual = io(block.canonicalize())?;
            for ancestor in actual.ancestors() {
                let removable = ancestor.join("removable");
                if removable.is_file() && io(fs::read_to_string(removable))?.trim() == "1" {
                    return Err("removable storage".into());
                }
            }
        }
        let probe = canonical.join(format!(".thot-storage-probe-{}", uuid::Uuid::new_v4()));
        directory(&probe)?;
        let result = (|| {
            let first = writer_lock(&probe)?;
            let second = io(OpenOptions::new()
                .read(true)
                .write(true)
                .open(probe.join("runtime-writer.lock")))?;
            if second.try_lock().is_ok() {
                return Err("advisory locks are ineffective".into());
            }
            atomic(&probe.join("data"), b"durability probe")?;
            let mut actual = Vec::new();
            io(io(File::open(probe.join("data")))?.read_to_end(&mut actual))?;
            if actual != b"durability probe" {
                return Err("atomic publication verification failed".into());
            }
            drop(first);
            Ok(())
        })();
        io(fs::remove_dir_all(&probe))?;
        sync(&canonical)?;
        result
    })();
    result.map_err(|error: String| format!("{}: {error}; move active run storage to supported local storage with locking, atomic rename and fsync",path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_evaluation_results_contain_only_numeric_values() {
        let definition = serde_yaml::from_str::<serde_yaml::Value>(
            "checks: {c: {tests: [t]}}\nmarks: {m: {tests: [t]}}\nrubrics: {r: {criteria: []}}\ngrades: {g: {rubrics: []}}",
        )
        .unwrap();
        let evaluation = serde_yaml::from_str::<serde_yaml::Value>(
            "checks: {c: {state: resolved, value: 1.0, reasons: [], evidence: [private]}}\nmarks: {m: {state: pending, value: null, reasons: [missing], evidence: []}}\nrubrics: {r: {state: resolved, value: 6.5, scale: 8, reasons: [], evidence: []}}\ngrades: {g: {state: resolved, value: 9.0, scale: 10, reasons: [], evidence: []}}",
        )
        .unwrap();

        for (section, operation) in [
            ("checks", "exit_code"),
            ("marks", ""),
            ("rubrics", "weighted_sum"),
            ("grades", "weighted_avg"),
        ] {
            let summary = evaluation_section_summary(section, operation, &definition, &evaluation);
            assert!(summary[0]["result"].is_number() || summary[0]["result"].is_null());
            assert!(summary[0]["result"]["state"].is_null());
            assert!(summary[0]["result"]["evidence"].is_null());
        }
        assert_eq!(
            evaluation_section_summary("checks", "exit_code", &definition, &evaluation)[0]["result"],
            1.0
        );
        assert!(
            evaluation_section_summary("marks", "", &definition, &evaluation)[0]["result"]
                .is_null()
        );
    }

    #[test]
    fn expedients_loads_summaries_named_with_plain_student_ids() {
        let fixture = Fixture::new();
        let writer = fixture.writer();
        let student = Expedient {
            nodes: BTreeMap::new(),
            schema_version: "thot.expedient/v2".into(),
            student_id: "s01".into(),
            name: "Student".into(),
            email: None,
            assignment: serde_yaml::Value::Null,
            availability: BTreeMap::new(),
            tests: BTreeMap::new(),
            evaluation: serde_yaml::Value::Null,
        };
        writer
            .yaml(
                "s01.yaml",
                &serde_json::json!({"student": {"student_id": "s01"}}),
            )
            .unwrap();
        directory(&writer.path().join("id-s01")).unwrap();
        writer.yaml("id-s01/runtime.yaml", &student).unwrap();

        let records = expedients(writer.path()).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].student_id, "s01");
    }

    /// Confirms summary filters leave the stored raw output independent from its view.
    #[test]
    fn stdout_filters_select_json_fields_and_matching_lines() {
        assert_eq!(
            filtered_stdout(
                "{\"status\":\"ok\",\"count\":3}",
                &serde_yaml::from_str("filter_jsonpath: $.count").unwrap()
            ),
            "3"
        );
        assert_eq!(
            filtered_stdout(
                "skip\nkeep this\nskip too",
                &serde_yaml::from_str("filter_grep: keep").unwrap()
            ),
            "keep this"
        );
    }

    /// Confirms only infrastructure outcomes retain a null exit code.
    #[test]
    fn every_non_infrastructure_outcome_has_a_nonzero_exit_code() {
        assert_eq!(reported_exit_code("completed", Some(0)), Some(0));
        assert_eq!(reported_exit_code("completed", None), Some(0));
        assert_eq!(reported_exit_code("timed_out", None), Some(124));
        assert_eq!(reported_exit_code("cancelled", None), Some(130));
        assert_eq!(reported_exit_code("platform_error", None), None);
    }

    /// Ensure canonical planner source kinds reach the matching acquisition branch.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn canonical_drive_source_uses_drive_acquisition_dispatch() {
        assert_eq!(
            acquisition_source_kind(&serde_json::json!({"kind": "drive"})).unwrap(),
            "gdrive"
        );
        assert_eq!(
            acquisition_source_kind(&serde_json::json!({"kind": "gdrive"})).unwrap(),
            "gdrive"
        );
        assert_eq!(
            acquisition_source_kind(&serde_json::json!({"kind": "local"})).unwrap(),
            "local"
        );
        assert!(acquisition_source_kind(&serde_json::json!({"kind": "unknown"})).is_err());
    }

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("thot-store-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn writer(&self) -> RunWriter {
            RunWriter::reserve(&self.0, Some("demo"), Utc::now()).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn commit() -> AttemptCommit {
        let now = DateTime::parse_from_rfc3339("2026-12-12T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        AttemptCommit {
            student: "../status/ñ".into(),
            test: "divide".into(),
            number: 1,
            prerequisites: vec![],
            started_at: now,
            finished_at: now,
            outcome: "completed".into(),
            reason_code: None,
            exit_code: Some(99),
            standalone: false,
            signal: None,
            process_diagnostic: None,
            runner_exit_code: None,
            runner_signal: None,
            child_result: None,
            stdout: vec![0, 255, 1],
            stderr: b"Division by 0\n".to_vec(),
            stdout_truncated: true,
            stderr_truncated: false,
            artifacts: vec![],
            evaluation: serde_yaml::Value::Null,
        }
    }
    fn running(writer: &mut RunWriter) {
        writer.transition(State::Validating, None, None).unwrap();
        let plan = serde_json::json!({"plan":{"nodes":[{"id":"divide","operation":"bash/run"},{"id":"independent","operation":"bash/run"}],"evaluation":{}}});
        writer.yaml("snapshots/effective-plan.yaml", &plan).unwrap();
        writer
            .yaml(
                "snapshots/evaluation-plan.yaml",
                &crate::planning::evaluation_plan_snapshot(&plan).unwrap(),
            )
            .unwrap();
        writer
            .yaml("snapshots/definition.yaml", &serde_json::json!({}))
            .unwrap();
        let encoded = encode_id(&commit().student);
        directory(&writer.path().join(&encoded)).unwrap();
        writer
            .yaml(
                &format!("{encoded}.yaml"),
                &serde_json::json!({"student": {"student_id": commit().student}}),
            )
            .unwrap();
        writer
            .yaml(
                &format!("{encoded}/runtime.yaml"),
                &Expedient {
                    nodes: BTreeMap::new(),
                    schema_version: "thot.expedient/v1".into(),
                    student_id: commit().student,
                    name: String::new(),
                    email: None,
                    assignment: serde_yaml::Value::Null,
                    availability: BTreeMap::new(),
                    tests: BTreeMap::new(),
                    evaluation: serde_yaml::Value::Null,
                },
            )
            .unwrap();
        writer.transition(State::Running, None, None).unwrap();
    }
    #[test]
    fn attempts_update_the_plain_summary_and_count_each_student_once() {
        let fixture = Fixture::new();
        let mut writer = fixture.writer();
        running(&mut writer);
        let mut attempt = commit();
        attempt.student = "s01".into();
        let mut record = read_expedient(writer.path(), &encode_id(&commit().student)).unwrap();
        record.student_id = attempt.student.clone();
        writer.save_expedient(record, Change::Everything).unwrap();
        writer.commit_attempt(attempt).unwrap();
        let summary: serde_yaml::Value = read_yaml(&writer.path().join("s01.yaml")).unwrap();
        assert_eq!(summary["tests"][0]["id"], "divide");
        assert!(!writer.path().join("id-s01.yaml").exists());
        writer.yaml("id-s01.yaml", &summary).unwrap();
        writer.cache = None;
        writer.load().unwrap();
        assert_eq!(writer.status.committed_attempts, 1);
    }

    /// Freeze a run with several students and one test, ready to save results.
    fn class(fixture: &Fixture, students: usize, nodes: usize) -> RunWriter {
        let mut writer = fixture.writer();
        writer.transition(State::Validating, None, None).unwrap();
        let students = (0..students)
            .map(|index| serde_json::json!({"student_id":format!("s{index}"), "assignments":{}}))
            .collect::<Vec<_>>();
        let nodes = (0..nodes)
            .map(|index| serde_json::json!({"id":format!("t{index}"), "operation":"bash/run"}))
            .collect::<Vec<_>>();
        let plan = serde_json::json!({"plan":{"students":students, "nodes":nodes}});
        writer
            .freeze_value(serde_yaml::to_value(plan).unwrap())
            .unwrap();
        writer.transition(State::Running, None, None).unwrap();
        writer
    }
    fn result_of(student: &str, test: &str) -> AttemptCommit {
        AttemptCommit {
            student: student.into(),
            test: test.into(),
            ..commit()
        }
    }

    #[test]
    fn interrupted_save_is_recovered_with_the_correct_count() {
        let fixture = Fixture::new();
        let mut writer = class(&fixture, 2, 2);
        let run = writer.path().to_owned();
        writer.commit_attempt(result_of("s0", "t0")).unwrap();
        let status = fs::read(run.join("status.yaml")).unwrap();
        let summary = fs::read(run.join("s0.yaml")).unwrap();
        writer.commit_attempt(result_of("s0", "t1")).unwrap();
        let complete = fs::read(run.join("s0.yaml")).unwrap();
        drop(writer);
        // The process stopped just after the runtime record of the student was saved.
        atomic(&run.join("status.yaml"), &status).unwrap();
        atomic(&run.join("s0.yaml"), &summary).unwrap();
        for file in ["stdout", "stderr", "t1.log"] {
            fs::remove_file(run.join("id-s0/id-t1").join(file)).unwrap();
        }

        let mut writer = RunWriter::reopen_for_test(&run).unwrap();
        assert_eq!(writer.status.committed_attempts, 2);
        assert_eq!(read_status(&run).unwrap().committed_attempts, 2);
        assert_eq!(fs::read(run.join("s0.yaml")).unwrap(), complete);
        assert_eq!(
            fs::read(run.join("id-s0/id-t1/stdout")).unwrap(),
            commit().stdout
        );
        assert!(run.join("id-s0/id-t1/t1.log").is_file());
        writer.commit_attempt(result_of("s0", "t1")).unwrap();
        assert_eq!(writer.status.committed_attempts, 2);
        writer.commit_attempt(result_of("s1", "t0")).unwrap();
        assert_eq!(writer.status.committed_attempts, 3);
    }

    #[test]
    fn failed_save_is_completed_when_it_is_sent_again() {
        let fixture = Fixture::new();
        let mut writer = class(&fixture, 1, 1);
        // A folder in the place of the student file makes the save fail half way.
        let summary = writer.path().join("s0.yaml");
        let saved = fs::read(&summary).unwrap();
        fs::remove_file(&summary).unwrap();
        fs::create_dir(&summary).unwrap();
        fs::write(summary.join("blocker"), b"").unwrap();
        assert!(writer.commit_attempt(result_of("s0", "t0")).is_err());

        fs::remove_dir_all(&summary).unwrap();
        atomic(&summary, &saved).unwrap();
        writer.commit_attempt(result_of("s0", "t0")).unwrap();
        assert_eq!(writer.status.committed_attempts, 1);
        let shown: serde_yaml::Value = read_yaml(&summary).unwrap();
        assert_eq!(shown["tests"][0]["id"], "t0");
    }

    #[test]
    fn saving_a_result_does_not_read_or_write_other_results() {
        let fixture = Fixture::new();
        let mut writer = class(&fixture, 2, 2);
        writer.commit_attempt(result_of("s0", "t0")).unwrap();
        // Any use of these files would now fail or restore them.
        let other = writer.path().join("id-s1/runtime.yaml");
        fs::remove_file(&other).unwrap();
        fs::remove_dir_all(writer.path().join("id-s0/id-t0")).unwrap();
        writer.commit_attempt(result_of("s0", "t1")).unwrap();
        assert_eq!(writer.status.committed_attempts, 2);
        assert!(!other.exists());
        assert!(!writer.path().join("id-s0/id-t0").exists());
    }

    /// Measure how long one result takes to save. Run it in release mode with `--nocapture`.
    #[test]
    #[ignore = "measurement"]
    fn time_to_save_a_result_does_not_grow_with_the_class() {
        for students in [10, 100, 300] {
            let fixture = Fixture::new();
            let mut writer = class(&fixture, students, 15);
            let start = std::time::Instant::now();
            for student in 0..students {
                for test in 0..15 {
                    let (student, test) = (format!("s{student}"), format!("t{test}"));
                    let progress = NodeProgress {
                        started_at: Some(Utc::now()),
                        attempt: 1,
                        eligible: true,
                        reason: None,
                    };
                    writer.node(&student, &test, progress).unwrap();
                    writer
                        .commit_attempt(AttemptCommit {
                            stdout: vec![b'x'; 4096],
                            ..result_of(&student, &test)
                        })
                        .unwrap();
                }
            }
            let total = start.elapsed();
            println!(
                "{students} students: {total:.1?} in total, {:.2?} per result",
                total / (students as u32 * 15)
            );
        }
    }

    fn request<'a>(
        student: &'a str,
        delivery: &'a str,
        source: &'a str,
        attempt: u32,
        timeout_ms: u64,
    ) -> AcquireRequest<'a> {
        AcquireRequest {
            student,
            test: "acquire-script",
            delivery,
            source,
            attempt,
            timeout_ms,
            cancel: Arc::default(),
        }
    }

    /// Verify that a lost release acknowledgment is replayed without touching the original.
    #[test]
    fn acquisition_matches_active_frozen_identity_and_replays_retained_bytes() {
        let fixture = Fixture::new();
        let mut writer = fixture.writer();
        running(&mut writer);
        fs::create_dir_all(fixture.0.join("instances/demo/deliveries/nested path")).unwrap();
        let original = fixture
            .0
            .join("instances/demo/deliveries/nested path/script.sh");
        fs::write(&original, b"first").unwrap();
        writer.yaml("snapshots/effective-plan.yaml",&serde_json::json!({"plan":{
            "group":"demo","nodes":[{"id":"acquire-script","operation":"delivery/acquire","parameters":{"delivery":{"delivery_id":"script"}},"settings":{"timeout_seconds":2}},{"id":"release-script","operation":"delivery/release","parameters":{"delivery":{"delivery_id":"script"}},"settings":{"timeout_seconds":2}}],
            "sources":{"submissions":{"kind":"local","path":"deliveries"}},
            "settings":{"delivery":{"max_bytes":100,"max_files":1}}
        }})).unwrap();
        let student = commit().student;
        let name = format!("{}/runtime.yaml", encode_id(&student));
        let mut expedient = read_expedient(&writer.path, &encode_id(&student)).unwrap();
        expedient.assignment=serde_yaml::to_value(serde_json::json!({"script":{"source":"submissions","source_directory":"deliveries","locator":"file:nested path/script.sh"}})).unwrap();
        writer.yaml(&name, &expedient).unwrap();
        assert!(
            writer
                .acquire(&request(&student, "script", "submissions", 1, 1000))
                .is_err()
        );
        writer
            .node(
                &student,
                "acquire-script",
                NodeProgress {
                    started_at: None,
                    attempt: 1,
                    eligible: true,
                    reason: None,
                },
            )
            .unwrap();
        for (delivery, source, attempt) in [
            ("other", "submissions", 1),
            ("script", "wrong", 1),
            ("script", "submissions", 2),
        ] {
            assert!(
                writer
                    .acquire(&request(&student, delivery, source, attempt, 1000))
                    .is_err()
            );
        }
        assert!(
            writer
                .acquire(&request(&student, "script", "submissions", 1, 3000))
                .is_err()
        );
        let result = writer
            .acquire(&request(&student, "script", "submissions", 1, 1000))
            .unwrap();
        assert_eq!(result["available"], true);
        fs::write(original, b"replacement").unwrap();
        assert_eq!(
            writer
                .acquire(&request(&student, "script", "submissions", 1, 1000))
                .unwrap(),
            result
        );
        assert_eq!(
            fs::read(result["path"].as_str().unwrap()).unwrap(),
            b"first"
        );
        writer
            .node(
                &student,
                "release-script",
                NodeProgress {
                    started_at: None,
                    attempt: 1,
                    eligible: true,
                    reason: None,
                },
            )
            .unwrap();
        writer
            .release(&student, "release-script", "script", 1, 1)
            .unwrap();
        assert!(!Path::new(result["path"].as_str().unwrap()).exists());
        let expedient = read_expedient(&writer.path, &encode_id(&student)).unwrap();
        assert!(expedient.availability["script"].released);

        // Model a crash after the staging copy was unlinked but before the
        // final release receipt was acknowledged in the expedient.
        let mut interrupted = read_expedient(&writer.path, &encode_id(&student)).unwrap();
        interrupted.availability.get_mut("script").unwrap().released = false;
        interrupted
            .availability
            .get_mut("script")
            .unwrap()
            .release_error = Some("release_pending".into());
        writer.yaml(&name, &interrupted).unwrap();
        writer.cache = None;
        writer
            .release(&student, "release-script", "script", 1, 1)
            .unwrap();
        let replayed = read_expedient(&writer.path, &encode_id(&student)).unwrap();
        assert!(replayed.availability["script"].released);
        assert_eq!(replayed.availability["script"].release_error, None);

        writer
            .release(&student, "release-script", "script", 1, 1)
            .unwrap();
        assert_eq!(
            fs::read(
                fixture
                    .0
                    .join("instances/demo/deliveries/nested path/script.sh")
            )
            .unwrap(),
            b"replacement"
        );
    }
    #[test]
    fn identifiers_round_trip_and_cannot_collide_with_run_metadata() {
        for id in [
            "status",
            "runtime",
            "..",
            "/",
            "%2F",
            "ñ/学生",
            "a.yaml",
            ".partial-1",
        ] {
            let safe = encode_id(id);
            assert_eq!(decode_id(&safe).unwrap(), id);
            assert!(!safe.contains(['/', '.']));
        }
    }
    #[test]
    fn colliding_run_names_are_reserved_exclusively() {
        let fixture = Fixture::new();
        let now = Utc::now();
        let first = RunWriter::reserve(&fixture.0, None, now).unwrap();
        let second = RunWriter::reserve(&fixture.0, None, now).unwrap();
        assert_ne!(first.path(), second.path());
        assert!(second.status.run_id.ends_with("_0"));
        assert!(writer_lock(first.path()).is_err());
        let mut last = second.status.run_id.clone();
        for _ in 0..11 {
            last = RunWriter::reserve(&fixture.0, None, now)
                .unwrap()
                .status
                .run_id
                .clone();
        }
        assert_eq!(
            select(&fixture.0, None)
                .unwrap()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap(),
            last
        );
    }
    #[test]
    fn commits_are_durable_idempotent_and_preserve_raw_bytes() {
        let fixture = Fixture::new();
        let mut writer = fixture.writer();
        running(&mut writer);
        writer.commit_attempt(commit()).unwrap();
        writer.commit_attempt(commit()).unwrap();
        assert_eq!(writer.status.committed_attempts, 1);
        let summary_path = writer.path.join(format!(
            "{}.yaml",
            student_expedient_filename(&commit().student)
        ));
        let summary: serde_yaml::Value = read_yaml(&summary_path).unwrap();
        let keys = summary
            .as_mapping()
            .unwrap()
            .keys()
            .filter_map(serde_yaml::Value::as_str)
            .collect::<Vec<_>>();
        assert_eq!(keys, ["student", "deliveries", "tests", "evaluation"]);
        assert!(summary.get("nodes").is_none());
        assert!(summary.get("availability").is_none());
        assert_eq!(
            summary["evaluation"]
                .as_mapping()
                .unwrap()
                .keys()
                .filter_map(serde_yaml::Value::as_str)
                .collect::<Vec<_>>(),
            ["checks", "marks", "rubrics", "grades"]
        );
        assert_eq!(summary["tests"][0]["id"], "divide");
        assert_eq!(
            summary["tests"][0]
                .as_mapping()
                .unwrap()
                .keys()
                .filter_map(serde_yaml::Value::as_str)
                .collect::<Vec<_>>(),
            [
                "id",
                "outcome",
                "diagnosis",
                "output_cut",
                "exit_code",
                "stdout",
                "stderr",
                "artifacts"
            ]
        );
        assert_eq!(
            summary["tests"][0]["stdout"],
            "id-%2E%2E%2Fstatus%2F%C3%B1/id-divide/stdout"
        );
        let student_directory = writer.path().join(encode_id(&commit().student));
        let test_directory = student_directory.join(encode_id(&commit().test));
        assert_eq!(
            fs::read(test_directory.join("stdout")).unwrap(),
            commit().stdout
        );
        assert_eq!(
            fs::read(test_directory.join("stderr")).unwrap(),
            commit().stderr
        );
        assert!(test_directory.join("divide.log").is_file());
        let mut student = expedients(writer.path()).unwrap().remove(0);
        student.evaluation = serde_yaml::Value::String("x".repeat(5 * 1024 * 1024));
        writer.save_expedient(student, Change::Evaluation).unwrap();
        let records = expedients(writer.path()).unwrap();
        let attempt = &records[0].tests["divide"][0];
        assert_eq!(
            fs::read(writer.path().join(&attempt.stdout.path)).unwrap(),
            vec![0, 255, 1]
        );
        assert_eq!(
            fs::metadata(writer.path().join(&attempt.stdout.path))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o400
        );
        let mut changed = commit();
        changed.exit_code = Some(0);
        assert!(writer.commit_attempt(changed).is_err());
        let mut other = commit();
        other.test = "independent".into();
        writer.commit_attempt(other).unwrap();
        assert_eq!(writer.status.committed_attempts, 2);
    }
    /// Verify that declared native outputs are persisted and replay-verified with an attempt.
    #[test]
    fn declared_artifacts_are_durable_and_undeclared_outputs_are_rejected() {
        let fixture = Fixture::new();
        let mut writer = fixture.writer();
        writer.transition(State::Validating, None, None).unwrap();
        writer
            .freeze_value(
                serde_yaml::to_value(serde_json::json!({
                    "plan": {
                    "students": [{"student_id":"../status/ñ", "assignments":{}}],
                        "nodes": [{"id":"capture", "operation":"libvirt/boot_capture"}],
                        "operations": {"libvirt/boot_capture": {"output_specs": [{
                            "role":"capture_diagnostics", "path":"capture-diagnostics.json",
                            "required":true, "max_bytes":1024
                        }]}}
                    }
                }))
                .unwrap(),
            )
            .unwrap();
        writer.transition(State::Running, None, None).unwrap();
        let mut attempt = commit();
        attempt.test = "capture".into();
        attempt.artifacts = vec![ArtifactCommit {
            role: "capture_diagnostics".into(),
            source_path: "capture-diagnostics.json".into(),
            bytes: br#"{"attempt":1}"#.to_vec(),
        }];
        writer.commit_attempt(attempt.clone()).unwrap();
        let recorded = expedients(writer.path()).unwrap().remove(0);
        let artifact = &recorded.tests["capture"][0].artifacts[0];
        assert_eq!(artifact.role, "capture_diagnostics");
        assert_eq!(
            read_stream(writer.path(), &artifact.stream).unwrap(),
            attempt.artifacts[0].bytes
        );
        assert!(
            artifact
                .stream
                .path
                .ends_with("capture_diagnostics.attempt-1.json")
        );
        assert!(!artifact.stream.path.contains("/artifacts/"));
        let public: serde_yaml::Value = read_yaml(
            &writer
                .path()
                .join(format!("{}.yaml", encode_id("../status/ñ"))),
        )
        .unwrap();
        assert_eq!(
            public["tests"][0]["artifacts"][0],
            format!(
                "{}/id-capture/id-capture_diagnostics.attempt-1.json",
                encode_id("../status/ñ")
            )
        );

        writer.commit_attempt(attempt).unwrap();
        let student = encode_id("../status/ñ");
        let attempt_dir = writer
            .path()
            .join(&student)
            .join(encode_id("capture"))
            .join("attempt-2");
        directory(&attempt_dir).unwrap();
        atomic(
            &writer
                .path()
                .join(&student)
                .join(encode_id("capture"))
                .join("capture_diagnostics.attempt-2.json"),
            b"partial publication",
        )
        .unwrap();
        assert_eq!(
            expedients(writer.path()).unwrap()[0].tests["capture"].len(),
            1
        );

        let mut replay = commit();
        replay.test = "capture".into();
        replay.number = 2;
        replay.artifacts = vec![ArtifactCommit {
            role: "capture_diagnostics".into(),
            source_path: "capture-diagnostics.json".into(),
            bytes: br#"{"attempt":2}"#.to_vec(),
        }];
        writer.commit_attempt(replay.clone()).unwrap();
        writer.commit_attempt(replay).unwrap();
        let attempts = expedients(writer.path()).unwrap();
        assert_eq!(attempts[0].tests["capture"].len(), 2);
        assert_eq!(
            read_stream(
                writer.path(),
                &attempts[0].tests["capture"][1].artifacts[0].stream
            )
            .unwrap(),
            br#"{"attempt":2}"#
        );

        let mut undeclared = commit();
        undeclared.test = "capture".into();
        undeclared.number = 3;
        undeclared.artifacts = vec![ArtifactCommit {
            role: "other".into(),
            source_path: "other.bin".into(),
            bytes: b"data".to_vec(),
        }];
        assert!(writer.commit_attempt(undeclared).is_err());
    }
    #[test]
    fn orphan_streams_are_ignored_and_progress_can_be_reconciled() {
        let fixture = Fixture::new();
        let mut writer = fixture.writer();
        running(&mut writer);
        let directory_path = writer.path.join(encode_id(&commit().student));
        directory(&directory_path).unwrap();
        atomic(&directory_path.join(".partial-orphan"), b"interrupted").unwrap();
        let test_path = directory_path.join(encode_id("divide"));
        directory(&test_path).unwrap();
        let orphan_attempt = test_path.join("attempt-1");
        directory(&orphan_attempt).unwrap();
        atomic(&orphan_attempt.join("stdout"), b"interrupted before stderr").unwrap();
        assert!(expedients(writer.path()).unwrap()[0].tests.is_empty());
        writer.commit_attempt(commit()).unwrap();
        // Simulate process loss after expedient publication and before status publication.
        writer.status.committed_attempts = 0;
        writer.persist_status().unwrap();
        writer.cache = None;
        writer.load().unwrap();
        assert_eq!(read_status(writer.path()).unwrap().committed_attempts, 1);
        let record = &expedients(writer.path()).unwrap()[0].tests["divide"][0];
        fs::remove_file(writer.path.join(&record.stderr.path)).unwrap();
        assert!(verify_stream(writer.path(), &record.stderr).is_err());
    }
    #[test]
    fn unsupported_mounts_are_inspectable_but_cannot_execute() {
        assert!(
            preflight(Path::new("/proc"), false)
                .unwrap_err()
                .contains("move active run storage")
        );
    }
    #[test]
    fn guest_intents_are_confined_and_lifecycle_acknowledgments_are_durable() {
        use thot_core::{on_demand::RelativePath, sandbox_contracts::provider::OwnedResource};
        let fixture = Fixture::new();
        let mut writer = fixture.writer();
        running(&mut writer);
        let uuid = uuid::Uuid::new_v4().to_string();
        let key = "a".repeat(64);
        let saved = |path: String| RelativePath::try_from(path).unwrap();
        let mut resource = OwnedResource {
            run_id: writer.status.run_id.clone(),
            project_id: "project-test".into(),
            platform_id: "platform-test".into(),
            provider: Some(thot_core::sandbox_contracts::ProviderKind::KvmAlpine),
            share_identity: None,
            student_id: commit().student,
            domain: format!("thot-{uuid}"),
            uuid: uuid.clone(),
            overlay: saved(format!("runtime/overlays/{uuid}/disk.qcow2")),
            baseline: saved(format!("alpine/{key}/baseline.qcow2")),
            cache_key: key.clone(),
            cache_lease: saved(format!("alpine/leases/{key}/{uuid}.json")),
            seed: saved(format!("runtime/overlays/{uuid}/seed.iso")),
            state: "intent".into(),
        };
        writer.record_resource(&resource).unwrap();
        resource.state = "active".into();
        writer.record_resource(&resource).unwrap();
        resource.state = "removed".into();
        assert!(writer.record_resource(&resource).is_err());
        resource.state = "destroying".into();
        writer.record_resource(&resource).unwrap();
        resource.state = "removed".into();
        writer.record_resource(&resource).unwrap();
        let manifest: serde_json::Value =
            read_yaml(&writer.path.join("runtime/ownership.yaml")).unwrap();
        assert_eq!(manifest["resources"][0]["state"], "removed");
        resource.overlay = saved("unowned.qcow2".into());
        assert!(writer.record_resource(&resource).is_err());
    }

    /// Keep Debian resource baselines and leases confined to the Debian provider cache.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn debian_guest_intents_use_the_debian_cache_namespace() {
        use thot_core::{on_demand::RelativePath, sandbox_contracts::provider::OwnedResource};
        let fixture = Fixture::new();
        let mut writer = fixture.writer();
        running(&mut writer);
        let uuid = uuid::Uuid::new_v4().to_string();
        let key = "b".repeat(64);
        let saved = |path: String| RelativePath::try_from(path).unwrap();
        let resource = OwnedResource {
            run_id: writer.status.run_id.clone(),
            project_id: "project-test".into(),
            platform_id: "debian-platform".into(),
            provider: Some(thot_core::sandbox_contracts::ProviderKind::KvmDebian),
            share_identity: None,
            student_id: commit().student,
            domain: format!("thot-{uuid}"),
            uuid: uuid.clone(),
            overlay: saved(format!("runtime/overlays/{uuid}/disk.qcow2")),
            baseline: saved(format!("debian/{key}/baseline.qcow2")),
            cache_key: key.clone(),
            cache_lease: saved(format!("debian/leases/{key}/{uuid}.json")),
            seed: saved(format!("runtime/overlays/{uuid}/seed.iso")),
            state: "intent".into(),
        };

        writer.record_resource(&resource).unwrap();
        let mut wrong_cache = resource;
        wrong_cache.baseline = saved(format!("alpine/{key}/baseline.qcow2"));
        assert!(writer.record_resource(&wrong_cache).is_err());
    }
}
