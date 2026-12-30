//! State of a run and the plan that it executes.
use super::*;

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

/// Find a run of a project: the given one or the latest.
///
/// # Parameters
/// - `project`: project folder.
/// - `id`: run ID.
pub fn select(project: &Path, id: Option<&str>) -> Result<PathBuf> {
    if let Some(id) = id {
        if !valid_run_id(id) {
            return Err("invalid run ID".into());
        }
        let path = project.join("runs").join(id);
        read_status(&path)?;
        return Ok(path);
    }
    saved_runs(project)?
        .pop()
        .ok_or("this project has no runs yet; start one with thot run".into())
}

/// Find the latest run of one instance. Runs of other versions of Thot are not considered.
///
/// # Parameters
/// - `project`: project folder.
/// - `instance`: instance ID.
pub fn latest_of(project: &Path, instance: &str) -> Result<PathBuf> {
    saved_runs(project)?
        .into_iter()
        .rev()
        .find(|run| {
            read_status(run).is_ok_and(|status| status.group.as_deref() == Some(instance))
        })
        .ok_or_else(|| {
            format!(
                "instance {instance:?} has no runs; use the project folder to see those of other instances"
            )
        })
}

/// List the runs of a project, the oldest first.
fn saved_runs(project: &Path) -> Result<Vec<PathBuf>> {
    let runs = project.join("runs");
    let mut paths = Vec::new();
    let entries = match fs::read_dir(&runs) {
        // The first run creates the folder.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(paths),
        entries => io(entries)?,
    };
    for entry in entries {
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
    Ok(paths)
}

impl RunWriter {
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

    pub fn freeze(&mut self, plan: &CompiledPlan) -> Result<Acknowledgment> {
        plan.stage_files(&self.path.join(STAGED_PLAN))?;
        self.freeze_value(serde_yaml::to_value(plan).map_err(|error| error.to_string())?)
    }

    /// Copy the files of a plan from the staging folder to the run, after checking them.
    ///
    /// # Parameters
    /// - `plan`: plan that names the files.
    pub(super) fn save_plan_files(&self, plan: &FrozenPlan) -> Result<()> {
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
    pub(super) fn save_snapshots(&self, value: &serde_yaml::Value) -> Result<()> {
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
        let saved =
            SavedPlan::new(serde_json::to_value(&value).map_err(|error| error.to_string())?)?;
        self.save_plan_files(&saved.plan)?;
        self.yaml("snapshots/approvals.yaml", &Vec::<String>::new())?;
        self.save_snapshots(&value)?;
        let staged = self.path.join(STAGED_PLAN);
        if staged.exists() {
            io(fs::remove_dir_all(&staged))?;
        }
        for student in &saved.plan.students {
            self.save_expedient(
                Expedient {
                    nodes: BTreeMap::new(),
                    schema_version: "thot.expedient/v2".into(),
                    student_id: student.student_id.clone(),
                    name: student.name.clone(),
                    email: student.email.clone(),
                    assignment: as_document(&student.assignments)?,
                    availability: BTreeMap::new(),
                    tests: BTreeMap::new(),
                    evaluation: serde_yaml::Value::Null,
                },
                Change::Everything,
            )?;
        }
        self.status.group = Some(saved.plan.group.clone());
        self.persist_status()?;
        Ok(self.ack())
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

    pub fn record_approval(&self, approval: &impl Serialize) -> Result<()> {
        if self.status.state != State::AwaitingAuthorization {
            return Err("approval requires pending authorization".into());
        }
        self.yaml("snapshots/approvals.yaml", approval)
    }

    pub(super) fn persist_status(&mut self) -> Result<()> {
        self.status.updated_at = Utc::now();
        self.yaml("status.yaml", &self.status)
    }
}
