//! Grades: evaluation, reviews of the professor and regrading.
use super::*;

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

pub(super) fn evaluation_revision_student_path(
    run: &Path,
    revision: &str,
    student_id: &str,
) -> PathBuf {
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

pub(super) fn read_expedient_revision(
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

impl RunWriter {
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
            frozen.document(),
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
                || evaluation.execution_plan_digest != frozen.digest()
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
}
