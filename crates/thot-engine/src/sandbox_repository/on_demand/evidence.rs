//! Results of the tests: how they are saved, checked and read.
use super::*;

/// Write the requirements of a test as they are saved with its results.
pub(crate) fn saved_requirements(node: &Node) -> Result<Vec<serde_yaml::Value>> {
    node.requires.iter().map(as_document).collect()
}

/// Convert part of a plan with sorted fields, as in the saved plan.
pub(super) fn as_document(value: &impl Serialize) -> Result<serde_yaml::Value> {
    let value = serde_json::to_value(value).map_err(|error| error.to_string())?;
    serde_yaml::to_value(value).map_err(|error| error.to_string())
}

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

/// Resolve the engine-owned sidecar for one student's runtime-only assessment state.
///
/// # Parameters
/// - `run`: durable assessment run directory.
/// - `encoded_id`: filesystem-safe student ID used for this run's student directory.
pub(super) fn runtime_student_path(run: &Path, encoded_id: &str) -> PathBuf {
    run.join(encoded_id).join("runtime.yaml")
}

/// Enforce the persisted OS-style exit-code rule for an attempt summary.
///
/// # Parameters
/// - `outcome`: execution outcome recorded by the agent or engine.
/// - `exit_code`: captured child-process status, if a process ran and reported one.
pub(super) fn reported_exit_code(outcome: &str, exit_code: Option<i32>) -> Option<i32> {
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
pub(super) fn read_expedient(run: &Path, encoded_id: &str) -> Result<Expedient> {
    let active = active_evaluation_revision(run)?;
    read_expedient_revision(run, encoded_id, active.as_ref())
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

pub fn expedients(path: &Path) -> Result<Vec<Expedient>> {
    let active = active_evaluation_revision(path)?;
    expedients_at_revision(path, active.as_ref())
}

/// Verify the exact bytes used for evaluation, without following evidence symlinks.
pub fn read_stream(root: &Path, stream: &Stream) -> Result<Vec<u8>> {
    thot_core::run_files::read_verified(root, &stream.path, stream.bytes, &stream.sha256)
        .map_err(|error| format!("{}: {error}", stream.path))
}

pub(super) fn verify_stream(root: &Path, stream: &Stream) -> Result<()> {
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
    plan: &FrozenPlan,
    test: &str,
    attempt_relative: &str,
    artifacts: &[ArtifactCommit],
    require_required: bool,
) -> Result<Vec<Artifact>> {
    let node = plan
        .node(test)
        .ok_or("artifact attempt is not in the frozen workflow")?;
    let operation = plan.operation(node)?;
    let standalone = operation.interface.is_some();
    let specs = if operation.standalone_outputs.is_empty() {
        operation.output_specs.clone()
    } else {
        thot_core::native_test::standalone_transfer_specs(&operation.standalone_outputs)?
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

impl RunWriter {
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
        if plan.node(test).is_none() {
            return Err("unknown frozen workflow node".into());
        }
        let mut expedient = self.student(student)?;
        expedient.nodes.insert(test.into(), progress);
        self.save_expedient(expedient, Change::Progress)?;
        Ok(self.ack())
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
            for node in &plan.nodes {
                let test = node.id.as_str();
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
                    prerequisites: saved_requirements(node)?,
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

    /// Save the changed part of a student's data.
    ///
    /// The runtime record is written first and decides what was saved. After an error the copy in
    /// memory is discarded, so the next step reads the files and finishes what is missing.
    ///
    /// # Parameters
    /// - `student`: complete runtime state to persist.
    /// - `change`: what is different from the state saved before.
    pub(super) fn save_expedient(&mut self, student: Expedient, change: Change) -> Result<()> {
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
    pub(super) fn publish(
        &self,
        cache: &RunCache,
        student: &Expedient,
        change: Change,
    ) -> Result<()> {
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
            if let Some(node) = cache.plan.node(test).filter(|node| has_filter(node)) {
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
}
