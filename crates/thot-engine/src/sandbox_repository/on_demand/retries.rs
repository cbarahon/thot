//! Changes of a finished run so that part of it is executed again.
use super::*;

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

/// Everything needed to change a run for a retry. It is saved before the first change, so that
/// an interrupted change can be finished when the run is opened again.
#[derive(Serialize, Deserialize)]
pub(super) struct PendingRetry {
    plan: serde_yaml::Value,
    record: RetryRecord,
    approval: serde_yaml::Value,
}

/// Message of a retry that the professor stopped before it began to execute tests.
const RETRY_CANCELLED: &str = "the retry was cancelled before it changed the run";

pub(super) const PENDING_RETRY: &str = "snapshots/pending-retry.yaml";

impl RunWriter {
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
    pub(super) fn abandon_retry(&mut self, error: Option<String>) -> Result<Acknowledgment> {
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
    pub(super) fn finish_retry(&self) -> Result<()> {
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
        let saved = SavedPlan::new(plan)?;
        for file in crate::planning::plan_files(&saved.plan)? {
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
            plan: serde_yaml::to_value(saved.document()).map_err(|error| error.to_string())?,
            approval: approval.map_err(|error| error.to_string())?,
        };
        self.yaml(PENDING_RETRY, &pending)?;
        self.apply_retry(pending)?;
        Ok(self.ack())
    }

    /// Apply a saved retry. Every step can be repeated without a different result.
    pub(super) fn apply_retry(&mut self, pending: PendingRetry) -> Result<()> {
        self.cache = None;
        let saved = SavedPlan::new(
            serde_json::to_value(&pending.plan).map_err(|error| error.to_string())?,
        )?;
        let retry = &pending.record.plan;
        self.save_plan_files(&saved.plan)?;
        let previous_rules = crate::grading::evaluation_plan(&self.path)?;
        let rules =
            serde_json::to_value(crate::planning::evaluation_plan_snapshot(saved.document())?)
                .map_err(|error| error.to_string())?;
        let digests = (
            saved.digest(),
            rules["digest"].as_str().ok_or("rules digest missing")?,
        );
        let mut known: BTreeMap<_, _> = expedients(&self.path)?
            .into_iter()
            .map(|student| (student.student_id.clone(), student))
            .collect();
        for row in &saved.plan.students {
            let id = row.student_id.as_str();
            let changed = retry.changed_submissions.contains(id);
            let mut student = known
                .remove(id)
                .filter(|_| !changed)
                .unwrap_or_else(|| Expedient::without_results(id));
            if !row.left_project {
                student.name = row.name.clone();
                student.email = row.email.clone();
                student.assignment = as_document(&row.assignments)?;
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
            let name = saved_student_folder(&self.path, id);
            let folder = self.path.join(&name);
            directory(&folder)?;
            self.yaml(&format!("{name}/runtime.yaml"), &student)?;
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
}
