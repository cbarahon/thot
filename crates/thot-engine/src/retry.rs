//! Decide what `thot run retry` has to execute to complete a finished run.
//!
//! The run is compared with the current project and with the submissions. Nothing is changed
//! here: `RunWriter::reopen_for_retry` applies the result.
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thot_core::{
    DeliveryLimits,
    on_demand::frozen::{
        ACQUIRE, DeliveryKind, FrozenPlan, Node, RELEASE, SavedPlan, Source, Student, TRANSFER,
    },
    run_files::ReasonCode,
    sandbox_contracts::provider::{ImageRequest, ImageSource, ResolvedImage},
};
use thot_delivery::{Stop, Submission, SubmissionInfo, SubmissionState};

use crate::{
    execution::student_bindings,
    planning::{CompiledPlan, execution_plan_digest, reevaluation},
    recovery::{latest_attempt, newest_attempt},
    sandbox_repository::on_demand::{Attempt, Availability, Expedient, State},
};

type Result<T> = std::result::Result<T, String>;

/// Answer when there is nothing to execute.
pub const COMPLETE: &str = "the run is already complete";

/// Longest time to look at one submission, which can include reading all of it.
const SUBMISSION_TIMEOUT: Duration = Duration::from_secs(3600);

/// Why a test is executed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "test")]
pub enum Reason {
    /// Its last execution gave no result because of the infrastructure or a cancellation.
    Pending,
    /// The run has no result of this test.
    NewTest,
    /// The run has no results of this student.
    NewStudent,
    /// The student delivered something else after the run.
    ChangedSubmission,
    /// The professor asked for it with `--test`.
    Requested,
    /// This other test needs it.
    RequiredBy(String),
    /// It could not run before because this other test, now repeated, did not pass.
    BlockedBy(String),
}

impl fmt::Display for Reason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pending => formatter.write_str("no result yet"),
            Self::NewTest => formatter.write_str("new test"),
            Self::NewStudent => formatter.write_str("student without results"),
            Self::ChangedSubmission => formatter.write_str("new or changed submission"),
            Self::Requested => formatter.write_str("requested"),
            Self::RequiredBy(test) => write!(formatter, "needed by {test}"),
            Self::BlockedBy(test) => write!(formatter, "was blocked by {test}"),
        }
    }
}

/// One test to execute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryStep {
    pub student: String,
    pub test: String,
    pub reason: Reason,
    /// Number of the last attempt before the retry. Later ones belong to it.
    #[serde(default)]
    pub after: u32,
}

/// Date of a submission whose content did not change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewDate {
    pub student: String,
    pub delivery: String,
    pub modified_at: String,
}

/// Everything that a retry does, and what the professor should know about it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryPlan {
    pub steps: Vec<RetryStep>,
    /// Students whose results are removed, because they belong to another submission.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub changed_submissions: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_dates: Vec<NewDate>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl RetryPlan {
    /// Describe the tests of each student, one line for each reason.
    pub fn summary(&self) -> String {
        let mut groups: Vec<((&str, &Reason), Vec<&str>)> = Vec::new();
        for step in &self.steps {
            let key = (step.student.as_str(), &step.reason);
            match groups.iter_mut().find(|(group, _)| *group == key) {
                Some((_, tests)) => tests.push(&step.test),
                None => groups.push((key, vec![&step.test])),
            }
        }
        groups
            .into_iter()
            .map(|((student, reason), tests)| {
                format!("  {student}: {} ({reason})", tests.join(", "))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// One retry, as `retries.yaml` keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryRecord {
    pub started_at: DateTime<Utc>,
    /// When the run ended before this retry.
    pub run_finished_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    /// Final state of the retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(flatten)]
    pub plan: RetryPlan,
}

/// A retry that is ready to start.
pub struct Prepared {
    /// Plan for the whole run, as it will be saved.
    pub saved: SavedPlan,
    pub plan: RetryPlan,
    /// Image to use again. Without it, one has to be chosen, if the platform uses them.
    pub image: Option<ResolvedImage>,
    /// Whether the run ended normally. Another one has to be graded and completed even if every
    /// test has a result.
    ended_well: bool,
}

impl Prepared {
    /// Tell whether the retry would not change anything.
    pub fn nothing_to_do(&self) -> bool {
        self.plan.steps.is_empty() && self.ended_well
    }

    /// Put the image in the plan, which changes its digest.
    pub fn set_image(&mut self, image: &ResolvedImage) -> Result<()> {
        let mut document = self.saved.document().clone();
        document["plan"]["image"] =
            serde_json::to_value(image).map_err(|error| error.to_string())?;
        document["digest"] = execution_plan_digest(&document)?.into();
        self.saved = SavedPlan::new(document)?;
        Ok(())
    }
}

/// Compare a run with the current project and submissions, without changing anything.
///
/// # Parameters
/// - `run`: folder of a finished run.
/// - `project`: plan compiled now for the whole class.
/// - `students`: students to complete; empty means all.
/// - `tests`: tests to repeat even if they have a result.
/// - `cancel`: signal that stops the reading of submissions.
pub fn prepare(
    run: &Path,
    project: &CompiledPlan,
    students: &[String],
    tests: &[String],
    cancel: Arc<AtomicBool>,
) -> Result<Prepared> {
    if !run.join("snapshots/effective-plan.yaml").exists() {
        return Err(
            "the run ended before its plan was saved, so it has nothing to complete; use thot run"
                .into(),
        );
    }
    crate::sandbox_repository::on_demand::require_no_resources(run)?;
    let frozen = crate::recovery::frozen(run)?;
    let compiled = serde_json::to_value(project).map_err(|error| error.to_string())?;
    let evidence = crate::sandbox_repository::on_demand::expedients(run)?;
    let (merged, mut warnings) = merged_plan(frozen.document(), &compiled, students)?;
    let merged = SavedPlan::new(merged)?;
    let submissions = ProjectSubmissions::new(run, merged.plan.clone(), cancel)?;
    let mut plan = plan_retry(&frozen, &merged, &evidence, students, tests, &submissions)?;
    warnings.append(&mut plan.warnings);
    warnings.extend(repeated_reviews(run, merged.document(), &evidence, &plan)?);
    plan.warnings = warnings;
    let image = if project.provider_kind()?.uses_image() {
        same_image(&frozen.plan, &project.image_request())?
    } else {
        None
    };
    let status = crate::sandbox_repository::on_demand::read_status(run)?;
    let state = status
        .before_retry
        .map_or(status.state, |ended| ended.state);
    let mut prepared = Prepared {
        saved: merged,
        plan,
        image: None,
        ended_well: state == State::Completed,
    };
    if let Some(image) = image {
        prepared.set_image(&image)?;
        prepared.image = Some(image);
    }
    Ok(prepared)
}

/// Return the image of the run, unless the project now asks for another one.
///
/// The whole class is then tested with the same system, even if a newer one was published.
fn same_image(frozen: &FrozenPlan, request: &ImageRequest) -> Result<Option<ResolvedImage>> {
    let mut image = crate::planning::saved_image(frozen)?;
    let same = match request.url {
        Some(url) => url == image.url && request.sha512.is_none_or(|sha512| sha512 == image.sha512),
        None => image.source != ImageSource::ProjectUrl,
    };
    // The notice described the day of the run.
    image.notice = None;
    Ok(same.then_some(image))
}

/// Build the plan of the whole run: the current project, for the students of the run.
///
/// # Parameters
/// - `frozen`: envelope of the plan saved in the run.
/// - `compiled`: envelope of the plan of the current project, with the whole class.
/// - `chosen`: students given with `--student`.
///
/// # Returns
/// The envelope, and one warning for the students who left the project.
fn merged_plan(
    frozen: &Value,
    compiled: &Value,
    chosen: &[String],
) -> Result<(Value, Vec<String>)> {
    let old = &frozen["plan"];
    let mut envelope = compiled.clone();
    let plan = &mut envelope["plan"];
    for (field, name) in [
        (&["project_id"][..], "project"),
        (&["group"], "instance"),
        (&["profile", "kind"], "platform"),
    ] {
        let value = |plan: &Value| {
            field
                .iter()
                .fold(plan.clone(), |value, key| value[key].clone())
        };
        if value(old) != value(plan) {
            return Err(format!(
                "the project now uses another {name}, so its results cannot be added to this run; use thot run"
            ));
        }
    }
    let whole_run = items(&old["selection"]).is_empty();
    let current: Vec<Value> = items(&plan["students"]).to_vec();
    for id in chosen {
        if !current.iter().any(|student| student["student_id"] == *id) {
            return Err(format!("student {id:?} is not in the project"));
        }
    }
    let in_run = |student: &Value| {
        items(&old["students"])
            .iter()
            .any(|known| known["student_id"] == student["student_id"])
    };
    // A run of chosen students stays limited to them, unless the professor adds others.
    let whole_class = whole_run && chosen.is_empty();
    let mut students: Vec<Value> = current
        .iter()
        .filter(|student| {
            whole_class || in_run(student) || chosen.iter().any(|id| student["student_id"] == *id)
        })
        .cloned()
        .collect();
    let mut left = Vec::new();
    for student in items(&old["students"]) {
        if current
            .iter()
            .any(|known| known["student_id"] == student["student_id"])
        {
            continue;
        }
        let mut student = student.clone();
        left.push(text(&student, "student_id")?.to_owned());
        student["assignments"] = serde_json::json!({});
        student["left_project"] = true.into();
        students.push(student);
    }
    if !whole_run {
        plan["selection"] = students
            .iter()
            .map(|student| student["student_id"].clone())
            .collect();
    }
    plan["students"] = students.into();
    let warnings = (!left.is_empty())
        .then(|| {
            format!(
                "no longer in the project, so their results are kept and nothing is executed for them: {}",
                left.join(", ")
            )
        })
        .into_iter()
        .collect();
    envelope["digest"] = execution_plan_digest(&envelope)?.into();
    Ok((envelope, warnings))
}

/// List what to execute. Also used by `--plan`.
///
/// # Parameters
/// - `frozen`: plan saved in the run.
/// - `current`: plan of the whole run with the current project.
/// - `evidence`: saved results.
/// - `students`: students to complete; empty means all.
/// - `tests`: tests to repeat even if they have a result.
/// - `submissions`: where to look at the submissions.
pub fn plan_retry(
    frozen: &SavedPlan,
    current: &SavedPlan,
    evidence: &[Expedient],
    students: &[String],
    tests: &[String],
    submissions: &dyn SubmissionInfo,
) -> Result<RetryPlan> {
    let nodes = &current.plan.nodes;
    for test in tests {
        if current.plan.node(test).is_none() {
            return Err(format!("test {test:?} is not in the project"));
        }
    }
    let mut retry = RetryPlan {
        warnings: reevaluation::changed_tests(
            &frozen.document()["plan"],
            &current.document()["plan"],
            evidence,
        )?,
        ..RetryPlan::default()
    };
    let (frozen, current) = (&*frozen.plan, &*current.plan);
    let mut unavailable: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for student in &current.students {
        let id = student.student_id.as_str();
        if student.left_project
            || !students.is_empty() && !students.iter().any(|chosen| chosen == id)
        {
            continue;
        }
        let known = evidence
            .iter()
            .find(|known| known.student_id == id)
            .filter(|known| !known.tests.is_empty());
        let Some(known) = known else {
            retry
                .steps
                .extend(all_tests(id, nodes, &Reason::NewStudent));
            continue;
        };
        match compare_submissions(frozen, current, known, student, submissions) {
            Err(reason) => {
                unavailable.entry(reason).or_default().push(id);
                continue;
            }
            Ok(Comparison::Changed) => {
                retry.changed_submissions.insert(id.to_owned());
                retry
                    .steps
                    .extend(all_tests(id, nodes, &Reason::ChangedSubmission));
                continue;
            }
            Ok(Comparison::Same(dates)) => {
                retry
                    .new_dates
                    .extend(dates.into_iter().map(|(delivery, modified_at)| NewDate {
                        student: id.to_owned(),
                        delivery,
                        modified_at,
                    }));
            }
        }
        let mut reasons = missing_results(frozen, current, student, known);
        for test in tests {
            reasons.insert(test.clone(), Reason::Requested);
        }
        add_blocked(nodes, known, &mut reasons)?;
        for node in nodes {
            let test = node.id.as_str();
            if let Some(reason) = reasons.remove(test) {
                retry.steps.push(RetryStep {
                    student: id.to_owned(),
                    test: test.to_owned(),
                    reason,
                    after: newest_attempt(known, test).map_or(0, |attempt| attempt.number),
                });
            }
        }
    }
    for (reason, students) in unavailable {
        retry.warnings.push(format!(
            "the submission cannot be compared ({reason}), so the results are kept and nothing is executed for: {}",
            students.join(", ")
        ));
    }
    Ok(retry)
}

fn all_tests(student: &str, nodes: &[Node], reason: &Reason) -> Vec<RetryStep> {
    nodes
        .iter()
        .map(|node| RetryStep {
            student: student.to_owned(),
            test: node.id.clone(),
            reason: reason.clone(),
            after: 0,
        })
        .collect()
}

/// Find the tests of one student that have no result.
fn missing_results(
    frozen: &FrozenPlan,
    plan: &FrozenPlan,
    student: &Student,
    known: &Expedient,
) -> BTreeMap<String, Reason> {
    let mut missing: BTreeMap<String, Reason> = BTreeMap::new();
    for node in &plan.nodes {
        let reason = match latest_attempt(known, &node.id) {
            None if frozen.node(&node.id).is_some() => Some(Reason::Pending),
            None => Some(Reason::NewTest),
            Some(attempt) if attempt.reason_code == Some(ReasonCode::StudentInputUnavailable) => {
                // The roster had no value for this test. It can run if the value is there now.
                plan.operation(node)
                    .and_then(|operation| student_bindings(&node.parameters, operation, student))
                    .is_ok()
                    .then_some(Reason::Pending)
            }
            Some(attempt) => (no_result(attempt)
                || attempt.outcome == "blocked"
                    && node
                        .sources(&plan.nodes)
                        .any(|source| missing.contains_key(source)))
            .then_some(Reason::Pending),
        };
        if let Some(reason) = reason {
            missing.insert(node.id.clone(), reason);
        }
    }
    missing
}

/// Tell whether an attempt says nothing because of the infrastructure or a cancellation.
///
/// A blocked test has the reason of the test that stopped it.
pub(crate) fn no_result(attempt: &Attempt) -> bool {
    thot_core::run_files::without_result(
        &attempt.outcome,
        attempt.reason_code,
        attempt.runner_signal,
        attempt.runner_exit_code,
    )
}

/// Add the tests needed by the chosen ones, and those that were waiting for a repeated test.
fn add_blocked(
    nodes: &[Node],
    known: &Expedient,
    reasons: &mut BTreeMap<String, Reason>,
) -> Result<()> {
    loop {
        let wanted: BTreeSet<String> = reasons.keys().cloned().collect();
        let all = with_required(nodes, &wanted)?;
        for test in &all {
            if !reasons.contains_key(test) {
                let user = all
                    .iter()
                    .find(|user| {
                        nodes
                            .iter()
                            .find(|node| node.id == **user)
                            .is_some_and(|node| needs(nodes, node).contains(&test.as_str()))
                    })
                    // A release has no user: it follows the download.
                    .or_else(|| wanted.first());
                let user = user.cloned().unwrap_or_default();
                reasons.insert(test.clone(), Reason::RequiredBy(user));
            }
        }
        let blocked = nodes.iter().find_map(|node| {
            let test = node.id.as_str();
            if reasons.contains_key(test)
                || latest_attempt(known, test).is_none_or(|attempt| attempt.outcome != "blocked")
            {
                return None;
            }
            let source = node
                .sources(nodes)
                .find(|source| reasons.contains_key(*source))?;
            Some((test.to_owned(), Reason::BlockedBy(source.to_owned())))
        });
        match blocked {
            Some((test, reason)) => reasons.insert(test, reason),
            None => return Ok(()),
        };
    }
}

/// Tests that must run in the same VM before `node`: its `requires`, and the copies of the
/// submissions that it uses. A value from `from_result` is taken from the saved result.
fn needs<'a>(nodes: &'a [Node], node: &'a Node) -> Vec<&'a str> {
    // A release only removes the copy that is on this computer.
    if node.operation == RELEASE {
        return Vec::new();
    }
    let mut needed: Vec<&str> = node.required_tests(nodes).collect();
    for delivery in node.used_deliveries() {
        needed.extend(delivery_tests(nodes, delivery, &[ACQUIRE, TRANSFER]));
    }
    needed
}

/// List the tests that do one of these operations with a delivery.
fn delivery_tests<'a>(
    nodes: &'a [Node],
    delivery: &'a str,
    operations: &'a [&str],
) -> impl Iterator<Item = &'a str> {
    nodes
        .iter()
        .filter(move |node| {
            node.delivery() == Some(delivery) && operations.contains(&node.operation.as_str())
        })
        .map(|node| node.id.as_str())
}

/// Add everything required, directly or indirectly, in list order.
///
/// What is downloaded again is also released again.
///
/// # Parameters
/// - `nodes`: tests of the plan.
/// - `wanted`: tests that have to run.
pub(crate) fn with_required(nodes: &[Node], wanted: &BTreeSet<String>) -> Result<Vec<String>> {
    let mut chosen: BTreeSet<&str> = BTreeSet::new();
    let mut waiting: Vec<&str> = wanted.iter().map(String::as_str).collect();
    while let Some(test) = waiting.pop() {
        if !chosen.insert(test) {
            continue;
        }
        let node = nodes
            .iter()
            .find(|node| node.id == test)
            .ok_or_else(|| format!("test {test:?} is not in the plan"))?;
        waiting.extend(needs(nodes, node));
        if node.operation == ACQUIRE
            && let Some(delivery) = node.delivery()
        {
            waiting.extend(delivery_tests(nodes, delivery, &[RELEASE]));
        }
    }
    Ok(nodes
        .iter()
        .filter(|node| chosen.contains(node.id.as_str()))
        .map(|node| node.id.clone())
        .collect())
}

/// Result of comparing the submissions of one student.
enum Comparison {
    /// Nothing changed. Some dates may be new.
    Same(Vec<(String, String)>),
    Changed,
}

/// Compare every submission that the run used. An error says why it is not possible.
fn compare_submissions(
    frozen: &FrozenPlan,
    current: &FrozenPlan,
    known: &Expedient,
    student: &Student,
    submissions: &dyn SubmissionInfo,
) -> Result<Comparison> {
    let mut dates = Vec::new();
    for (delivery, old_definition) in &frozen.deliveries {
        let used = delivery_tests(&frozen.nodes, delivery, &[ACQUIRE])
            .next()
            .is_some();
        let Some(definition) = current.deliveries.get(delivery).filter(|_| used) else {
            continue;
        };
        let old = serde_json::to_value(&known.assignment[delivery.as_str()])
            .map_err(|error| error.to_string())?;
        let record = known.availability.get(delivery);
        let had_copy = record.is_some_and(|record| record.available);
        let Some(new) = student.assignments.get(delivery) else {
            if had_copy {
                return Err("it is no longer assigned to the student".into());
            }
            continue;
        };
        let same_place = old_definition.kind == definition.kind
            && old["source"] == new.source
            && old["locator"] == new.locator
            && old["source_directory"].as_str() == new.source_directory.as_deref();
        let submission = Submission {
            source: &new.source,
            source_directory: new.source_directory.as_deref(),
            locator: &new.locator,
            directory: definition.kind == DeliveryKind::Directory,
        };
        if !had_copy {
            let missing = record.is_none_or(|record| {
                record
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with("missing"))
            });
            // Other failures left the test pending, so it is executed in any case.
            if missing && matches!(submissions.current(&submission), Ok(Some(_))) {
                // Without a record, the student had no assigned file or nothing was tried yet.
                if record.is_some() || old.is_null() {
                    return Ok(Comparison::Changed);
                }
            }
            continue;
        }
        let Some(record) = record else { continue };
        let state = submissions
            .current(&submission)?
            .ok_or("it is not in its place any more")?;
        if !same_place {
            return Ok(Comparison::Changed);
        }
        match content(record, &state, || submissions.sha256(&submission))? {
            Content::Same => {}
            Content::NewDate(date) => dates.push((delivery.clone(), date)),
            Content::Changed => return Ok(Comparison::Changed),
        }
    }
    Ok(Comparison::Same(dates))
}

enum Content {
    Same,
    NewDate(String),
    Changed,
}

/// Compare the content of a submission in the same place with the copy that the run used.
///
/// # Parameters
/// - `record`: what the run saved about its copy.
/// - `state`: what the source says now.
/// - `sha256`: calculates the digest, only if the rest is not enough.
fn content(
    record: &Availability,
    state: &SubmissionState,
    sha256: impl FnOnce() -> Result<Option<String>>,
) -> Result<Content> {
    let new_date = || match &state.modified_at {
        Some(date) if record.modified_at.as_ref() != Some(date) => Content::NewDate(date.clone()),
        _ => Content::Same,
    };
    if let (Some(old), Some(new)) = (&record.source_checksum, &state.checksum) {
        return Ok(if old == new {
            new_date()
        } else {
            Content::Changed
        });
    }
    if state.bytes.is_some() && record.bytes != state.bytes {
        return Ok(Content::Changed);
    }
    if record.modified_at.is_some() && record.modified_at == state.modified_at {
        return Ok(Content::Same);
    }
    Ok(if sha256()? == record.sha256 {
        new_date()
    } else {
        Content::Changed
    })
}

/// Submissions of the current project, in local folders or in Google Drive.
struct ProjectSubmissions {
    plan: Arc<FrozenPlan>,
    local: thot_delivery::LocalFilesystemAgent,
    cancel: Arc<AtomicBool>,
    /// Files of each Drive folder. One request serves the whole class.
    drive: RefCell<BTreeMap<String, Result<Vec<thot_delivery::drive::DeliveryInfo>>>>,
}

impl ProjectSubmissions {
    fn new(run: &Path, plan: Arc<FrozenPlan>, cancel: Arc<AtomicBool>) -> Result<Self> {
        let project: PathBuf = crate::sandbox_repository::on_demand::project_of(run)?;
        let limits = DeliveryLimits {
            max_bytes: plan.settings.delivery.max_bytes,
            max_files: plan.settings.delivery.max_files as usize,
        };
        Ok(Self {
            plan,
            local: thot_delivery::LocalFilesystemAgent::with_limits(&project, ".", &limits)?,
            cancel,
            drive: RefCell::default(),
        })
    }

    fn stop(&self) -> Stop {
        Stop::after(SUBMISSION_TIMEOUT, self.cancel.clone())
    }

    fn is_local(&self, submission: &Submission) -> bool {
        matches!(
            self.plan.sources.get(submission.source),
            Some(Source::Local { .. })
        )
    }

    fn drive_files(&self, source: &str) -> Result<Vec<thot_delivery::drive::DeliveryInfo>> {
        use thot_delivery::drive;
        let mut folders = self.drive.borrow_mut();
        folders
            .entry(source.to_owned())
            .or_insert_with(|| {
                let Some(Source::Drive { folder_url: url }) = self.plan.sources.get(source) else {
                    return Err(format!("source {source:?} is not a Drive folder"));
                };
                drive::parse_folder_url(url)
                    .and_then(|folder| drive::list(&folder, &mut drive::HostAuth::load(false)?))
                    .map_err(|error| error.reason)
            })
            .clone()
    }
}

impl SubmissionInfo for ProjectSubmissions {
    fn current(&self, submission: &Submission) -> Result<Option<SubmissionState>> {
        self.stop().check().map_err(|stopped| stopped.to_string())?;
        if self.is_local(submission) {
            return self
                .local
                .state(&self.plan.group, submission, &self.stop())
                .map_err(|error| error.reason);
        }
        let id = submission.locator.strip_prefix("gdrive:");
        Ok(self
            .drive_files(submission.source)?
            .into_iter()
            .find(|file| Some(file.provider_id.as_str()) == id)
            .map(|file| SubmissionState {
                bytes: Some(file.size_bytes),
                modified_at: file.modified_at,
                checksum: file.source_checksum,
            }))
    }

    fn sha256(&self, submission: &Submission) -> Result<Option<String>> {
        if !self.is_local(submission) {
            return Ok(None);
        }
        self.local
            .sha256(&self.plan.group, submission, &self.stop())
            .map(Some)
            .map_err(|error| error.reason)
    }
}

/// Warn about the manual reviews that the professor may have to repeat.
fn repeated_reviews(
    run: &Path,
    envelope: &Value,
    evidence: &[Expedient],
    retry: &RetryPlan,
) -> Result<Vec<String>> {
    let old = crate::grading::evaluation_plan(run)?;
    let new = serde_json::to_value(crate::planning::evaluation_plan_snapshot(envelope)?)
        .map_err(|error| error.to_string())?;
    let mut repeated: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for student in evidence {
        for check in crate::grading::reviews(student)?.keys() {
            let executed = items(&new["rules"]["checks"][check]["tests"])
                .iter()
                .any(|test| {
                    retry
                        .steps
                        .iter()
                        .any(|step| step.student == student.student_id && step.test == *test)
                });
            if executed || old["definition"]["checks"][check] != new["definition"]["checks"][check]
            {
                repeated
                    .entry(check.clone())
                    .or_default()
                    .push(&student.student_id);
            }
        }
    }
    Ok(repeated
        .into_iter()
        .map(|(check, students)| {
            format!(
                "the review of {check} has to be repeated if its tests give a new result or its definition changed: {}",
                students.join(", ")
            )
        })
        .collect())
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .ok_or_else(|| format!("the plan has an entry without {field}"))
}

#[cfg(test)]
mod tests;
