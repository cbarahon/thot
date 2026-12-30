//! Durable run storage and ordered student-facing expedient summaries for on-demand runs.
//! Acknowledgments are returned only after evidence, references and status are synced.
//!
//! [`RunWriter`] is the only one that writes in a run. Each module has the part of its methods
//! that works with one kind of data.
//! Author: Carlos; created 2026-12-12; last edited by Codex on 2026-12-15.
mod deliveries;
mod evidence;
mod files;
mod output;
mod ownership;
mod retries;
mod revisions;
mod status;
mod summary;

pub use deliveries::{AcquireRequest, Availability};
pub(crate) use deliveries::{Acquisition, Downloaded};
pub(crate) use evidence::saved_requirements;
pub use evidence::{
    Artifact, ArtifactCommit, Attempt, AttemptCommit, Expedient, NodeProgress, Stream, expedients,
    read_stream,
};
use evidence::{as_document, read_expedient, runtime_student_path, verify_stream};
pub use files::preflight;
use files::{atomic, directory, io, read_yaml, refresh, sync, writer_lock};
use output::{ShownOutputs, readable_yaml};
pub(crate) use ownership::require_no_resources;
use retries::PENDING_RETRY;
pub use retries::{Ended, retries};
pub(crate) use revisions::{
    ActiveEvaluationRevision, active_evaluation_revision, evaluation_revision_plan,
    expedients_at_revision, revision_roster,
};
use revisions::{evaluation_revision_student_path, read_expedient_revision};
pub use status::{State, Status, latest_of, project_of, read_status, select};
use summary::expedient_summary;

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

use thot_core::on_demand::frozen::{
    ACQUIRE, DeliveryKind, FrozenPlan, Node, RELEASE, SavedPlan, Source,
};
use thot_core::run_files::{
    RUN_PLAN_SCHEMA, ReasonCode, STATUS_SCHEMA, require_supported_schema, saved_student_folder,
    saved_test_folder, student_expedient_filename, valid_run_id,
};
pub use thot_core::run_files::{decode_id, encode_id};
use thot_core::sandbox_contracts::provider::{OwnedResource, SandboxProvider};
use thot_core::sandbox_protocol::MAX_NATIVE_MODULE_BYTES;

/// Folder, below the run, where the engine leaves the files of a plan until it is saved.
pub const STAGED_PLAN: &str = "runtime/staging/plan";

#[derive(Debug, Serialize)]
pub struct Acknowledgment {
    pub run_id: String,
    pub committed_attempts: usize,
}

/// Saved data kept in memory while a run is open, so that saving a result reads nothing else.
///
/// It is only a copy. `RunWriter::load` builds it again from the files when it is missing.
struct RunCache {
    plan: Arc<FrozenPlan>,
    evaluation_plan: serde_json::Value,
    active: Option<ActiveEvaluationRevision>,
    /// Students of the last regrading, if there was one.
    roster: Vec<serde_json::Value>,
    students: BTreeMap<String, Expedient>,
    /// Digest of the plan, once it has been checked.
    execution_digest: Option<String>,
    shown: ShownOutputs,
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
                plan: SavedPlan::new(read_yaml(&self.path.join("snapshots/effective-plan.yaml"))?)?
                    .plan,
                evaluation_plan: crate::grading::evaluation_plan(&self.path)?,
                roster: revision_roster(&self.path, active.as_ref())?.unwrap_or_default(),
                active,
                students,
                execution_digest: None,
                shown: ShownOutputs::default(),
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
        let digest = crate::recovery::frozen(&self.path)?.digest().to_owned();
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
    fn yaml(&self, relative: &str, value: &impl Serialize) -> Result<()> {
        atomic(
            &self.path.join(relative),
            serde_yaml::to_string(value)
                .map_err(|error| error.to_string())?
                .as_bytes(),
        )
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
    let plan = crate::test_plan::document(plan);
    writer.yaml("snapshots/effective-plan.yaml", &plan).unwrap();
    writer
        .yaml(
            "snapshots/evaluation-plan.yaml",
            &crate::planning::evaluation_plan_snapshot(&plan).unwrap(),
        )
        .unwrap();
    directory(&writer.path.join(student)).unwrap();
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
        .yaml(&format!("{student}/runtime.yaml"), &expedient)
        .unwrap();
    writer.transition(State::Running, None, None).unwrap();
    writer
}
use std::os::unix::fs::OpenOptionsExt;

#[cfg(test)]
mod tests;
