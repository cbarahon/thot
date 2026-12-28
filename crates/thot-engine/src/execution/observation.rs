//! What a test leaves: its result while it is executed, and as later tests read it.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    time::Instant,
};

use chrono::{DateTime, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thot_core::{
    native_test::{
        ChildResult, RESERVED_EXIT_CODES, TEST_CRASH_EXIT_CODE, standalone_exit_meaning,
    },
    run_files::ReasonCode,
    sandbox_contracts::provider::Guest,
    sandbox_protocol::*,
};

use super::{Result, StepResult, scheduler::Step, session::wait_until};
use crate::{
    grading::saved_text,
    sandbox_repository::on_demand::{
        ArtifactCommit, AttemptCommit, Expedient, Stream, saved_requirements,
    },
};

/// What the earlier tests of a student left for the next ones.
#[derive(Default)]
pub(super) struct Evidence {
    /// Answer of the download of each delivery, with its copy on this computer.
    pub(super) available: BTreeMap<String, Value>,
    /// Result of each test, in the form that `from_result` selects.
    pub(super) results: BTreeMap<String, Value>,
}

impl Evidence {
    /// Read what a previous execution of the run saved for a student.
    pub(super) fn saved(run: &Path, student: Option<&Expedient>) -> Result<Self> {
        Ok(Self {
            results: committed_observations(run, student)?,
            available: student
                .map(|student| crate::recovery::retained(run, student))
                .transpose()?
                .unwrap_or_default(),
        })
    }

    /// Return the answer of the download of a delivery.
    pub(super) fn acquired(&self, delivery: &str) -> Result<&Value> {
        self.available
            .get(delivery)
            .ok_or_else(|| "delivery unavailable".into())
    }

    /// Tell whether the copy of a delivery can be used.
    pub(super) fn has_delivery(&self, delivery: &str) -> bool {
        self.available
            .get(delivery)
            .is_some_and(|value| value["available"] == true)
    }
}

/// Result of one attempt while it is executed.
#[derive(Default)]
pub(super) struct Observation {
    pub(super) runner_exit_code: Option<i32>,
    pub(super) runner_signal: Option<i32>,
    pub(super) child_result: Option<ChildResult>,
    pub(super) process_diagnostic: Option<String>,
    pub(super) reason_code: Option<ReasonCode>,
    pub(super) signal: Option<i32>,
    pub(super) standalone: bool,
    pub(super) retryable: bool,
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
    pub(super) artifacts: Vec<ArtifactCommit>,
    pub(super) exit_code: Option<i32>,
    pub(super) stdout_truncated: bool,
    pub(super) stderr_truncated: bool,
    /// Empty until the operation says how it ended.
    pub(super) outcome: Option<String>,
}

impl Observation {
    /// Describe a test that is not executed.
    ///
    /// # Parameters
    /// - `reason`: why it is not.
    /// - `invalid_input`: whether the values of the student are the reason.
    pub(super) fn blocked(&mut self, reason: &str, invalid_input: bool) {
        self.process_diagnostic = Some(reason.to_owned());
        self.reason_code = invalid_input.then_some(ReasonCode::StudentInputUnavailable);
        self.outcome = Some(
            if invalid_input {
                "invalid_input"
            } else {
                "blocked"
            }
            .into(),
        );
    }

    /// Describe an operation that could not finish. Its output so far is kept.
    pub(super) fn failed(&mut self, error: StepError, cancelled: bool, timed_out: bool) {
        self.retryable = error.retryable() && !cancelled && !timed_out;
        // Without the whole answer there is no result to judge.
        self.exit_code = None;
        self.signal = None;
        self.runner_exit_code = None;
        self.runner_signal = None;
        if self.standalone {
            self.artifacts.clear();
            self.process_diagnostic = Some(error.message);
        } else {
            self.stderr = error.message.into_bytes();
        }
        let (outcome, reason) = if cancelled {
            ("cancelled", ReasonCode::Cancelled)
        } else if timed_out {
            ("timed_out", ReasonCode::InfrastructureTimeout)
        } else if self.retryable {
            ("platform_error", ReasonCode::RetryableTransport)
        } else {
            ("platform_error", ReasonCode::InfrastructureFailure)
        };
        self.outcome = Some(outcome.into());
        self.reason_code = Some(reason);
    }

    /// Replace the result of an import that is not the same as the first one.
    pub(super) fn not_rebuilt(&mut self, error: String) {
        self.outcome = Some("platform_error".into());
        self.retryable = false;
        self.reason_code = Some(ReasonCode::InfrastructureFailure);
        self.stderr = error.into_bytes();
    }

    /// Write first the parameters that had no value.
    pub(super) fn note_missing_values(&mut self, mut notes: Vec<String>) {
        if !notes.is_empty() {
            notes.extend(self.process_diagnostic.take());
            self.process_diagnostic = Some(notes.join("; "));
        }
    }

    pub(super) fn outcome(&self) -> &str {
        self.outcome.as_deref().unwrap_or("completed")
    }

    /// Return the reason of the operation, or the usual one for its outcome.
    pub(super) fn reason(&self) -> Option<ReasonCode> {
        self.reason_code.or_else(|| match self.outcome() {
            "missing" | "not_delivered" => Some(ReasonCode::ConfirmedNotDelivered),
            "timed_out" => Some(ReasonCode::InfrastructureTimeout),
            "cancelled" => Some(ReasonCode::Cancelled),
            "interrupted" => Some(ReasonCode::Interrupted),
            "platform_error" | "contract_error" | "inaccessible" => {
                Some(ReasonCode::InfrastructureFailure)
            }
            "completed" if self.exit_code.is_some_and(|code| code != 0) => {
                Some(ReasonCode::TestFailure)
            }
            _ => None,
        })
    }

    pub(super) fn successful(&self) -> bool {
        self.signal.is_none()
            && crate::sandbox_requirements::successful(self.outcome(), self.exit_code)
    }

    /// Return the result as later tests read it.
    pub(super) fn record(&self, test: &str) -> Value {
        observed(
            test,
            self.outcome(),
            self.exit_code,
            (&self.stdout, self.stdout_truncated),
            (&self.stderr, self.stderr_truncated),
        )
    }

    /// Return the attempt that the local agent saves.
    ///
    /// # Parameters
    /// - `student`: student ID.
    /// - `step`: test and number of the attempt.
    /// - `started_at`: when the attempt began.
    /// - `reason_code`: final reason, which can depend on earlier tests.
    pub(super) fn commit(
        self,
        student: &str,
        step: &Step<'_>,
        started_at: DateTime<Utc>,
        reason_code: Option<ReasonCode>,
    ) -> Result<AttemptCommit> {
        Ok(AttemptCommit {
            student: student.into(),
            test: step.node.id.clone(),
            number: step.attempt,
            prerequisites: saved_requirements(step.node)?,
            started_at,
            finished_at: Utc::now(),
            outcome: self.outcome().to_owned(),
            reason_code,
            exit_code: self.exit_code,
            signal: self.signal,
            standalone: self.standalone,
            process_diagnostic: self.process_diagnostic,
            runner_exit_code: self.runner_exit_code,
            runner_signal: self.runner_signal,
            child_result: self.child_result,
            stdout: self.stdout,
            stderr: self.stderr,
            stdout_truncated: self.stdout_truncated,
            stderr_truncated: self.stderr_truncated,
            artifacts: self.artifacts,
            evaluation: serde_yaml::Value::Null,
        })
    }
}

fn observed(
    test: &str,
    outcome: &str,
    exit_code: Option<i32>,
    (stdout, stdout_truncated): (&[u8], bool),
    (stderr, stderr_truncated): (&[u8], bool),
) -> Value {
    serde_json::json!({
        "test_id": test,
        "status": outcome,
        "outcome": outcome,
        "exit_code": exit_code,
        "stdout": saved_text(stdout, stdout_truncated).ok(),
        "stderr": saved_text(stderr, stderr_truncated).ok(),
        "stdout_truncated": stdout_truncated,
        "stderr_truncated": stderr_truncated
    })
}

/// Build the verified observation view used by result selectors during recovery.
///
/// # Parameters
/// - `run`: durable run directory containing committed stream files.
/// - `student`: optional prior committed student history.
fn committed_observations(
    run: &Path,
    student: Option<&Expedient>,
) -> Result<BTreeMap<String, Value>> {
    let mut observations = BTreeMap::new();
    let Some(student) = student else {
        return Ok(observations);
    };
    for (test, attempts) in &student.tests {
        let Some(attempt) = crate::recovery::result_of(attempts) else {
            continue;
        };
        let stdout = read_verified_stream(run, &attempt.stdout)?;
        let stderr = read_verified_stream(run, &attempt.stderr)?;
        observations.insert(
            test.clone(),
            observed(
                test,
                &attempt.outcome,
                attempt.exit_code,
                (&stdout, attempt.stdout.truncated),
                (&stderr, attempt.stderr.truncated),
            ),
        );
    }
    Ok(observations)
}

/// Verify that a rebuilt nested VM preserves the committed OVA and disk identities.
///
/// # Parameters
/// - `import`: ID of the test that imports the OVA.
/// - `rebuilt_stdout`: JSON observation emitted by the newly executed OVA import.
/// - `previous`: verified committed observations for the same student and run.
pub(super) fn verify_rebuilt_import(
    import: &str,
    rebuilt_stdout: &[u8],
    previous: &BTreeMap<String, Value>,
) -> Result<()> {
    let rebuilt: Value =
        serde_json::from_slice(rebuilt_stdout).map_err(|error| error.to_string())?;
    let old_import = observed_json(previous, import)?;
    let rebuilt_digest = source_digest(&rebuilt)?;
    if source_digest(&old_import)? != rebuilt_digest {
        return Err("reconstructed OVA source digest differs from committed import".into());
    }
    let rebuilt_disks = disk_identity(&rebuilt, "/summary/disks", "capacity_bytes")?;
    let old_import_disks = disk_identity(&old_import, "/summary/disks", "capacity_bytes")?;
    // The project can have no inventory, or it could have stopped before it.
    let inventory_disks = observed_json(previous, "inventory")
        .ok()
        .filter(|inventory| inventory["disks"].is_array())
        .map(|inventory| disk_identity(&inventory, "/disks", "virtual_size_bytes"))
        .transpose()?;
    if rebuilt_disks != old_import_disks
        || inventory_disks.is_some_and(|disks| disks != rebuilt_disks)
    {
        return Err(
            "reconstructed disk IDs, order, or capacities differ from committed inventory".into(),
        );
    }
    Ok(())
}

/// Parse one committed observation's complete JSON stdout.
///
/// # Parameters
/// - `observations`: verified observation map built from persisted attempt streams.
/// - `node_id`: workflow node whose JSON stdout is required.
fn observed_json(observations: &BTreeMap<String, Value>, node_id: &str) -> Result<Value> {
    let observation = observations
        .get(node_id)
        .ok_or_else(|| format!("committed {node_id} observation is missing"))?;
    if observation["stdout_truncated"] == true {
        return Err(format!("committed {node_id} stdout was truncated"));
    }
    let stdout = observation["stdout"]
        .as_str()
        .ok_or_else(|| format!("committed {node_id} stdout is not UTF-8"))?;
    serde_json::from_str(stdout).map_err(|error| format!("committed {node_id} JSON: {error}"))
}

/// Return a validated source OVA digest from an import observation.
///
/// # Parameters
/// - `observation`: parsed JSON output of `libvirt/import_ova`.
fn source_digest(observation: &Value) -> Result<&str> {
    let digest = observation["summary"]["ova_sha256"]
        .as_str()
        .ok_or("import observation has no OVA source digest")?;
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("import observation has an invalid OVA source digest".into());
    }
    Ok(digest)
}

/// Extract ordered disk IDs and capacities from import or inspection output.
///
/// # Parameters
/// - `observation`: parsed JSON output containing a disk array.
/// - `pointer`: JSON pointer to the disk array in that output.
/// - `capacity_field`: field naming each disk's virtual capacity.
fn disk_identity(
    observation: &Value,
    pointer: &str,
    capacity_field: &str,
) -> Result<Vec<(String, u64)>> {
    let disks = observation
        .pointer(pointer)
        .and_then(Value::as_array)
        .ok_or("disk identity array is missing")?;
    if disks.is_empty() {
        return Err("disk identity array is empty".into());
    }
    disks
        .iter()
        .map(|disk| {
            let id = disk["disk_id"]
                .as_str()
                .ok_or("disk identity is missing disk_id")?;
            let capacity = disk[capacity_field]
                .as_u64()
                .ok_or("disk identity is missing a valid capacity")?;
            Ok((id.to_owned(), capacity))
        })
        .collect()
}

/// Read a committed stream after checking its path, size, and SHA-256 identity.
///
/// # Parameters
/// - `run`: durable run directory that owns the stream.
/// - `stream`: committed stream identity and integrity metadata.
fn read_verified_stream(run: &Path, stream: &Stream) -> Result<Vec<u8>> {
    let relative = Path::new(&stream.path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err("committed observation stream has an unsafe path".into());
    }
    let path = run.join(relative);
    let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    let canonical_root = run.canonicalize().map_err(|error| error.to_string())?;
    let canonical_path = path.canonicalize().map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() != stream.bytes
        || !canonical_path.starts_with(canonical_root)
    {
        return Err("committed observation stream metadata is invalid".into());
    }
    let bytes = fs::read(&canonical_path).map_err(|error| error.to_string())?;
    if format!("{:x}", Sha256::digest(&bytes)) != stream.sha256 {
        return Err("committed observation stream digest mismatch".into());
    }
    Ok(bytes)
}

/// Verify a guest output manifest and retrieve each declared file over authenticated VSOCK.
///
/// # Parameters
/// - `session`: authenticated guest session used to fetch output bytes.
/// - `output_id`: frozen attempt output directory identity.
/// - `manifest`: module-produced manifest validated by the guest agent.
/// - `specs`: frozen output declarations from the installed operation catalog.
/// - `deadline`: bounded collection deadline for all declared output bytes.
pub(super) fn pull_native_outputs(
    session: &mut dyn Guest,
    output_id: &str,
    manifest: &thot_core::native_test::OutputManifest,
    specs: &[thot_core::native_test::OutputSpec],
    deadline: Instant,
    standalone: bool,
) -> StepResult<Vec<ArtifactCommit>> {
    manifest
        .validate()
        .map_err(|error| format!("invalid native output manifest: {error}"))?;
    let mut roles = BTreeSet::new();
    let mut artifacts = Vec::new();
    for output in &manifest.files {
        let spec = specs
            .iter()
            .find(|spec| spec.role == output.role && spec.path == output.path)
            .ok_or("native module returned an undeclared output")?;
        if output.size_bytes > spec.max_bytes || !roles.insert(output.role.as_str()) {
            return Err("native output exceeds its declared size or duplicates a role".into());
        }
        let mut bytes = Vec::with_capacity(output.size_bytes as usize);
        loop {
            wait_until(session.channel(), deadline)?;
            write_frame(
                session.channel(),
                &AgentRequest::ReadOutput {
                    output_id: output_id.into(),
                    path: output.path.clone(),
                    offset: bytes.len() as u64,
                    max_bytes: if standalone {
                        output.size_bytes.max(1)
                    } else {
                        spec.max_bytes
                    },
                },
            )?;
            match read_frame::<_, AgentResponse>(session.channel())? {
                AgentResponse::OutputChunk {
                    output_id: response_id,
                    path,
                    offset,
                    bytes: chunk,
                    complete,
                } if response_id == output_id
                    && path == output.path
                    && offset == bytes.len() as u64 =>
                {
                    if chunk.is_empty() && !complete
                        || bytes.len() as u64 + chunk.len() as u64 > output.size_bytes
                        || chunk.len() > 64 * 1024
                    {
                        return Err("invalid native output chunk".into());
                    }
                    bytes.extend(chunk);
                    if complete != (bytes.len() as u64 == output.size_bytes) {
                        return Err("native output completion length mismatch".into());
                    }
                    if complete {
                        break;
                    }
                }
                AgentResponse::ProtocolError(error) => return Err(error.error_message.into()),
                _ => return Err("unexpected native output response".into()),
            }
        }
        if bytes.len() as u64 != output.size_bytes
            || format!("{:x}", Sha256::digest(&bytes)) != output.sha256
        {
            return Err("native output size or digest mismatch".into());
        }
        artifacts.push(ArtifactCommit {
            role: output.role.clone(),
            source_path: output.path.clone(),
            bytes,
        });
    }
    if specs
        .iter()
        .any(|spec| spec.required && !roles.contains(spec.role.as_str()))
    {
        return Err("native module omitted a required output".into());
    }
    Ok(artifacts)
}

pub(super) fn pull_capture(
    session: &mut dyn Guest,
    capture: &CaptureReference,
    stderr: bool,
    deadline: Instant,
) -> StepResult<Vec<u8>> {
    let expected = if stderr {
        capture.stderr_bytes
    } else {
        capture.stdout_bytes
    };
    let mut bytes = Vec::new();
    loop {
        wait_until(session.channel(), deadline)?;
        write_frame(
            session.channel(),
            &AgentRequest::ReadCapture {
                capture_id: capture.id.clone(),
                stderr,
                offset: bytes.len() as u64,
            },
        )?;
        match read_frame::<_, AgentResponse>(session.channel())? {
            AgentResponse::CaptureChunk {
                bytes: chunk,
                complete,
            } => {
                if chunk.is_empty() && !complete
                    || bytes.len() as u64 + chunk.len() as u64 > expected
                {
                    return Err("invalid raw capture chunk".into());
                }
                bytes.extend(chunk);
                if complete {
                    break;
                }
            }
            _ => return Err("unexpected raw capture response".into()),
        }
    }
    let digest = if stderr {
        &capture.stderr_sha256
    } else {
        &capture.stdout_sha256
    };
    if bytes.len() as u64 != expected || format!("{:x}", Sha256::digest(&bytes)) != *digest {
        return Err("raw capture digest mismatch".into());
    }
    Ok(bytes)
}

/// Code with which an internal test says that its own time limit expired.
pub(super) const INTERNAL_TIMEOUT_EXIT_CODE: i32 = 6;

/// Classify how a test ended. Thot does not judge the result: an ordinary exit code is a
/// result like any other. Only a reserved code or a crash means that there is no result.
pub(super) fn standalone_outcome(
    result: &ExecuteTaskResult,
    standalone: bool,
) -> (&'static str, Option<String>, Option<ReasonCode>) {
    let diagnostic =
        (standalone && !result.diagnostics.is_empty()).then(|| result.diagnostics.clone());
    if result.cancelled || result.status == ExecutionStatus::Cancelled {
        return ("cancelled", diagnostic, Some(ReasonCode::Cancelled));
    }
    if result.interrupted || result.status == ExecutionStatus::Interrupted {
        return ("interrupted", diagnostic, Some(ReasonCode::Interrupted));
    }
    if result.timed_out || result.status == ExecutionStatus::TimedOut {
        return (
            "timed_out",
            standalone.then(|| "test timed out".into()),
            Some(ReasonCode::TestTimeout),
        );
    }
    if result.platform_error || result.status != ExecutionStatus::Completed {
        return (
            "platform_error",
            diagnostic,
            Some(ReasonCode::InfrastructureFailure),
        );
    }
    if !standalone {
        return ("completed", diagnostic, None);
    }
    if let Some(signal) = result.signal {
        return (
            "platform_error",
            Some(format!("the test crashed: stopped by signal {signal}")),
            Some(ReasonCode::TestCrash),
        );
    }
    let Some(code) = result.exit_code else {
        return (
            "contract_error",
            Some("missing standalone process status".into()),
            Some(ReasonCode::InfrastructureFailure),
        );
    };
    if code == TEST_CRASH_EXIT_CODE {
        let cause = standalone_exit_meaning(code).unwrap_or("reserved code");
        // The test writes what happened in its error output, which is saved beside this text.
        return (
            "platform_error",
            Some(format!("{cause} (code {code})")),
            Some(ReasonCode::TestCrash),
        );
    }
    if RESERVED_EXIT_CODES.contains(&code) {
        let cause = standalone_exit_meaning(code).unwrap_or("reserved code");
        return (
            "platform_error",
            Some(format!("probable infrastructure error ({code}): {cause}")),
            Some(ReasonCode::InfrastructureFailure),
        );
    }
    ("completed", diagnostic, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Reject recovery reuse when the rebuilt import changes source or ordered disk identity.
    #[test]
    fn rebuilt_import_must_match_source_digest_and_committed_disk_inventory() {
        let import = json!({"summary":{
            "ova_sha256":"a".repeat(64),
            "disks":[
                {"disk_id":"disk-0","capacity_bytes":1024},
                {"disk_id":"disk-1","capacity_bytes":2048}
            ]
        }});
        let inventory = json!({"disks":[
            {"disk_id":"disk-0","virtual_size_bytes":1024},
            {"disk_id":"disk-1","virtual_size_bytes":2048}
        ]});
        let observations = BTreeMap::from([
            (
                "import".into(),
                json!({"stdout":import.to_string(),"stdout_truncated":false}),
            ),
            (
                "inventory".into(),
                json!({"stdout":inventory.to_string(),"stdout_truncated":false}),
            ),
        ]);
        assert!(
            verify_rebuilt_import("import", import.to_string().as_bytes(), &observations).is_ok()
        );

        let mut changed_source = import.clone();
        changed_source["summary"]["ova_sha256"] = json!("b".repeat(64));
        assert!(
            verify_rebuilt_import(
                "import",
                changed_source.to_string().as_bytes(),
                &observations
            )
            .unwrap_err()
            .contains("source digest")
        );

        let mut reordered = import.clone();
        reordered["summary"]["disks"]
            .as_array_mut()
            .unwrap()
            .swap(0, 1);
        assert!(
            verify_rebuilt_import("import", reordered.to_string().as_bytes(), &observations)
                .unwrap_err()
                .contains("disk IDs")
        );

        let mut changed_capacity = import;
        changed_capacity["summary"]["disks"][0]["capacity_bytes"] = json!(4096);
        assert!(
            verify_rebuilt_import(
                "import",
                changed_capacity.to_string().as_bytes(),
                &observations
            )
            .unwrap_err()
            .contains("capacities")
        );
    }
}
