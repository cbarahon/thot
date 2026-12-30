//! Read Thot's persisted run status, frozen plans, and committed student records.
//! Author: Codex; created and last edited 2026-12-15.

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use thot_core::native_test::RESERVED_EXIT_CODES;
use thot_core::run_files::{
    RUN_PLAN_SCHEMA, ReasonCode, STATUS_SCHEMA, decode_id, encode_id, execution_plan_digest,
    require_supported_schema, saved_student_folder, student_expedient_filename, student_folder,
    test_folder, valid_run_id,
};

use crate::Result;

#[derive(Deserialize)]
pub(crate) struct Status {
    pub run_id: String,
    #[serde(default)]
    pub group: Option<String>,
    pub state: String,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub attention: Option<Attention>,
}

/// Retries of the run, the oldest first.
#[derive(Deserialize)]
struct Retries {
    schema_version: String,
    retries: Vec<Retry>,
}

/// One use of `thot run retry`.
#[derive(Deserialize)]
pub(crate) struct Retry {
    pub started_at: DateTime<Utc>,
    pub run_finished_at: DateTime<Utc>,
}

/// Students of a completed run whose results are incomplete.
#[derive(Deserialize)]
pub(crate) struct Attention {
    pub students: usize,
}

#[derive(Deserialize)]
struct ActiveEvaluationRevision {
    schema_version: String,
    revision_id: String,
    evaluation_plan_digest: String,
}

/// Students used by the last regrading.
#[derive(Deserialize)]
struct Roster {
    schema_version: String,
    students: Vec<RosterStudent>,
}

#[derive(Deserialize)]
struct RosterStudent {
    student_id: String,
    name: String,
    email: Option<String>,
    #[serde(default)]
    assignments: BTreeMap<String, Assignment>,
}

impl Status {
    /// Tell whether the saved state represents a run still in progress.
    pub fn active(&self) -> bool {
        matches!(
            self.state.as_str(),
            "starting" | "validating" | "awaiting_authorization" | "running"
        )
    }
}

#[derive(Deserialize)]
pub(crate) struct Student {
    pub student_id: String,
    #[serde(default)]
    pub name: String,
    pub email: Option<String>,
    #[serde(default)]
    pub assignment: BTreeMap<String, Assignment>,
    #[serde(default)]
    pub availability: BTreeMap<String, DeliveryMetadata>,
    #[serde(default)]
    pub tests: BTreeMap<String, Vec<Attempt>>,
    #[serde(default)]
    pub evaluation: Value,
    #[serde(default)]
    pub nodes: BTreeMap<String, Progress>,
    /// The student was added to the roster after the run, so no test was run.
    #[serde(skip)]
    pub added_later: bool,
}

#[derive(Deserialize)]
pub(crate) struct Assignment {
    pub source: String,
    pub locator: String,
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct DeliveryMetadata {
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Progress {
    pub started_at: Option<DateTime<Utc>>,
    pub attempt: u32,
}

#[derive(Deserialize)]
pub(crate) struct Attempt {
    pub number: u32,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub outcome: String,
    #[serde(default)]
    pub reason_code: Option<ReasonCode>,
    pub exit_code: Option<i32>,
    pub runner_exit_code: Option<i32>,
    pub runner_signal: Option<i32>,
    pub signal: Option<i32>,
    pub process_diagnostic: Option<String>,
    pub stdout: Stream,
    pub stderr: Stream,
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
}

#[derive(Deserialize)]
pub(crate) struct Stream {
    pub path: String,
    bytes: u64,
    sha256: String,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Deserialize)]
pub(crate) struct Artifact {
    pub source_path: String,
    pub stream: Stream,
}

pub(crate) struct Run {
    pub path: PathBuf,
    pub status: Status,
    pub plan: Value,
    pub assessment: Value,
    pub rules: Value,
    pub students: Vec<Student>,
    pub retries: Vec<Retry>,
}

/// Discover valid run directories under the project containing `cwd`, newest first.
pub(crate) fn paths(cwd: &Path) -> Result<Vec<PathBuf>> {
    let root = thot_core::on_demand::discover(cwd, false)?;
    let runs = root.join("runs");
    let entries = match fs::symlink_metadata(&runs) {
        Ok(meta) if meta.is_dir() => fs::read_dir(&runs)?,
        Ok(_) => return Err(format!("{} is not a run directory", runs.display()).into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && entry.file_name().to_str().is_some_and(valid_run_id)
            && entry.path().join("status.yaml").is_file()
        {
            paths.push(entry.path());
        }
    }
    paths.sort_by_key(|path| {
        let id = path.file_name().unwrap().to_str().unwrap();
        std::cmp::Reverse((
            id[..23].to_owned(),
            id.get(24..).and_then(|n| n.parse::<u64>().ok()),
        ))
    });
    Ok(paths)
}

/// Read the run selected by `id` from the project containing `cwd`, or the newest run.
///
/// Inside the folder of an instance, the newest run is the one of that instance.
pub(crate) fn select_optional(cwd: &Path, id: Option<&str>) -> Result<Option<Run>> {
    if let Some(id) = id
        && !valid_run_id(id)
    {
        return Err(format!("invalid run ID {id:?}").into());
    }
    let mut paths = paths(cwd)?.into_iter();
    if let Some(id) = id {
        let path = paths
            .find(|path| path.file_name().is_some_and(|name| name == id))
            .ok_or_else(|| format!("run {id:?} was not found"))?;
        return Ok(Some(Run::open(path)?));
    }
    if let Some(instance) = enclosing_instance(cwd)? {
        return select_instance(cwd, None, &instance);
    }
    paths.next().map(Run::open).transpose()
}

/// Return the instance whose folder contains `cwd`: its runs are the ones reported by default.
pub(crate) fn enclosing_instance(cwd: &Path) -> Result<Option<String>> {
    let root = thot_core::on_demand::discover(cwd, false)?;
    Ok(thot_core::on_demand::enclosing_instance(&root, cwd)?)
}

/// Explain that there is nothing to report from `cwd`.
pub(crate) fn no_runs(cwd: &Path) -> Box<dyn std::error::Error> {
    match enclosing_instance(cwd) {
        Ok(Some(instance)) => format!(
            "instance {instance:?} has no runs; use the project folder to see those of other instances"
        ),
        _ => "no runs are available; create a run before requesting reports".into(),
    }
    .into()
}

/// Select the newest saved run for one instance, optionally pinned by run ID.
pub(crate) fn select_instance(cwd: &Path, id: Option<&str>, instance: &str) -> Result<Option<Run>> {
    let candidates = paths(cwd)?;
    let mut unreadable = None;
    for path in candidates {
        let run_id = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if id.is_some_and(|selected| selected != run_id) {
            continue;
        }
        let run = match Run::open(path.clone()) {
            // An older run of another instance must not hide a newer one.
            Err(error) if id.is_none() && !readable(&path) => {
                unreadable.get_or_insert(error);
                continue;
            }
            run => run?,
        };
        if run.status.group.as_deref() == Some(instance) {
            return Ok(Some(run));
        }
    }
    if let Some(id) = id {
        return Err(format!("run {id:?} was not found for instance {instance:?}").into());
    }
    unreadable.map_or(Ok(None), Err)
}

/// Tell whether the run at `path` was saved in the format that this version reads.
pub(crate) fn readable(path: &Path) -> bool {
    matches!(
        yaml::<Value>(path, Path::new("status.yaml")),
        Ok(Some(status)) if status["schema_version"] == STATUS_SCHEMA
    )
}

/// Require a saved run selected by `id` from the project containing `cwd`.
pub(crate) fn select(cwd: &Path, id: Option<&str>) -> Result<Run> {
    select_optional(cwd, id)?.ok_or_else(|| no_runs(cwd))
}

impl Run {
    /// Open a persisted run at `path` and verify that its records refer to its frozen plans.
    pub(crate) fn open(path: PathBuf) -> Result<Self> {
        let status: Value = yaml(&path, Path::new("status.yaml"))?
            .ok_or_else(|| format!("run status is missing in {}", path.display()))?;
        require_supported_schema(
            status["schema_version"].as_str().unwrap_or_default(),
            STATUS_SCHEMA,
            &path,
        )?;
        let status: Status = serde_json::from_value(status)
            .map_err(|error| format!("{}: status.yaml: {error}", path.display()))?;
        if path
            .file_name()
            .is_none_or(|name| name != status.run_id.as_str())
        {
            return Err(format!(
                "{}: the run folder does not have the name of its run ID",
                path.display()
            )
            .into());
        }
        let frozen: Value =
            yaml(&path, Path::new("snapshots/effective-plan.yaml"))?.unwrap_or_default();
        let active: Option<ActiveEvaluationRevision> =
            yaml(&path, Path::new("snapshots/evaluation-revision.yaml"))?;
        if active.as_ref().is_some_and(|active| {
            active.schema_version != "thot.evaluation-revision/v1"
                || active.revision_id.is_empty()
                || !active
                    .revision_id
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
                || active.evaluation_plan_digest.len() != 64
        }) {
            return Err("active evaluation revision identity is invalid".into());
        }
        let evaluation_path = active.as_ref().map_or_else(
            || PathBuf::from("snapshots/evaluation-plan.yaml"),
            |active| {
                PathBuf::from("evaluation-revisions")
                    .join(&active.revision_id)
                    .join("evaluation-plan.yaml")
            },
        );
        let evaluation: Value = yaml(&path, &evaluation_path)?.unwrap_or_default();
        let (execution_digest, evaluation) = snapshots(&path, &frozen, evaluation)?;
        if active
            .as_ref()
            .is_some_and(|active| evaluation["digest"] != active.evaluation_plan_digest)
        {
            return Err("active evaluation revision digest does not match its plan".into());
        }

        let mut roster = match &active {
            Some(active) => Some(revision_roster(&path, active)?),
            None => None,
        };

        let retries: Option<Retries> = yaml(&path, Path::new("retries.yaml"))?;
        if let Some(saved) = &retries
            && saved.schema_version != "thot.retries/v1"
        {
            return Err(format!(
                "{}: unsupported format",
                path.join("retries.yaml").display()
            )
            .into());
        }

        let mut students = Vec::new();
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(filename) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".yaml"))
                .filter(|name| !["status", "retries"].contains(name))
            else {
                continue;
            };
            let summary: Value = yaml(&path, Path::new(&name))?.unwrap_or_default();
            let student_id = summary["student"]["student_id"]
                .as_str()
                .or(summary["student_id"].as_str())
                .ok_or_else(|| format!("invalid expedient {}", entry.path().display()))?;
            let encoded = encode_id(student_id);
            if filename != student_expedient_filename(student_id) && filename != encoded {
                continue;
            }
            let runtime = Path::new(&saved_student_folder(&path, student_id)).join("runtime.yaml");
            let mut student: Student = match yaml(&path, &runtime)? {
                Some(student) => student,
                None => serde_json::from_value(summary)
                    .map_err(|error| format!("{}: {error}", entry.path().display()))?,
            };
            if decode_id(&encoded)? != student.student_id {
                return Err(
                    format!("expedient identity mismatch in {}", entry.path().display()).into(),
                );
            }
            if let (Some(active), Some(roster)) = (&active, &mut roster) {
                // The last regrading decides who is reported and with which name and email.
                let Some(current) = roster.remove(&student.student_id) else {
                    continue;
                };
                student.name = current.name;
                student.email = current.email;
                student.evaluation = revision_evaluation(&path, active, &student.student_id)?;
            }
            validate_evaluation(&student, &frozen, &execution_digest, &evaluation)?;
            students.push(student);
        }
        if let Some(active) = &active {
            for added in roster.into_iter().flat_map(BTreeMap::into_values) {
                let student = Student {
                    evaluation: revision_evaluation(&path, active, &added.student_id)?,
                    student_id: added.student_id,
                    name: added.name,
                    email: added.email,
                    assignment: added.assignments,
                    availability: BTreeMap::new(),
                    tests: BTreeMap::new(),
                    nodes: BTreeMap::new(),
                    added_later: true,
                };
                validate_evaluation(&student, &frozen, &execution_digest, &evaluation)?;
                students.push(student);
            }
        }
        students.sort_by(|a, b| a.student_id.cmp(&b.student_id));
        // A legacy summary and its replacement can share a runtime record.
        students.dedup_by(|a, b| a.student_id == b.student_id);
        Ok(Self {
            path,
            status,
            plan: frozen["plan"].clone(),
            assessment: evaluation["definition"].clone(),
            rules: evaluation["rules"].clone(),
            students,
            retries: retries.map(|saved| saved.retries).unwrap_or_default(),
        })
    }

    /// Return the creation timestamp encoded in this run's validated directory name.
    pub(crate) fn created_at(&self) -> String {
        NaiveDateTime::parse_from_str(&self.status.run_id[4..23], "%Y%m%d_%H%M%S_%3f")
            .unwrap()
            .and_utc()
            .to_rfc3339()
    }

    /// Return frozen IDs for report `section`, using workflow order for tests.
    pub(crate) fn columns(&self, section: &str) -> Vec<String> {
        if section == "tests" {
            return array(&self.plan["nodes"])
                .iter()
                .filter_map(|node| node["id"].as_str().map(str::to_owned))
                .collect();
        }
        if let Some(ids) = self.rules["display_order"][section].as_array() {
            return ids
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
        self.assessment[section]
            .as_object()
            .into_iter()
            .flat_map(|map| map.keys().cloned())
            .collect()
    }

    /// Find a frozen workflow node by `id`.
    pub(crate) fn node(&self, id: &str) -> &Value {
        array(&self.plan["nodes"])
            .iter()
            .find(|node| node["id"] == id)
            .unwrap_or(&Value::Null)
    }
}

impl Student {
    /// Return the attempt that gives the result of workflow node `id`: the last one that was
    /// not lost because of the infrastructure, or the last one if all were.
    pub(crate) fn latest(&self, id: &str) -> Option<&Attempt> {
        self.tests
            .get(id)?
            .iter()
            .max_by_key(|attempt| (!attempt.without_result(), attempt.number))
    }

    /// Return the number of the last attempt of workflow node `id`, or 0.
    pub(crate) fn last_number(&self, id: &str) -> u32 {
        self.tests
            .get(id)
            .into_iter()
            .flatten()
            .map(|attempt| attempt.number)
            .max()
            .unwrap_or(0)
    }

    /// Display a delivery's captured name or a suitable label from its saved assignment.
    ///
    /// `id` identifies the logical delivery and `assignment` identifies the original.
    pub(crate) fn filename<'a>(&'a self, id: &'a str, assignment: &'a Assignment) -> &'a str {
        self.availability
            .get(id)
            .and_then(|metadata| metadata.name.as_deref())
            .or(assignment.name.as_deref())
            .or_else(|| {
                assignment
                    .locator
                    .strip_prefix("file:")
                    .and_then(|locator| Path::new(locator).file_name()?.to_str())
            })
            .unwrap_or(id)
    }

    /// List this student's assigned delivery names as one legacy report cell.
    pub(crate) fn delivery_names(&self) -> String {
        self.assignment
            .iter()
            .map(|(id, assignment)| self.filename(id, assignment))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl Attempt {
    /// Tell whether the infrastructure or a cancellation prevented the result.
    pub(crate) fn without_result(&self) -> bool {
        thot_core::run_files::without_result(
            &self.outcome,
            self.reason_code,
            self.runner_signal,
            self.runner_exit_code,
        )
    }

    /// Translate the operational outcome and process code into a legacy report status.
    ///
    /// `error` means that the infrastructure prevented the result. Everything else, including
    /// a test that used all its time, is a normal result.
    pub(crate) fn status(&self) -> &str {
        let reason_code = self.reason_code;
        // The test itself crashed or ended with a reserved code, in records of any version.
        let unusable = self.runner_signal.is_some()
            || self
                .runner_exit_code
                .is_some_and(|code| RESERVED_EXIT_CODES.contains(&code));
        match self.outcome.as_str() {
            "completed" | "test_error" if unusable => "error",
            "test_error" => "failed",
            "completed" if self.signal.is_none() && self.exit_code.unwrap_or(0) == 0 => "passed",
            "completed" => "failed",
            "missing" | "not_delivered" => "not_delivered",
            "invalid_input" if reason_code == Some(ReasonCode::StudentInputUnavailable) => {
                "input_unavailable"
            }
            "skipped" => "skipped",
            "timed_out" if reason_code == Some(ReasonCode::TestTimeout) => "timed_out",
            "cancelled" => "cancelled",
            _ => "error",
        }
    }

    /// Name the output streams that were longer than their limit.
    pub(crate) fn output_cut(&self) -> Vec<&'static str> {
        [("stdout", &self.stdout), ("stderr", &self.stderr)]
            .into_iter()
            .filter(|(_, stream)| stream.truncated)
            .map(|(name, _)| name)
            .collect()
    }

    /// Return the recorded duration in milliseconds for this attempt.
    pub(crate) fn duration_ms(&self) -> u64 {
        (self.finished_at - self.started_at)
            .num_milliseconds()
            .max(0) as u64
    }
}

/// Read the students of the active regrading of the run at `path`, by student ID.
fn revision_roster(
    path: &Path,
    active: &ActiveEvaluationRevision,
) -> Result<BTreeMap<String, RosterStudent>> {
    let file = Path::new("evaluation-revisions")
        .join(&active.revision_id)
        .join("roster.yaml");
    let roster: Roster = yaml(path, &file)?
        .ok_or_else(|| format!("{} is missing in {}", file.display(), path.display()))?;
    if roster.schema_version != "thot.evaluation-roster/v1" {
        return Err(format!("{}: unsupported format", path.join(file).display()).into());
    }
    Ok(roster
        .students
        .into_iter()
        .map(|student| (student.student_id.clone(), student))
        .collect())
}

/// Read the results of one student in the active regrading of the run at `path`.
fn revision_evaluation(
    path: &Path,
    active: &ActiveEvaluationRevision,
    student_id: &str,
) -> Result<Value> {
    let file = Path::new("evaluation-revisions")
        .join(&active.revision_id)
        .join("students")
        .join(format!("{}.yaml", encode_id(student_id)));
    yaml(path, &file)?.ok_or_else(|| format!("active evaluation is missing {student_id}").into())
}

/// Validate the `frozen` and `evaluation` plans of the run at `path` against their digests.
fn snapshots(path: &Path, frozen: &Value, evaluation: Value) -> Result<(String, Value)> {
    if frozen.is_null() && evaluation.is_null() {
        return Ok((String::new(), Value::Null));
    }
    require_supported_schema(
        frozen["schema_version"].as_str().unwrap_or_default(),
        RUN_PLAN_SCHEMA,
        path,
    )?;
    let execution_digest = execution_plan_digest(frozen)?;
    if frozen["digest"] != execution_digest {
        return Err("frozen execution plan digest mismatch".into());
    }
    if evaluation.is_null() {
        return Err("separate evaluation plan is missing".into());
    }
    let payload =
        serde_json::json!({"definition": evaluation["definition"], "rules": evaluation["rules"]});
    if evaluation["schema_version"] != "thot.evaluation-plan/v1"
        || evaluation["digest"] != digest(&payload)?
    {
        return Err("frozen evaluation plan identity or digest mismatch".into());
    }
    Ok((execution_digest, evaluation))
}

/// Check that a committed `student` evaluation belongs to the selected frozen plans.
///
/// `frozen` carries the legacy digest. `execution_digest` is the normalized
/// execution identity. `evaluation` is the currently committed evaluation plan.
fn validate_evaluation(
    student: &Student,
    frozen: &Value,
    execution_digest: &str,
    evaluation: &Value,
) -> Result<()> {
    let result = &student.evaluation;
    if result.is_null() {
        return Ok(());
    }
    let execution = result
        .get("execution_plan_digest")
        .unwrap_or(&result["plan_digest"]);
    let evaluation_digest = result["evaluation_plan_digest"]
        .as_str()
        .filter(|digest| !digest.is_empty());
    if result["schema_version"] != "thot.evaluation/v1"
        || result["student_id"] != student.student_id
        || !(execution == execution_digest || execution == &frozen["digest"])
        || evaluation_digest.is_some_and(|digest| evaluation["digest"] != digest)
    {
        return Err(format!(
            "committed evaluation identity mismatch for {}",
            student.student_id
        )
        .into());
    }
    Ok(())
}

/// Hash the canonical JSON serialization of a persisted plan `value`.
fn digest(value: &Value) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

/// Interpret the JSON `value` as a list, defaulting to an empty list.
pub(crate) fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// Parse a saved YAML record at `relative` inside the run's `root`.
fn yaml<T: serde::de::DeserializeOwned>(root: &Path, relative: &Path) -> Result<Option<T>> {
    file(root, relative)?
        .map(|file| {
            serde_yaml::from_reader(file)
                .map_err(|error| format!("{}: {error}", root.join(relative).display()).into())
        })
        .transpose()
}

/// Open a regular file beneath `root` at `relative`, rejecting links and traversal.
fn file(root: &Path, relative: &Path) -> Result<Option<File>> {
    let mut path = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(format!("invalid run-relative path {}", relative.display()).into());
        };
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.file_type().is_symlink() => {}
            Ok(_) => return Err(format!("symlink in run file path {}", path.display()).into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)?;
    if !file.metadata()?.is_file() {
        return Err(format!("{} is not a regular file", path.display()).into());
    }
    Ok(Some(file))
}

/// Read verified `stream` bytes confined to one `student_id` and `test_id` within `run`.
pub(crate) fn read_stream(
    run: &Path,
    student_id: &str,
    test_id: &str,
    stream: &Stream,
) -> Result<Vec<u8>> {
    let path = Path::new(&stream.path);
    let plain = Path::new(&student_folder(student_id)).join(test_folder(test_id));
    // Runs of Thot 0.3.2 and earlier have encoded names.
    let encoded = Path::new(&encode_id(student_id)).join(encode_id(test_id));
    if !path.starts_with(plain) && !path.starts_with(encoded) {
        return Err(format!("stream is outside its test directory: {}", path.display()).into());
    }
    let file = file(run, path)?.ok_or_else(|| format!("missing stream {}", path.display()))?;
    let mut data = Vec::new();
    file.take(stream.bytes.saturating_add(1))
        .read_to_end(&mut data)?;
    if data.len() as u64 != stream.bytes || format!("{:x}", Sha256::digest(&data)) != stream.sha256
    {
        return Err(format!("stream digest or length mismatch: {}", path.display()).into());
    }
    Ok(data)
}
