//! Purpose: Coordinates delivery runs, database state, delivery discovery, and expedient cleanup.
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool, sqlite::SqlitePoolOptions};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;

use crate::{
    delivery_executor, project_context,
    students::import_project_students,
    vm_activity::{self, DeliveryInput, ProjectSnapshot, VmActivityRuntime},
};

const UNASSIGNED_DELIVERY_ID: &str = "__thot_unassigned__";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub run_id: String,
    pub project_id: String,
    pub created_at: String,
    pub delivery_directory: String,
    pub status: String,
    pub expedient_ids: Vec<String>,
    pub expedients: Vec<RunExpedientSummary>,
    pub error: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunExpedientSummary {
    pub expedient_id: String,
    pub student_id: Option<i64>,
    pub student_name: Option<String>,
    pub student_email: Option<String>,
    pub delivery_id: Option<String>,
    pub delivery_filename: Option<String>,
    /// Lifecycle state shown to users: pending, running, or finished.
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunChecksResponse {
    pub run_id: String,
    pub expedients_updated: usize,
    pub expedients: Vec<ExpedientChecksResult>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExpedientChecksResult {
    pub expedient_id: String,
    pub student_id: Option<i64>,
    pub checks: Vec<serde_json::Value>,
    pub rubrics: Vec<serde_json::Value>,
    pub evaluation: Vec<serde_json::Value>,
}

/// Metadata for a regular file stored in a test's artifacts directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpedientArtifactInfo {
    pub test_id: String,
    /// Path relative to the expedient report directory, suitable for the artifact API route.
    pub path: String,
    /// Path relative to the test's artifacts directory.
    pub relative_path: String,
    pub file_name: String,
    pub content_type: String,
    pub size_bytes: u64,
}

/// Artifact bytes and their response content type.
#[derive(Debug, Clone)]
pub struct ExpedientArtifactFile {
    pub content_type: String,
    pub bytes: Vec<u8>,
}

fn safe_report_relative_path(value: &str) -> Result<PathBuf, ServiceError> {
    let path = Path::new(value);
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(ServiceError::Invalid(format!(
            "invalid artifact path {value:?}"
        )));
    }
    Ok(path.to_path_buf())
}

fn collect_artifacts(
    report_root: &Path,
    directory: &Path,
    artifact_root: &Path,
    test_id: &str,
    artifacts: &mut Vec<ExpedientArtifactInfo>,
) -> Result<(), ServiceError> {
    let canonical_root =
        fs::canonicalize(report_root).map_err(|error| ServiceError::Internal(error.to_string()))?;
    let canonical_dir =
        fs::canonicalize(directory).map_err(|error| ServiceError::Internal(error.to_string()))?;
    if !canonical_dir.starts_with(&canonical_root) {
        return Ok(());
    }
    for entry in
        fs::read_dir(directory).map_err(|error| ServiceError::Internal(error.to_string()))?
    {
        let entry = entry.map_err(|error| ServiceError::Internal(error.to_string()))?;
        let metadata = entry
            .file_type()
            .map_err(|error| ServiceError::Internal(error.to_string()))?;
        if metadata.is_symlink() {
            continue;
        }
        let path = entry.path();
        if metadata.is_dir() {
            collect_artifacts(report_root, &path, artifact_root, test_id, artifacts)?;
        } else if metadata.is_file() {
            if matches!(
                path.file_name().and_then(|name| name.to_str()),
                Some("stdout.txt" | "stderr.txt" | "result.yaml")
            ) {
                continue;
            }
            let canonical = fs::canonicalize(&path)
                .map_err(|error| ServiceError::Internal(error.to_string()))?;
            if !canonical.starts_with(&canonical_root) {
                continue;
            }
            let relative = path
                .strip_prefix(artifact_root)
                .map_err(|error| ServiceError::Internal(error.to_string()))?;
            let full_relative = path
                .strip_prefix(report_root)
                .map_err(|error| ServiceError::Internal(error.to_string()))?;
            let relative_path = relative.to_string_lossy().replace('\\', "/");
            let path_string = full_relative.to_string_lossy().replace('\\', "/");
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let size_bytes = fs::metadata(&canonical)
                .map_err(|error| ServiceError::Internal(error.to_string()))?
                .len();
            artifacts.push(ExpedientArtifactInfo {
                test_id: test_id.to_owned(),
                path: path_string,
                relative_path,
                file_name,
                content_type: artifact_content_type(&path),
                size_bytes,
            });
        }
    }
    Ok(())
}

fn artifact_content_type(path: &Path) -> String {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/x-icon",
        "tga" => "image/x-tga",
        "pnm" | "ppm" | "pgm" | "pbm" => "image/x-portable-anymap",
        "qoi" => "image/qoi",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "txt" | "log" => "text/plain; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "py" => "text/x-python; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "ts" => "text/typescript; charset=utf-8",
        "rs" => "text/x-rust; charset=utf-8",
        "sh" | "bash" => "text/x-shellscript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "yaml" | "yml" => "application/yaml",
        "csv" => "text/csv; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
    .to_owned()
}

#[derive(Debug, Clone)]
struct StudentExpedientWork {
    expedient_id: String,
    student_id: i64,
    student_name: String,
    student_surname: Option<String>,
    student_email: String,
    student_external_id: String,
    delivery_id: Option<String>,
    delivery_filename: Option<String>,
    result_dir: PathBuf,
    report_path: PathBuf,
}

#[derive(Clone)]
pub struct DeliveryRunService {
    pool: SqlitePool,
    artifact_root: PathBuf,
    runtime: Arc<VmActivityRuntime>,
    create_gate: Arc<Mutex<()>>,
}

impl DeliveryRunService {
    pub async fn connect(
        database_url: &str,
        artifact_root: PathBuf,
        runtime: VmActivityRuntime,
    ) -> Result<Self, sqlx::Error> {
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(database_url)
            .await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS vm_activity_runs (run_id TEXT PRIMARY KEY, project_id TEXT NOT NULL, delivery_directory TEXT NOT NULL, status TEXT NOT NULL, expedient_ids TEXT NOT NULL DEFAULT '[]', error TEXT, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP)")
            .execute(&pool).await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS vm_activity_deliveries (delivery_id TEXT PRIMARY KEY, collection_ref TEXT NOT NULL, source_ref TEXT NOT NULL, content_sha256 TEXT NOT NULL, original_filename TEXT NOT NULL, byte_size INTEGER NOT NULL, UNIQUE(collection_ref, source_ref, content_sha256))")
            .execute(&pool).await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS vm_activity_expedients (expedient_id TEXT PRIMARY KEY, run_id TEXT NOT NULL, delivery_id TEXT NOT NULL, student_id INTEGER, report_path TEXT NOT NULL, status TEXT NOT NULL, FOREIGN KEY(run_id) REFERENCES vm_activity_runs(run_id), FOREIGN KEY(delivery_id) REFERENCES vm_activity_deliveries(delivery_id))")
            .execute(&pool).await?;
        let columns = sqlx::query("PRAGMA table_info(vm_activity_expedients)")
            .fetch_all(&pool)
            .await?;
        if !columns
            .iter()
            .any(|column| column.try_get::<String, _>("name").ok().as_deref() == Some("student_id"))
        {
            sqlx::query("ALTER TABLE vm_activity_expedients ADD COLUMN student_id INTEGER")
                .execute(&pool)
                .await?;
        }
        crate::project_context::ensure_schema(&pool).await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS student_assignments (student_id INTEGER PRIMARY KEY, delivery_id TEXT NOT NULL, match_score REAL, FOREIGN KEY(student_id) REFERENCES students(id) ON DELETE CASCADE, FOREIGN KEY(delivery_id) REFERENCES vm_activity_deliveries(delivery_id) ON DELETE CASCADE)")
            .execute(&pool).await?;
        sqlx::query("UPDATE vm_activity_runs SET status='interrupted_cleanup_pending' WHERE status IN ('queued','running','cancelling')").execute(&pool).await?;
        sqlx::query("UPDATE vm_activity_expedients SET status='interrupted_cleanup_pending' WHERE status='running'").execute(&pool).await?;
        Ok(Self {
            pool,
            artifact_root,
            runtime: Arc::new(runtime),
            create_gate: Arc::new(Mutex::new(())),
        })
    }

    pub async fn create_run(
        &self,
        project_path: String,
        delivery_directory: Option<String>,
    ) -> Result<RunRecord, ServiceError> {
        if !Path::new(&project_path).is_absolute() {
            return Err(ServiceError::Invalid(
                "project_path must be an absolute path to a project folder or supported project archive".into(),
            ));
        }
        let _guard = self.create_gate.lock().await;
        let active: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM vm_activity_runs WHERE status IN ('queued','running','cancelling')",
        )
        .fetch_one(&self.pool)
        .await?;
        if active > 0 {
            return Err(ServiceError::Conflict(
                "another delivery run is queued or running".into(),
            ));
        }
        let source_metadata = std::fs::symlink_metadata(&project_path).map_err(|error| {
            ServiceError::Invalid(format!("project source is unavailable: {error}"))
        })?;
        if source_metadata.file_type().is_symlink() {
            return Err(ServiceError::Invalid(
                "project source must not be a symlink".into(),
            ));
        }
        let canonical_source = Path::new(&project_path).canonicalize().map_err(|error| {
            ServiceError::Invalid(format!("cannot resolve project source: {error}"))
        })?;
        let project_id = vm_activity::project_identifier_for_path(&canonical_source)
            .map_err(ServiceError::Invalid)?;
        let project_root = if source_metadata.is_dir() {
            canonical_source.clone()
        } else {
            self.artifact_root.join("projects").join(&project_id)
        };
        std::fs::create_dir_all(&project_root).map_err(|error| {
            ServiceError::Internal(format!("cannot create project run root: {error}"))
        })?;
        let project_root = project_root.canonicalize().map_err(|error| {
            ServiceError::Internal(format!("cannot resolve project run root: {error}"))
        })?;
        // `results/` is the professor-facing archive: each execution is a
        // date-readable folder and each student's evidence is self-contained.
        let runs_root = project_root.join("results");
        match fs::symlink_metadata(&runs_root) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(ServiceError::Invalid(
                    "project results path must be a real directory, not a symlink".into(),
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&runs_root).map_err(|error| {
                    ServiceError::Internal(format!(
                        "cannot create project results directory: {error}"
                    ))
                })?;
            }
            Err(error) => {
                return Err(ServiceError::Internal(format!(
                    "cannot inspect project results directory: {error}"
                )));
            }
        }
        let canonical_runs_root = runs_root.canonicalize().map_err(|error| {
            ServiceError::Internal(format!("cannot resolve project results directory: {error}"))
        })?;
        if canonical_runs_root.parent() != Some(project_root.as_path()) {
            return Err(ServiceError::Invalid(
                "project results directory resolves outside the project root".into(),
            ));
        }
        let now = chrono::Utc::now();
        let created_at = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let timestamp = now.format("%Y-%m-%d-%H-%M-%S").to_string();
        let base_run_id = format!("run_{timestamp}");
        let mut collision = 0_u32;
        let run_id = loop {
            let candidate = if collision == 0 {
                base_run_id.clone()
            } else {
                format!("{base_run_id}-{collision:02}")
            };
            let in_database: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM vm_activity_runs WHERE run_id=?")
                    .bind(&candidate)
                    .fetch_one(&self.pool)
                    .await?;
            let candidate_path = canonical_runs_root.join(&candidate);
            if in_database == 0 && fs::symlink_metadata(&candidate_path).is_err() {
                break candidate;
            }
            collision += 1;
        };
        let run_root = canonical_runs_root.join(&run_id);
        let snapshot_dir = self.artifact_root.join("project-snapshots").join(&run_id);
        let snapshot = vm_activity::load_project(Path::new(&project_path), &snapshot_dir)
            .await
            .map_err(ServiceError::Invalid)?;
        let warnings = crate::project_config::configuration_warnings(
            snapshot.configuration.rubrics_multiplier,
            snapshot.configuration.evaluation_multiplier,
        );
        for warning in &warnings {
            tracing::warn!(%warning, "project scoring configuration warning");
        }
        project_context::activate(
            &self.pool,
            &snapshot.project_id,
            &snapshot.configuration.activity_name,
            &snapshot.archive_path,
            Some(&snapshot.sha256),
        )
        .await
        .map_err(|error| ServiceError::Internal(error.to_string()))?;
        if let Some((students, malformed)) =
            crate::student_csv::load_project_students(&snapshot.extracted_root)
                .map_err(ServiceError::Invalid)?
        {
            let (imported, discarded, rejected) =
                import_project_students(&self.pool, &snapshot.project_id, students).await?;
            tracing::info!(project_id = %snapshot.project_id, imported, discarded, malformed_rows = malformed.len(), "imported project roster");
            for (row, reason) in malformed {
                tracing::warn!(project_id = %snapshot.project_id, row, %reason, "skipped malformed project student CSV row");
            }
            for rejected in rejected {
                tracing::warn!(project_id = %snapshot.project_id, row = ?rejected.row, %rejected.reason, "rejected project student record");
            }
        }
        let source = crate::delivery_source::DeliverySource::new(
            &snapshot.configuration,
            &snapshot.archive_parent,
            delivery_directory.as_deref().map(Path::new),
            self.runtime.max_ova_bytes,
        )
        .map_err(ServiceError::Invalid)?;
        let selected = source.label().to_owned();
        let uses_vm_ports = snapshot.configuration.tests.iter().any(|test| {
            test.test_ref.starts_with("VirtualBox/") || test.test_ref == "ssh/get_host_info"
        });
        if uses_vm_ports && snapshot.configuration.concurrency > 1 {
            return Err(ServiceError::Invalid(
                "concurrency greater than one is not supported for projects using shared VirtualBox or SSH forwarding ports".into(),
            ));
        }
        let mut inputs = source.inventory().await.map_err(ServiceError::Invalid)?;
        let uses_virtualbox_agent = snapshot
            .configuration
            .tests
            .iter()
            .any(|test| test.test_ref.starts_with("VirtualBox/"));
        let (vbox_version, agent_manifest) = if uses_virtualbox_agent && !inputs.is_empty() {
            let capabilities = crate::tests::virtualbox::preflight()
                .await
                .map_err(ServiceError::Invalid)?;
            for test in snapshot
                .configuration
                .tests
                .iter()
                .filter(|test| test.test_ref.starts_with("VirtualBox/"))
            {
                if !capabilities.tests.contains(&test.test_ref) {
                    return Err(ServiceError::Invalid(format!(
                        "configured test {:?} is not supported by the VirtualBox agent",
                        test.test_ref
                    )));
                }
            }
            let label = format!("{} {}", capabilities.agent_id, capabilities.agent_version);
            let metadata = serde_json::json!({
                "agent_id": capabilities.agent_id,
                "agent_version": capabilities.agent_version,
                "protocol_version": capabilities.protocol_version,
                "host_version": capabilities.host_version,
            });
            (label, metadata)
        } else {
            ("not used".to_owned(), serde_json::Value::Null)
        };
        let mut inventory = Vec::with_capacity(inputs.len());
        for input in &mut inputs {
            let delivery_id = register_delivery(&self.pool, &input.input).await?;
            input.input.delivery_id = delivery_id.clone();
            inventory.push((delivery_id, input.input.filename.clone()));
        }
        crate::assignments::replace_project_deliveries(
            &self.pool,
            &snapshot.project_id,
            &inventory,
        )
        .await?;
        if let Some(assignments) =
            crate::assignments::load_project_assignments_file(&snapshot.extracted_root)
                .map_err(ServiceError::Invalid)?
        {
            crate::assignments::replace_project_assignments(
                &self.pool,
                &snapshot.project_id,
                &assignments,
            )
            .await
            .map_err(|error| match error {
                crate::assignments::AssignmentError::Invalid(message) => {
                    ServiceError::Invalid(message)
                }
                crate::assignments::AssignmentError::Storage(error) => {
                    ServiceError::Internal(format!("cannot import project assignments: {error}"))
                }
                crate::assignments::AssignmentError::Project(error) => {
                    ServiceError::Internal(format!("cannot resolve project assignments: {error}"))
                }
            })?;
        }

        let student_ids = sqlx::query_scalar::<_, i64>(
            "SELECT student_id FROM project_students WHERE project_id=? ORDER BY student_id",
        )
        .bind(&snapshot.project_id)
        .fetch_all(&self.pool)
        .await?;
        if student_ids.is_empty() {
            return Err(ServiceError::Invalid(
                "the project has no students; import a roster before assigning deliveries and creating a run".into(),
            ));
        }
        let resource_assignments = sqlx::query_scalar::<_, String>(
            "SELECT assignments_json FROM project_assignment_resources WHERE project_id=?",
        )
        .bind(&snapshot.project_id)
        .fetch_optional(&self.pool)
        .await?;
        let assignment_rows = if let Some(serialized) = resource_assignments {
            let document: serde_json::Value =
                serde_json::from_str(&serialized).map_err(|error| {
                    ServiceError::Invalid(format!(
                        "saved assignment resources are invalid: {error}"
                    ))
                })?;
            document
                .get("assignments")
                .and_then(serde_json::Value::as_array)
                .cloned()
                .ok_or_else(|| {
                    ServiceError::Invalid("saved assignments have no assignments array".into())
                })?
        } else {
            crate::assignments::load_project_assignments_file(&snapshot.extracted_root)
                .map_err(ServiceError::Invalid)?
                .unwrap_or_default()
        };
        let students = sqlx::query_as::<_, (i64, String, Option<String>, String, String, Option<String>, Option<String>, Option<String>, String, Option<String>, Option<String>)>(
            "SELECT ps.student_id, ps.name, ps.surname, ps.email, ps.external_id, ps.group_name, ps.center, ps.birth_date, ps.properties_json, pa.delivery_id, d.original_filename FROM project_students ps LEFT JOIN project_assignments pa ON pa.project_id=ps.project_id AND pa.student_id=ps.student_id LEFT JOIN vm_activity_deliveries d ON d.delivery_id=pa.delivery_id WHERE ps.project_id=? ORDER BY ps.student_id",
        )
        .bind(&snapshot.project_id)
        .fetch_all(&self.pool)
        .await?;
        let has_unassigned_students = students.iter().any(|student| student.9.is_none());
        std::fs::create_dir_all(run_root.join("snapshot")).map_err(|error| {
            ServiceError::Internal(format!("cannot create run snapshot directory: {error}"))
        })?;
        crate::project_archive::snapshot_project_directory(
            &snapshot.extracted_root,
            &run_root.join("snapshot").join("project"),
            &[],
        )
        .map_err(ServiceError::Invalid)?;
        let mut student_work = Vec::with_capacity(students.len());
        let mut used_student_directories = std::collections::HashSet::new();
        for (
            student_id,
            student_name,
            student_surname,
            student_email,
            student_external_id,
            group_name,
            center,
            birth_date,
            properties_json,
            delivery_id,
            delivery_filename,
        ) in students
        {
            let properties = serde_json::from_str(&properties_json).map_err(|error| {
                ServiceError::Internal(format!("stored student properties are invalid: {error}"))
            })?;
            let roster = thot_core::StudentInput {
                source_row: None,
                name: student_name.clone(),
                surname: student_surname.clone(),
                email: student_email.clone(),
                external_id: Some(student_external_id.clone()),
                group_name,
                center,
                birth_date,
                properties,
            };
            let _student_context =
                crate::student_context::join_student_from_assignment_rows_with_delivery(
                    &roster,
                    &assignment_rows,
                    delivery_filename.as_deref(),
                )
                .map_err(|error| ServiceError::Invalid(error.to_string()))?;
            let base = format!(
                "{}-{run_id}",
                expedient_external_id_component(&student_external_id)
            );
            let mut expedient_id = base.clone();
            let mut collision = 1_u32;
            while sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM vm_activity_expedients WHERE expedient_id=?",
            )
            .bind(&expedient_id)
            .fetch_one(&self.pool)
            .await?
                > 0
            {
                expedient_id = format!("{base}-{collision:02}");
                collision += 1;
            }
            let base_student_directory = student_directory_component(&student_external_id);
            let mut student_directory = base_student_directory.clone();
            let mut suffix = 0_u32;
            while !used_student_directories.insert(student_directory.clone()) {
                suffix += 1;
                student_directory = if suffix == 1 {
                    format!("{base_student_directory}-{student_id}")
                } else {
                    format!("{base_student_directory}-{student_id}-{suffix}")
                };
            }
            let student_dir = run_root.join(student_directory);
            std::fs::create_dir_all(&student_dir).map_err(|error| {
                ServiceError::Internal(format!("cannot create student result directory: {error}"))
            })?;
            let report_path = student_dir.join("expedient.yaml");
            student_work.push(StudentExpedientWork {
                expedient_id,
                student_id,
                student_name,
                student_surname,
                student_email,
                student_external_id,
                delivery_id,
                delivery_filename,
                result_dir: student_dir,
                report_path,
            });
        }
        let expedient_ids = student_work
            .iter()
            .map(|work| work.expedient_id.clone())
            .collect::<Vec<_>>();
        let exp_data = serde_json::to_string(&expedient_ids).unwrap_or_else(|_| "[]".into());
        let mut transaction = self.pool.begin().await?;
        if has_unassigned_students {
            // The expedient table references deliveries with a foreign key. Keep a reserved row
            // only while a run needs to represent students without a delivery.
            sqlx::query("INSERT OR IGNORE INTO vm_activity_deliveries(delivery_id,collection_ref,source_ref,content_sha256,original_filename,byte_size) VALUES(?,?,?,?,?,0)")
                .bind(UNASSIGNED_DELIVERY_ID)
                .bind("__thot_internal__")
                .bind("__unassigned__")
                .bind("__thot_internal__")
                .bind("unassigned")
                .execute(&mut *transaction)
                .await?;
        }
        sqlx::query("INSERT INTO vm_activity_runs(run_id,project_id,delivery_directory,status,expedient_ids,created_at) VALUES(?,?,?,?,?,?)")
            .bind(&run_id).bind(&snapshot.project_id).bind(selected.clone()).bind("queued").bind(exp_data).bind(&created_at).execute(&mut *transaction).await?;
        for work in &student_work {
            sqlx::query("INSERT INTO vm_activity_expedients(expedient_id,run_id,delivery_id,student_id,report_path,status) VALUES(?,?,?,?,?,?)")
                .bind(&work.expedient_id)
                .bind(&run_id)
                .bind(work.delivery_id.as_deref().unwrap_or(UNASSIGNED_DELIVERY_ID))
                .bind(work.student_id)
                .bind(work.report_path.display().to_string())
                .bind("pending")
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;
        let expedients = student_work
            .iter()
            .map(|work| RunExpedientSummary {
                expedient_id: work.expedient_id.clone(),
                student_id: Some(work.student_id),
                student_name: Some(work.student_name.clone()),
                student_email: Some(work.student_email.clone()),
                delivery_id: work.delivery_id.clone(),
                delivery_filename: work.delivery_filename.clone(),
                status: "pending".into(),
            })
            .collect();
        let record = RunRecord {
            run_id: run_id.clone(),
            project_id: snapshot.project_id.clone(),
            created_at: created_at.clone(),
            delivery_directory: selected.clone(),
            status: "queued".into(),
            expedient_ids,
            expedients,
            error: None,
            warnings,
        };
        let manifest = serde_json::json!({
            "schema_version": 1,
            "run_id": record.run_id.clone(),
            "project_id": record.project_id.clone(),
            "project_source": snapshot.archive_path.display().to_string(),
            "status": "queued",
            "started_at": record.created_at.clone(),
            "finished_at": null,
            "project_configuration_file": crate::project_config::configuration_file(&snapshot.extracted_root)
                .ok()
                .and_then(|path| path.strip_prefix(&snapshot.extracted_root).ok().map(|relative| relative.to_string_lossy().into_owned())),
            "project_configuration_sha256": snapshot.configuration_sha256.clone(),
            "project_snapshot_sha256": snapshot.sha256,
            "engine_version": env!("CARGO_PKG_VERSION"),
            "agent": agent_manifest,
            "submissions": inputs.iter().map(|candidate| serde_json::json!({
                "submission_id": candidate.input.delivery_id,
                "filename": candidate.input.filename,
                "sha256": candidate.input.sha256,
                "size_bytes": candidate.input.size,
                "delivery": candidate.info,
            })).collect::<Vec<_>>(),
            "expedient_ids": record.expedient_ids.clone(),
            "tests_root": "tests",
            "expedients_root": "expedients",
        });
        crate::test_result_store::persist_report(&run_root.join("run.yaml"), &manifest).map_err(
            |error| ServiceError::Internal(format!("cannot write run manifest: {error}")),
        )?;
        let service = self.clone();
        let background_run_id = record.run_id.clone();
        tokio::spawn(async move {
            service
                .execute_run(
                    background_run_id,
                    run_root,
                    snapshot,
                    vbox_version,
                    (source, inputs),
                    student_work,
                )
                .await;
        });
        Ok(record)
    }

    async fn execute_run(
        &self,
        run_id: String,
        run_root: PathBuf,
        project: ProjectSnapshot,
        vbox_version: String,
        (source, inputs): (
            crate::delivery_source::DeliverySource,
            Vec<crate::delivery_source::Candidate>,
        ),
        students: Vec<StudentExpedientWork>,
    ) {
        let _ = sqlx::query(
            "UPDATE vm_activity_runs SET status='running' WHERE run_id=? AND status='queued'",
        )
        .bind(&run_id)
        .execute(&self.pool)
        .await;
        let manifest_path = run_root.join("run.yaml");
        if let Ok(mut manifest) = crate::test_result_store::read_report(&manifest_path) {
            manifest["status"] = serde_json::json!("running");
            manifest["started_at"] = serde_json::json!(chrono::Utc::now().to_rfc3339());
            let _ = crate::test_result_store::persist_report(&manifest_path, &manifest);
        }
        struct DeliveryWork {
            input: DeliveryInput,
            info: thot_delivery::DeliveryInfo,
            students: Vec<StudentExpedientWork>,
            report_dir: PathBuf,
            skipped_tests: std::collections::HashSet<String>,
        }
        let mut inputs_by_id = inputs
            .into_iter()
            .map(|candidate| (candidate.input.delivery_id.clone(), candidate))
            .collect::<HashMap<_, _>>();
        let mut students_by_delivery = BTreeMap::<String, Vec<StudentExpedientWork>>::new();
        let mut unassigned_students = Vec::new();
        for student in students {
            if let Some(delivery_id) = student.delivery_id.as_deref() {
                students_by_delivery
                    .entry(delivery_id.to_owned())
                    .or_default()
                    .push(student);
            } else {
                unassigned_students.push(student);
            }
        }
        let mut had_errors = false;
        for student in unassigned_students {
            let report = unassigned_expedient_report(&project, &run_id, &student);
            if let Err(error) =
                crate::test_result_store::persist_report(&student.report_path, &report)
            {
                tracing::error!(%error, expedient_id = %student.expedient_id, "could not persist unassigned student expedient");
                had_errors = true;
            }
            if let Err(error) = sqlx::query(
                "UPDATE vm_activity_expedients SET status='finished', report_path=? WHERE expedient_id=?",
            )
            .bind(student.report_path.display().to_string())
            .bind(&student.expedient_id)
            .execute(&self.pool)
            .await
            {
                tracing::error!(%error, expedient_id = %student.expedient_id, "could not finish unassigned student expedient");
                had_errors = true;
            }
        }
        let expected_delivery_count = students_by_delivery.len();
        let mut work_items = Vec::with_capacity(expected_delivery_count);
        for (delivery_id, mut assigned_students) in students_by_delivery {
            assigned_students.sort_by_key(|student| student.student_id);
            let Some(input) = inputs_by_id.remove(&delivery_id) else {
                tracing::error!(%delivery_id, "assigned delivery disappeared before execution");
                continue;
            };
            let report_dir = assigned_students[0].result_dir.clone();
            let external_ids = assigned_students
                .iter()
                .map(|student| student.student_external_id.clone())
                .collect::<Vec<_>>();
            let skipped_tests = match crate::csv_import::tests_to_skip_for_students(
                &project.configuration,
                &project.extracted_root,
                &external_ids,
                assigned_students[0]
                    .delivery_filename
                    .as_deref()
                    .unwrap_or_default(),
            ) {
                Ok(tests) => tests,
                Err(error) => {
                    tracing::error!(%error, %delivery_id, "could not prepare imported test overrides");
                    had_errors = true;
                    std::collections::HashSet::new()
                }
            };
            work_items.push(DeliveryWork {
                input: input.input,
                info: input.info,
                students: assigned_students,
                report_dir,
                skipped_tests,
            });
        }
        had_errors |= work_items.len() != expected_delivery_count;
        let concurrency = project.configuration.concurrency.max(1);
        let outcomes = stream::iter(work_items)
            .map(|mut work| {
                let service = self;
                let source = source.clone();
                let run_id = run_id.clone();
                let project = project.clone();
                let vbox_version = vbox_version.clone();
                async move {
                if !service.run_accepts_work(&run_id).await {
                    return false;
                }
                if let Err(error) = sqlx::query("UPDATE vm_activity_expedients SET status='running' WHERE run_id=? AND delivery_id=? AND status='pending'")
                    .bind(&run_id).bind(&work.input.delivery_id).execute(&service.pool).await
                {
                    tracing::error!(%error, delivery_id = %work.input.delivery_id, "could not mark student expedients running");
                    return true;
                }
                let retained = async {
                    if work.info.size_bytes == 0 || work.info.size_bytes > service.runtime.max_ova_bytes {
                        return Err(format!("OVA size {} is outside the configured limit", work.info.size_bytes));
                    }
                    let acquired = source.acquire(work.info.clone(), &work.report_dir).await?;
                    work.input.source = acquired.delivery.path.clone();
                    work.input.sha256 = Some(acquired.delivery.sha256.clone());
                    work.input.estimated_import_bytes = vm_activity::inspect_ova(
                        &work.input.source, work.input.size, service.runtime.max_ova_bytes,
                    )?;
                    vm_activity::retain_source(&service.runtime, &work.input).await
                }.await;
                match retained {
                    Ok(path) => work.input.source = path,
                    Err(error) => {
                        work.input.source = work.input.original_source.clone();
                        work.input.validation_error = Some(error);
                    }
                }
                let execution_expedient_id = work.students[0].expedient_id.clone();
                let execution_report_path = work.students[0].report_path.clone();
                let report = delivery_executor::execute_delivery(
                    &service.runtime,
                    &project,
                    &vbox_version,
                    &run_id,
                    &execution_expedient_id,
                    &work.input,
                    &work.skipped_tests,
                    &work.report_dir,
                    &execution_report_path,
                ).await;
                let result_status = report["overall_status"].as_str().unwrap_or("completed_with_errors");
                let mut copy_failed = false;
                for student in &work.students {
                    let student_dir = student.report_path.parent().unwrap_or(&work.report_dir);
                    if student_dir != work.report_dir
                        && let Err(error) = replicate_test_records(&work.report_dir, student_dir, &report)
                    {
                        tracing::error!(%error, expedient_id = %student.expedient_id, "could not copy shared delivery test artifacts");
                        copy_failed = true;
                    }
                    let mut student_report = report.clone();
                    student_report["schema_version"] = serde_json::json!(3);
                    student_report["expedient_id"] = serde_json::json!(student.expedient_id);
                    student_report["student"] = serde_json::json!({
                        "student_id": student.student_id,
                        "name": student.student_name,
                        "surname": student.student_surname,
                        "email": student.student_email,
                        "external_id": student.student_external_id
                    });
                    // The joined context is execution input, not a report payload. Persisting
                    // the complete object here would disclose unused roster attributes (and
                    // potentially private URLs) through report and archive APIs. Selected
                    // values and their origins belong in per-attempt binding evidence once
                    // this legacy executor supports native bindings.
                    student_report["source"]["delivery"] = serde_json::json!(work.info);
                    student_report["delivery_id"] = serde_json::json!(student.delivery_id);
                    student_report["delivery_filename"] = serde_json::json!(student.delivery_filename);
                    student_report["shared_delivery_execution"] = serde_json::json!(work.students.len() > 1);
                    if let Err(error) = crate::csv_import::apply_test_imports(
                        &project.configuration,
                        &project.extracted_root,
                        &student.student_external_id,
                        &mut student_report,
                    ) {
                        student_report["csv_import_error"] = serde_json::json!(error);
                        copy_failed = true;
                    }
                    if let Err(error) = crate::test_result_store::persist_report(&student.report_path, &student_report) {
                        tracing::error!(%error, expedient_id = %student.expedient_id, "could not persist student expedient report");
                        copy_failed = true;
                    }
                    if student_report["overall_status"] == "completed_with_errors" {
                        copy_failed = true;
                    }
                    if let Err(error) = sqlx::query("UPDATE vm_activity_expedients SET status='finished', report_path=? WHERE expedient_id=?")
                        .bind(student.report_path.display().to_string())
                        .bind(&student.expedient_id)
                        .execute(&service.pool)
                        .await
                    {
                        tracing::error!(%error, expedient_id = %student.expedient_id, "could not save student expedient status");
                        copy_failed = true;
                    }
                }
                result_status != "completed" || copy_failed
                }
            })
            .buffer_unordered(concurrency)
            .collect::<Vec<_>>()
            .await;
        had_errors |= outcomes.into_iter().any(|failed| failed);
        let grading_plan = crate::delivery_executor::grading_plan(&project.configuration);
        if !project.configuration.checks.is_empty()
            || !project.configuration.rubrics.is_empty()
            || !project.configuration.evaluation.is_empty()
        {
            if let Err(error) = self
                .evaluate_saved_run_checks(
                    &run_id,
                    &project.configuration.checks,
                    &project.configuration.rubrics,
                    &project.configuration.evaluation,
                    &project.configuration.tests,
                    &project.extracted_root,
                    project.configuration.rubrics_multiplier,
                    project.configuration.evaluation_multiplier,
                    project.configuration.not_delivered_mark,
                    &grading_plan,
                )
                .await
            {
                tracing::error!(%error, %run_id, "could not evaluate run checks");
                had_errors = true;
            }
        }
        let final_status = if self
            .get_run(&run_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|r| matches!(r.status.as_str(), "cancelled" | "cancelling"))
        {
            "cancelled"
        } else if had_errors {
            "completed_with_errors"
        } else {
            "completed"
        };
        let _ = sqlx::query(
            "UPDATE vm_activity_runs SET status=? WHERE run_id=? AND status!='cancelled'",
        )
        .bind(final_status)
        .bind(&run_id)
        .execute(&self.pool)
        .await;
        let manifest_path = run_root.join("run.yaml");
        if let Ok(mut manifest) = crate::test_result_store::read_report(&manifest_path) {
            manifest["status"] = serde_json::json!(final_status);
            manifest["finished_at"] = serde_json::json!(chrono::Utc::now().to_rfc3339());
            let _ = crate::test_result_store::persist_report(&manifest_path, &manifest);
        }
    }

    async fn run_accepts_work(&self, run_id: &str) -> bool {
        sqlx::query_scalar::<_, String>("SELECT status FROM vm_activity_runs WHERE run_id=?")
            .bind(run_id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
            .is_some_and(|status| !matches!(status.as_str(), "cancelled" | "cancelling"))
    }

    pub async fn get_run(&self, run_id: &str) -> Result<Option<RunRecord>, ServiceError> {
        let row = sqlx::query_as::<_, (String,String,String,String,String,String,Option<String>)>("SELECT run_id, project_id, created_at, delivery_directory, status, expedient_ids, error FROM vm_activity_runs WHERE run_id = ?")
            .bind(run_id).fetch_optional(&self.pool).await?;
        let Some((run_id, project_id, created_at, delivery_directory, status, ids, error)) = row
        else {
            return Ok(None);
        };
        let expedient_ids = serde_json::from_str(&ids).unwrap_or_default();
        let expedients = self.list_run_expedients(&run_id).await?;
        Ok(Some(RunRecord {
            run_id,
            project_id,
            created_at,
            delivery_directory,
            status,
            expedient_ids,
            expedients,
            error,
            warnings: Vec::new(),
        }))
    }

    pub async fn active_run_exists(&self) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM vm_activity_runs WHERE status IN ('queued','running','cancelling'))")
            .fetch_one(&self.pool).await
    }

    pub async fn list_runs(&self) -> Result<Vec<RunRecord>, ServiceError> {
        let rows = sqlx::query_as::<_, (String,String,String,String,String,String,Option<String>)>(
            "SELECT run_id, project_id, created_at, delivery_directory, status, expedient_ids, error FROM vm_activity_runs ORDER BY created_at DESC, run_id DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut runs = Vec::with_capacity(rows.len());
        for (run_id, project_id, created_at, delivery_directory, status, ids, error) in rows {
            runs.push(RunRecord {
                expedients: self.list_run_expedients(&run_id).await?,
                run_id,
                project_id,
                created_at,
                delivery_directory,
                status,
                expedient_ids: serde_json::from_str(&ids).unwrap_or_default(),
                error,
                warnings: Vec::new(),
            });
        }
        Ok(runs)
    }

    /// Return compact run-level report rows for the presentation clients.
    pub async fn report_runs(&self) -> Result<serde_json::Value, ServiceError> {
        crate::report::runs(&self.pool, &self.artifact_root).await
    }

    /// Return summary, test-matrix, or check-matrix rows for one run.
    pub async fn report_deliveries(
        &self,
        run_id: Option<&str>,
        view: &str,
    ) -> Result<serde_json::Value, ServiceError> {
        crate::report::deliveries(&self.pool, &self.artifact_root, run_id, view).await
    }

    /// Return per-test outcomes and execution-time summaries for one run.
    pub async fn report_test_stats(
        &self,
        run_id: Option<&str>,
    ) -> Result<serde_json::Value, ServiceError> {
        crate::report::test_stats(&self.pool, &self.artifact_root, run_id).await
    }

    /// Return per-check outcomes and evaluation-time summaries for one run.
    pub async fn report_checks_stats(
        &self,
        run_id: Option<&str>,
    ) -> Result<serde_json::Value, ServiceError> {
        crate::report::checks_stats(&self.pool, &self.artifact_root, run_id).await
    }

    /// Return per-rubric score distributions and calculation-time summaries for one run.
    pub async fn report_rubric_stats(
        &self,
        run_id: Option<&str>,
    ) -> Result<serde_json::Value, ServiceError> {
        crate::report::rubric_stats(&self.pool, &self.artifact_root, run_id).await
    }

    /// Return expedient-by-test, expedient-by-check, and expedient-by-rubric matrices.
    pub async fn report_expedients(
        &self,
        run_id: Option<&str>,
    ) -> Result<serde_json::Value, ServiceError> {
        crate::report::expedient_matrices(&self.pool, &self.artifact_root, run_id).await
    }

    /// Re-evaluate configured checks against saved test results for a finished run.
    pub async fn run_checks(
        &self,
        requested_run_id: Option<&str>,
        requested_project_path: Option<&str>,
    ) -> Result<Option<RunChecksResponse>, ServiceError> {
        let _guard = self.create_gate.lock().await;
        let run = if let Some(run_id) = requested_run_id {
            sqlx::query_as::<_, (String, String, String)>(
                "SELECT run_id, status, project_id FROM vm_activity_runs WHERE run_id=?",
            )
            .bind(run_id)
            .fetch_optional(&self.pool)
            .await?
        } else {
            sqlx::query_as::<_, (String, String, String)>(
                "SELECT run_id, status, project_id FROM vm_activity_runs WHERE status NOT IN ('queued','running','cancelling') ORDER BY created_at DESC, run_id DESC LIMIT 1",
            )
            .fetch_optional(&self.pool)
            .await?
        };
        let Some((run_id, status, project_id)) = run else {
            if requested_run_id.is_some() {
                return Ok(None);
            }
            return Err(ServiceError::Invalid(
                "there is no finished run to check; specify a RUN_ID or run tests first".into(),
            ));
        };
        if matches!(status.as_str(), "queued" | "running" | "cancelling") {
            return Err(ServiceError::Conflict(format!(
                "cannot run checks for run {run_id:?} while its tests are still running"
            )));
        }

        if let Some(project_path) = requested_project_path {
            let candidate_id =
                crate::vm_activity::project_identifier_for_path(Path::new(project_path))
                    .map_err(ServiceError::Invalid)?;
            if candidate_id != project_id {
                return Err(ServiceError::Invalid(format!(
                    "project path does not match run {run_id:?}"
                )));
            }
        }
        let report_path = sqlx::query_scalar::<_, String>(
            "SELECT report_path FROM vm_activity_expedients WHERE run_id=? ORDER BY expedient_id LIMIT 1",
        )
        .bind(&run_id)
        .fetch_optional(&self.pool)
        .await?;
        let run_snapshot_project = report_path
            .as_deref()
            .and_then(|path| Path::new(path).parent()?.parent())
            .map(|run_root| run_root.join("snapshot").join("project"));
        let legacy_snapshot_project = self
            .artifact_root
            .join("project-snapshots")
            .join(&run_id)
            .join("project");
        let snapshot_project_root = run_snapshot_project
            .filter(|path| path.is_dir())
            .unwrap_or(legacy_snapshot_project);
        let configuration_path = crate::project_config::configuration_file(&snapshot_project_root)
            .map_err(|error| {
                ServiceError::Internal(format!(
                    "project configuration snapshot for run {run_id:?} is unavailable: {error}"
                ))
            })?;
        let metadata = fs::symlink_metadata(&configuration_path).map_err(|error| {
            ServiceError::Internal(format!(
                "project configuration for run {run_id:?} is unavailable at {}: {error}",
                configuration_path.display()
            ))
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(ServiceError::Internal(format!(
                "project configuration for run {run_id:?} is not a regular file: {}",
                configuration_path.display()
            )));
        }
        let configuration_bytes = fs::read(&configuration_path).map_err(|error| {
            ServiceError::Internal(format!(
                "cannot read project configuration for run {run_id:?}: {error}"
            ))
        })?;
        let project =
            crate::project_config::parse_configuration(&configuration_bytes).map_err(|error| {
                ServiceError::Internal(format!("project configuration for run is invalid: {error}"))
            })?;
        let grading_plan = crate::delivery_executor::grading_plan(&project);
        if project.checks.is_empty() && project.rubrics.is_empty() && project.evaluation.is_empty()
        {
            return Err(ServiceError::Invalid(format!(
                "no checks, rubrics, or evaluation items are configured for run {run_id:?} in the project configuration used at {}",
                configuration_path.display()
            )));
        }
        let project_root = configuration_path.parent().unwrap_or(Path::new("."));
        crate::csv_import::validate_project_files(&project, project_root).map_err(|error| {
            ServiceError::Internal(format!("project CSV import is invalid: {error}"))
        })?;

        let result_rows = self
            .evaluate_saved_run_checks(
                &run_id,
                &project.checks,
                &project.rubrics,
                &project.evaluation,
                &project.tests,
                project_root,
                project.rubrics_multiplier,
                project.evaluation_multiplier,
                project.not_delivered_mark,
                &grading_plan,
            )
            .await?;
        Ok(Some(RunChecksResponse {
            run_id,
            expedients_updated: result_rows.len(),
            expedients: result_rows,
        }))
    }

    async fn evaluate_saved_run_checks(
        &self,
        run_id: &str,
        checks: &[thot_core::ProjectCheck],
        rubrics: &[thot_core::ProjectRubric],
        evaluation: &[thot_core::ProjectEvaluation],
        tests: &[thot_core::ProjectTest],
        project_root: &Path,
        rubrics_multiplier: f64,
        evaluation_multiplier: f64,
        not_delivered_mark: Option<f64>,
        grading_plan: &serde_json::Value,
    ) -> Result<Vec<ExpedientChecksResult>, ServiceError> {
        let expedients = sqlx::query_as::<_, (String, Option<i64>, String)>(
            "SELECT expedient_id, student_id, report_path FROM vm_activity_expedients WHERE run_id=? ORDER BY student_id, expedient_id",
        )
        .bind(run_id)
        .fetch_all(&self.pool)
        .await?;
        let mut reports = Vec::with_capacity(expedients.len());
        for (expedient_id, student_id, report_path) in expedients {
            let report: serde_json::Value = crate::test_result_store::read_report(Path::new(
                &report_path,
            ))
            .map_err(|error| {
                ServiceError::Internal(format!(
                    "expedient {expedient_id:?} report is invalid JSON: {error}"
                ))
            })?;
            reports.push((expedient_id, student_id, PathBuf::from(report_path), report));
        }
        let reports_for_run = reports
            .iter()
            .filter(|(_, _, _, report)| {
                report["delivery_id"]
                    .as_str()
                    .is_some_and(|id| id != UNASSIGNED_DELIVERY_ID)
            })
            .map(|(_, _, _, report)| report.clone())
            .collect::<Vec<_>>();
        let mut result_rows = Vec::with_capacity(reports.len());
        for (expedient_id, student_id, report_path, mut report) in reports {
            report["grading_plan"] = grading_plan.clone();
            let has_delivery = report["delivery_id"]
                .as_str()
                .is_some_and(|id| id != UNASSIGNED_DELIVERY_ID);
            let (check_rows, rubric_rows, evaluation_rows) = if has_delivery {
                let configured_checks = checks
                    .iter()
                    .filter(|check| {
                        check.check_ref != "import/csv" && check.check_ref != "aggr/checks"
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                let mut check_rows = crate::checks::evaluate_checks(
                    &configured_checks,
                    tests,
                    &report,
                    &reports_for_run,
                );
                check_rows =
                    crate::csv_import::check_rows(checks, project_root, &report, &check_rows)
                        .map_err(|error| {
                            ServiceError::Internal(format!("cannot import CSV checks: {error}"))
                        })?;
                check_rows = crate::checks::evaluate_aggregate_checks(checks, &check_rows);
                let configured_rubrics = rubrics
                    .iter()
                    .filter(|rubric| rubric.calculation != "import/csv")
                    .cloned()
                    .collect::<Vec<_>>();
                let mut rubric_rows = crate::rubrics::evaluate_rubrics(
                    &configured_rubrics,
                    &check_rows,
                    rubrics_multiplier,
                );
                rubric_rows = crate::csv_import::rubric_rows(
                    rubrics,
                    project_root,
                    &report,
                    &rubric_rows,
                    rubrics_multiplier,
                )
                .map_err(|error| {
                    ServiceError::Internal(format!("cannot import CSV rubrics: {error}"))
                })?;
                let configured_evaluation = evaluation
                    .iter()
                    .filter(|item| item.calculation != "import/csv")
                    .cloned()
                    .collect::<Vec<_>>();
                let mut evaluation_rows = crate::evaluation::evaluate_items(
                    &configured_evaluation,
                    &rubric_rows,
                    evaluation_multiplier,
                );
                evaluation_rows = crate::csv_import::evaluation_rows(
                    evaluation,
                    project_root,
                    &report,
                    &evaluation_rows,
                    evaluation_multiplier,
                )
                .map_err(|error| {
                    ServiceError::Internal(format!("cannot import CSV evaluation: {error}"))
                })?;
                (check_rows, rubric_rows, evaluation_rows)
            } else {
                (
                    Vec::new(),
                    Vec::new(),
                    crate::csv_import::not_delivered_evaluation_rows(
                        evaluation,
                        project_root,
                        not_delivered_mark,
                        evaluation_multiplier,
                    )
                    .map_err(|error| {
                        ServiceError::Internal(format!("cannot prepare undelivered marks: {error}"))
                    })?,
                )
            };
            report["checks"] = serde_json::json!(check_rows);
            let evaluation_status = if rubric_rows.is_empty() && evaluation_rows.is_empty() {
                "not_evaluated"
            } else if rubric_rows.iter().any(|row| !row["err"].is_null())
                || evaluation_rows.iter().any(|row| !row["err"].is_null())
            {
                "completed_with_errors"
            } else {
                "evaluated"
            };
            let warnings = crate::project_config::configuration_warnings(
                rubrics_multiplier,
                evaluation_multiplier,
            );
            report["rubrics"] = serde_json::json!(rubric_rows);
            report["evaluation"] = serde_json::json!({
                "status": evaluation_status,
                "results": evaluation_rows,
                "rubrics_multiplier": rubrics_multiplier,
                "evaluation_multiplier": evaluation_multiplier,
                "warnings": warnings,
            });
            crate::test_result_store::persist_report(&report_path, &report).map_err(|error| {
                ServiceError::Internal(format!(
                    "cannot save checks to expedient {expedient_id:?}: {error}"
                ))
            })?;
            result_rows.push(ExpedientChecksResult {
                expedient_id,
                student_id,
                checks: check_rows,
                rubrics: rubric_rows,
                evaluation: evaluation_rows,
            });
        }
        Ok(result_rows)
    }

    async fn list_run_expedients(
        &self,
        run_id: &str,
    ) -> Result<Vec<RunExpedientSummary>, sqlx::Error> {
        let rows = sqlx::query_as::<_, (String, Option<i64>, Option<String>, Option<String>, Option<String>, Option<String>, String)>(
            "SELECT e.expedient_id, e.student_id, ps.name, ps.email, e.delivery_id, d.original_filename, e.status FROM vm_activity_expedients e JOIN vm_activity_runs run ON run.run_id=e.run_id LEFT JOIN project_students ps ON ps.project_id=run.project_id AND ps.student_id=e.student_id LEFT JOIN vm_activity_deliveries d ON d.delivery_id=e.delivery_id WHERE e.run_id=? ORDER BY ps.student_id, e.expedient_id",
        )
        .bind(run_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(
                    expedient_id,
                    student_id,
                    student_name,
                    student_email,
                    delivery_id,
                    delivery_filename,
                    status,
                )| {
                    let has_delivery = delivery_id
                        .as_deref()
                        .is_some_and(|value| value != UNASSIGNED_DELIVERY_ID);
                    let status = match status.as_str() {
                        "pending" | "queued" => "pending",
                        "running" => "running",
                        _ => "finished",
                    };
                    RunExpedientSummary {
                        expedient_id,
                        student_id,
                        student_name,
                        student_email,
                        delivery_id: delivery_id.filter(|value| value != UNASSIGNED_DELIVERY_ID),
                        delivery_filename: delivery_filename.filter(|_| has_delivery),
                        status: status.into(),
                    }
                },
            )
            .collect())
    }

    pub async fn delete_run(&self, run_id: &str) -> Result<bool, ServiceError> {
        let mut transaction = self.pool.begin().await?;
        let run =
            sqlx::query_scalar::<_, String>("SELECT status FROM vm_activity_runs WHERE run_id=?")
                .bind(run_id)
                .fetch_optional(&mut *transaction)
                .await?;
        let Some(status) = run else {
            transaction.rollback().await?;
            return Ok(false);
        };
        if matches!(status.as_str(), "queued" | "running" | "cancelling") {
            transaction.rollback().await?;
            return Err(ServiceError::Conflict(
                "cannot delete a run while it is queued, running, or cancelling".into(),
            ));
        }
        let run_report_path = sqlx::query_scalar::<_, String>(
            "SELECT report_path FROM vm_activity_expedients WHERE run_id=? ORDER BY expedient_id LIMIT 1",
        )
        .bind(run_id)
        .fetch_optional(&mut *transaction)
        .await?;
        let run_directory = run_report_path
            .as_deref()
            .map(|value| validated_run_directory(value, run_id))
            .transpose()?
            .flatten();
        if run_directory.is_some() {
            let report_paths = sqlx::query_scalar::<_, String>(
                "SELECT report_path FROM vm_activity_expedients WHERE run_id=?",
            )
            .bind(run_id)
            .fetch_all(&mut *transaction)
            .await?;
            for report_path in report_paths {
                let report = crate::test_result_store::read_report(Path::new(&report_path))
                    .map_err(|error| {
                        ServiceError::Internal(format!(
                            "cannot inspect expedient before deleting run: {error}"
                        ))
                    })?;
                let context = &report["agent_context"];
                if context.get("vm_name").is_some() && context["cleaned"].as_bool() != Some(true) {
                    transaction.rollback().await?;
                    return Err(ServiceError::Conflict(format!(
                        "run {run_id:?} has VirtualBox cleanup pending; clean its expedients before deleting the run"
                    )));
                }
            }
        }
        let delivery_ids = sqlx::query_scalar::<_, String>(
            "SELECT delivery_id FROM vm_activity_expedients WHERE run_id=?",
        )
        .bind(run_id)
        .fetch_all(&mut *transaction)
        .await?;
        sqlx::query("DELETE FROM vm_activity_expedients WHERE run_id=?")
            .bind(run_id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DELETE FROM vm_activity_runs WHERE run_id=?")
            .bind(run_id)
            .execute(&mut *transaction)
            .await?;
        for delivery_id in delivery_ids {
            sqlx::query("DELETE FROM student_assignments WHERE delivery_id=? AND NOT EXISTS (SELECT 1 FROM vm_activity_expedients WHERE delivery_id=?)")
                .bind(&delivery_id)
                .bind(&delivery_id)
                .execute(&mut *transaction)
                .await?;
            sqlx::query("DELETE FROM vm_activity_deliveries WHERE delivery_id=? AND NOT EXISTS (SELECT 1 FROM vm_activity_expedients WHERE delivery_id=?) AND NOT EXISTS (SELECT 1 FROM project_deliveries WHERE delivery_id=?)")
                .bind(&delivery_id)
                .bind(&delivery_id)
                .bind(&delivery_id)
                .execute(&mut *transaction)
                .await?;
        }
        if let Some(run_directory) = run_directory {
            fs::remove_dir_all(run_directory).map_err(|error| {
                ServiceError::Internal(format!("cannot remove run files for {run_id:?}: {error}"))
            })?;
        }
        transaction.commit().await?;
        Ok(true)
    }

    pub async fn get_expedient(
        &self,
        expedient_id: &str,
    ) -> Result<Option<serde_json::Value>, ServiceError> {
        let path = sqlx::query_scalar::<_, String>(
            "SELECT report_path FROM vm_activity_expedients WHERE expedient_id = ?",
        )
        .bind(expedient_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(path) = path else { return Ok(None) };
        match tokio::fs::read(&path).await {
            Ok(_) => crate::test_result_store::read_report(Path::new(&path))
                .map(Some)
                .map_err(|e| ServiceError::Internal(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ServiceError::Internal(e.to_string())),
        }
    }

    /// List regular files inside the artifact directories referenced by an expedient.
    /// Paths are constrained to the report directory and symlinks are not followed.
    pub async fn list_expedient_artifacts(
        &self,
        expedient_id: &str,
    ) -> Result<Option<Vec<ExpedientArtifactInfo>>, ServiceError> {
        let Some((report_path, report)) = self.expedient_report(expedient_id).await? else {
            return Ok(None);
        };
        let report_parent = report_path.parent().ok_or_else(|| {
            ServiceError::Internal("expedient report has no parent directory".into())
        })?;
        let report_root =
            if report_parent.file_name().and_then(|name| name.to_str()) == Some("expedients") {
                report_parent.parent().unwrap_or(report_parent)
            } else {
                report_parent
            };
        let report_root = match fs::canonicalize(report_root) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Some(Vec::new()));
            }
            Err(error) => return Err(ServiceError::Internal(error.to_string())),
        };
        let mut artifacts = Vec::new();
        for test in report
            .get("test_results")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(test_id) = test.get("test_id").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(dir) = test
                .get("artifacts_dir")
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let relative_dir = safe_report_relative_path(dir)?;
            let direct_test_folder = relative_dir.components().count() == 1
                && relative_dir.file_name().and_then(|name| name.to_str())
                    == Some(crate::test_result_store::safe_component(test_id).as_str());
            let legacy_artifacts_folder = (relative_dir.starts_with("tests")
                || relative_dir.starts_with("test_records"))
                && relative_dir.components().count() >= 4
                && relative_dir.file_name().and_then(|name| name.to_str()) == Some("artifacts");
            if !direct_test_folder && !legacy_artifacts_folder {
                continue;
            }
            let disk_dir = report_root.join(&relative_dir);
            match fs::symlink_metadata(&disk_dir) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(ServiceError::Internal(error.to_string())),
            }
            collect_artifacts(&report_root, &disk_dir, &disk_dir, test_id, &mut artifacts)?;
        }
        artifacts.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(Some(artifacts))
    }

    /// Read a previously listed artifact file, refusing paths outside artifact directories.
    pub async fn get_expedient_artifact(
        &self,
        expedient_id: &str,
        artifact_path: &str,
    ) -> Result<Option<ExpedientArtifactFile>, ServiceError> {
        let Some(artifacts) = self.list_expedient_artifacts(expedient_id).await? else {
            return Ok(None);
        };
        let requested = safe_report_relative_path(artifact_path)?;
        let requested_string = requested.to_string_lossy().replace('\\', "/");
        if !artifacts
            .iter()
            .any(|artifact| artifact.path == requested_string)
        {
            return Ok(None);
        }
        let Some((report_path, _)) = self.expedient_report(expedient_id).await? else {
            return Ok(None);
        };
        let report_parent = report_path.parent().ok_or_else(|| {
            ServiceError::Internal("expedient report has no parent directory".into())
        })?;
        let report_root =
            if report_parent.file_name().and_then(|name| name.to_str()) == Some("expedients") {
                report_parent.parent().unwrap_or(report_parent)
            } else {
                report_parent
            };
        let report_root = match fs::canonicalize(report_root) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(ServiceError::Internal(error.to_string())),
        };
        let path = report_root.join(&requested);
        let canonical = match fs::canonicalize(&path) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(ServiceError::Internal(error.to_string())),
        };
        if !canonical.starts_with(&report_root) {
            return Ok(None);
        }
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| ServiceError::Internal(error.to_string()))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Ok(None);
        }
        let bytes =
            fs::read(&canonical).map_err(|error| ServiceError::Internal(error.to_string()))?;
        Ok(Some(ExpedientArtifactFile {
            content_type: artifact_content_type(&path),
            bytes,
        }))
    }

    async fn expedient_report(
        &self,
        expedient_id: &str,
    ) -> Result<Option<(PathBuf, serde_json::Value)>, ServiceError> {
        let path = sqlx::query_scalar::<_, String>(
            "SELECT report_path FROM vm_activity_expedients WHERE expedient_id = ?",
        )
        .bind(expedient_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(path) = path else { return Ok(None) };
        let path = PathBuf::from(path);
        match fs::read(&path) {
            Ok(_) => crate::test_result_store::read_report(&path)
                .map(|report| Some((path, report)))
                .map_err(|error| ServiceError::Internal(error.to_string())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(ServiceError::Internal(error.to_string())),
        }
    }

    pub async fn cancel_run(&self, run_id: &str) -> Result<Option<RunRecord>, ServiceError> {
        let Some(mut run) = self.get_run(run_id).await? else {
            return Ok(None);
        };
        if matches!(run.status.as_str(), "queued" | "running") {
            run.status = "cancelling".into();
            sqlx::query("UPDATE vm_activity_runs SET status = ? WHERE run_id = ?")
                .bind(&run.status)
                .bind(run_id)
                .execute(&self.pool)
                .await?;
        }
        Ok(Some(run))
    }

    pub async fn clean(&self) -> Result<crate::maintenance::MaintenanceReport, ServiceError> {
        let _guard = self.create_gate.lock().await;
        self.ensure_no_active_runs().await?;
        crate::maintenance::clean_orphans(
            &self.pool,
            &self.artifact_root,
            &self.runtime.storage_root,
            &self.runtime,
        )
        .await
        .map_err(ServiceError::Internal)
    }

    pub async fn prune(&self) -> Result<crate::maintenance::MaintenanceReport, ServiceError> {
        let _guard = self.create_gate.lock().await;
        self.ensure_no_active_runs().await?;
        crate::maintenance::prune_runs(
            &self.pool,
            &self.artifact_root,
            &self.runtime.storage_root,
            &self.runtime,
        )
        .await
        .map_err(ServiceError::Internal)
    }

    pub async fn reset(&self) -> Result<crate::maintenance::MaintenanceReport, ServiceError> {
        let _guard = self.create_gate.lock().await;
        self.ensure_no_active_runs().await?;
        crate::maintenance::reset_data(
            &self.pool,
            &self.artifact_root,
            &self.runtime.storage_root,
            &self.runtime,
        )
        .await
        .map_err(ServiceError::Internal)
    }

    async fn ensure_no_active_runs(&self) -> Result<(), ServiceError> {
        let active = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM vm_activity_runs WHERE status IN ('queued','running','cancelling')",
        )
        .fetch_one(&self.pool)
        .await?;
        if active > 0 {
            return Err(ServiceError::Conflict(
                "maintenance is unavailable while a run is queued, running, or cancelling".into(),
            ));
        }
        Ok(())
    }

    pub async fn cleanup_expedient(
        &self,
        expedient_id: &str,
    ) -> Result<Option<serde_json::Value>, ServiceError> {
        let row = sqlx::query_as::<_, (String, String, String)>(
            "SELECT report_path,delivery_id,run_id FROM vm_activity_expedients WHERE expedient_id=?",
        )
        .bind(expedient_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some((path, delivery_id, run_id)) = row else {
            return Ok(None);
        };
        let mut report: serde_json::Value = match tokio::fs::read(&path).await {
            Ok(_) => crate::test_result_store::read_report(Path::new(&path))
                .map_err(|e| ServiceError::Internal(e.to_string()))?,
            Err(_) => return Ok(None),
        };
        let expedient_dir = Path::new(&path).parent().unwrap_or(Path::new("."));
        let tests_root =
            if expedient_dir.file_name().and_then(|name| name.to_str()) == Some("expedients") {
                expedient_dir
                    .parent()
                    .unwrap_or(Path::new("."))
                    .join("tests")
            } else {
                expedient_dir.to_path_buf()
            };
        let source_path = report["source"]["source_ref"]
            .as_str()
            .map(PathBuf::from)
            .unwrap_or_default();
        let input = DeliveryInput {
            delivery_id: delivery_id.clone(),
            source: source_path.clone(),
            original_source: source_path,
            filename: report["source"]["filename"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            size: report["source"]["size_bytes"].as_u64().unwrap_or_default(),
            estimated_import_bytes: 0,
            sha256: report["source"]["sha256"].as_str().map(str::to_owned),
            validation_error: None,
        };
        let context = report
            .get("agent_context")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let result = crate::tests::virtualbox::cleanup(
            &run_id,
            &input,
            &tests_root,
            context,
            self.runtime.shutdown_grace + self.runtime.ssh_timeout,
        )
        .await;
        report["cleanup"] = result;
        if report["cleanup"]["status"] == "passed" && report["agent_context"].is_object() {
            report["agent_context"]["cleaned"] = serde_json::json!(true);
        }
        let cleanup_status = report["cleanup"]["status"]
            .as_str()
            .unwrap_or("failed")
            .to_owned();
        let cleanup_observation = report["cleanup"].clone();
        let cleanup_stdout =
            serde_json::to_string_pretty(&cleanup_observation).unwrap_or_else(|_| "{}".to_owned());
        let cleanup_stderr = cleanup_observation["details"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let mut cleanup_record_dir = None;
        if let Some(results) = report["test_results"].as_array_mut() {
            if let Some(cleanup) = results
                .iter_mut()
                .find(|r| r["test_reference"] == "VirtualBox/destroy_vm")
            {
                let now = chrono::Utc::now().to_rfc3339();
                if cleanup["start_time"].is_null() {
                    cleanup["start_time"] = serde_json::json!(now);
                }
                cleanup["end_time"] = serde_json::json!(now);
                cleanup["status"] = serde_json::json!(cleanup_status);
                cleanup["exit_code"] =
                    serde_json::json!(if cleanup_status == "passed" { 0 } else { 1 });
                cleanup["stdout"] = serde_json::json!(cleanup_stdout);
                cleanup["stderr"] = serde_json::json!(cleanup_stderr);
                cleanup["observation"] = cleanup_observation.clone();
                cleanup["evidence"] = serde_json::json!(["cleanup-manifest.json"]);
                cleanup["diagnostics"] = if cleanup_status == "passed" {
                    serde_json::Value::Null
                } else {
                    serde_json::json!(cleanup_observation["details"].to_string())
                };
                cleanup_record_dir = cleanup["record_dir"].as_str().map(str::to_owned);
            }
        }
        if let Some(record_dir) = cleanup_record_dir {
            let record_dir = Path::new(&path)
                .parent()
                .unwrap_or(Path::new("."))
                .join(record_dir);
            crate::test_result_store::persist_output(&record_dir, &cleanup_stdout, &cleanup_stderr)
                .map_err(|e| ServiceError::Internal(e.to_string()))?;
        }
        report["finished_at"] = serde_json::json!(chrono::Utc::now().to_rfc3339());
        let no_failed_tests = report["test_results"].as_array().is_some_and(|results| {
            results
                .iter()
                .all(|r| matches!(r["status"].as_str(), Some("passed" | "skipped")))
        }) && report["cleanup"]["status"] == "passed";
        report["overall_status"] = serde_json::json!(if no_failed_tests {
            "completed"
        } else {
            "completed_with_errors"
        });
        let bytes = serde_json::to_vec_pretty(&report)
            .map_err(|e| ServiceError::Internal(e.to_string()))?;
        tokio::fs::write(&path, bytes)
            .await
            .map_err(|e| ServiceError::Internal(e.to_string()))?;
        let sibling_paths = sqlx::query_scalar::<_, String>(
            "SELECT report_path FROM vm_activity_expedients WHERE run_id=? AND delivery_id=?",
        )
        .bind(&run_id)
        .bind(&delivery_id)
        .fetch_all(&self.pool)
        .await?;
        for sibling_path in sibling_paths {
            if sibling_path == path {
                continue;
            }
            let Ok(mut sibling) = crate::test_result_store::read_report(Path::new(&sibling_path))
            else {
                continue;
            };
            sibling["cleanup"] = report["cleanup"].clone();
            sibling["finished_at"] = report["finished_at"].clone();
            sibling["overall_status"] = report["overall_status"].clone();
            if let (Some(source_results), Some(target_results)) = (
                report["test_results"].as_array(),
                sibling["test_results"].as_array_mut(),
            ) {
                if let Some(cleanup) = source_results
                    .iter()
                    .find(|result| result["test_reference"] == "VirtualBox/destroy_vm")
                {
                    if let Some(target) = target_results
                        .iter_mut()
                        .find(|result| result["test_reference"] == "VirtualBox/destroy_vm")
                    {
                        *target = cleanup.clone();
                    }
                }
            }
            crate::test_result_store::persist_report(Path::new(&sibling_path), &sibling)
                .map_err(|error| ServiceError::Internal(error.to_string()))?;
        }
        sqlx::query(
            "UPDATE vm_activity_expedients SET status='finished' WHERE run_id=? AND delivery_id=?",
        )
        .bind(&run_id)
        .bind(&delivery_id)
        .execute(&self.pool)
        .await?;
        if report["cleanup"]["status"] == "passed" {
            let pending:i64=sqlx::query_scalar("SELECT COUNT(*) FROM vm_activity_expedients WHERE run_id=? AND status='interrupted_cleanup_pending'").bind(&run_id).fetch_one(&self.pool).await?;
            if pending == 0 {
                sqlx::query("UPDATE vm_activity_runs SET status='completed_with_errors' WHERE run_id=? AND status='interrupted_cleanup_pending'").bind(run_id).execute(&self.pool).await?;
            }
        }
        Ok(Some(report["cleanup"].clone()))
    }
}

pub(crate) fn validated_run_directory(
    report_path: &str,
    run_id: &str,
) -> Result<Option<PathBuf>, ServiceError> {
    let report = Path::new(report_path);
    let Some(report_parent) = report.parent() else {
        return Ok(None);
    };
    let legacy_report = report_parent.file_name() == Some(std::ffi::OsStr::new("expedients"));
    if !legacy_report
        && (report.file_name() != Some(std::ffi::OsStr::new("expedient.yaml"))
            || report_parent.file_name().is_none())
    {
        return Ok(None);
    }
    let run_directory = report_parent
        .parent()
        .ok_or_else(|| ServiceError::Internal("stored report path has no run directory".into()))?;
    if run_directory.file_name() != Some(std::ffi::OsStr::new(run_id))
        || !matches!(
            run_directory.parent().and_then(Path::file_name),
            Some(name) if name == "runs" || name == "results"
        )
    {
        return Ok(None);
    }
    let metadata = fs::symlink_metadata(run_directory)
        .map_err(|error| ServiceError::Internal(format!("cannot inspect run folder: {error}")))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ServiceError::Internal(
            "run folder is not a real directory".into(),
        ));
    }
    let manifest_path = run_directory.join("run.yaml");
    let manifest_metadata = fs::symlink_metadata(&manifest_path)
        .map_err(|error| ServiceError::Internal(format!("cannot inspect run manifest: {error}")))?;
    if manifest_metadata.file_type().is_symlink() || !manifest_metadata.is_file() {
        return Err(ServiceError::Internal(
            "run manifest is not a regular file".into(),
        ));
    }
    let manifest = crate::test_result_store::read_report(&manifest_path)
        .map_err(|error| ServiceError::Internal(format!("cannot read run manifest: {error}")))?;
    if manifest["run_id"].as_str() != Some(run_id) {
        return Err(ServiceError::Internal(
            "run manifest id does not match database".into(),
        ));
    }
    Ok(Some(run_directory.to_path_buf()))
}

fn unassigned_expedient_report(
    project: &ProjectSnapshot,
    run_id: &str,
    student: &StudentExpedientWork,
) -> serde_json::Value {
    let now = chrono::Utc::now().to_rfc3339();
    serde_json::json!({
        "schema_version": 3,
        "project_id": project.project_id,
        "activity_name": project.configuration.activity_name,
        "run_id": run_id,
        "expedient_id": student.expedient_id,
        "student": {
            "student_id": student.student_id,
            "name": student.student_name,
            "surname": student.student_surname,
            "email": student.student_email,
            "external_id": student.student_external_id
        },
        "delivery_id": null,
        "delivery_filename": null,
        "shared_delivery_execution": false,
        "execution_context": {
            "project_archive": project.archive_path.file_name().and_then(|name| name.to_str()),
            "project_config_sha256": project.configuration_sha256,
            "engine_version": env!("CARGO_PKG_VERSION"),
            "host_os": std::env::consts::OS,
            "virtualbox_version": "not used"
        },
        "source": null,
        "test_results": [],
        "grading_plan": crate::delivery_executor::grading_plan(&project.configuration),
        "checks": [],
        "rubrics": [],
        "evaluation": {
            "status": "not_evaluated",
            "results": [],
            "rubrics_multiplier": project.configuration.rubrics_multiplier,
            "evaluation_multiplier": project.configuration.evaluation_multiplier,
            "warnings": crate::project_config::configuration_warnings(
                project.configuration.rubrics_multiplier,
                project.configuration.evaluation_multiplier
            )
        },
        "cleanup": {"status":"not_applicable", "details":["student has no assigned delivery"]},
        "overall_status": "completed",
        "started_at": now,
        "finished_at": chrono::Utc::now().to_rfc3339(),
        "duration_ms": 0
    })
}

#[cfg(test)]
fn project_file_component(path: &Path) -> String {
    let filename = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let lower = filename.to_ascii_lowercase();
    let stem = [
        ".thot.tar.gz",
        ".thot.tgz",
        ".thot.gz",
        ".thot.zip",
        ".tar.gz",
        ".tgz",
        ".zip",
    ]
    .iter()
    .find_map(|suffix| {
        lower
            .ends_with(suffix)
            .then(|| filename[..filename.len() - suffix.len()].to_owned())
    })
    .unwrap_or_else(|| {
        Path::new(&filename)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or(filename)
    });
    safe_id_component(&stem)
}

#[cfg(test)]
fn safe_id_component(value: &str) -> String {
    let component: String = value
        .chars()
        .take(100)
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    let component = component.trim_matches('_');
    if component.is_empty() {
        "project".into()
    } else {
        component.to_owned()
    }
}

fn expedient_external_id_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'@' | b'.' | b'_' | b'-' | b'+') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    if encoded.is_empty() {
        "student".into()
    } else {
        encoded
    }
}

fn student_directory_component(external_id: &str) -> String {
    let mut encoded = expedient_external_id_component(external_id);
    if matches!(encoded.as_str(), "." | "..") {
        encoded = encoded.replace('.', "%2E");
    }
    // Keep the professor-facing external student ID recognizable and portable.
    encoded.chars().take(120).collect()
}

fn replicate_test_records(
    source_student_dir: &Path,
    destination_student_dir: &Path,
    report: &serde_json::Value,
) -> Result<(), String> {
    for result in report["test_results"].as_array().into_iter().flatten() {
        let Some(record_dir) = result["record_dir"].as_str() else {
            continue;
        };
        let relative = safe_report_relative_path(record_dir).map_err(|error| error.to_string())?;
        if relative.components().count() != 1 {
            return Err(format!(
                "test record directory is not a direct child: {record_dir:?}"
            ));
        }
        let source = source_student_dir.join(&relative);
        let destination = destination_student_dir.join(relative);
        replicate_regular_tree(&source, &destination)?;
    }
    Ok(())
}

fn replicate_regular_tree(source: &Path, destination: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "test result path is not a regular directory: {}",
            source.display()
        ));
    }
    fs::create_dir_all(destination).map_err(|error| error.to_string())?;
    for entry in fs::read_dir(source).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let metadata = entry.file_type().map_err(|error| error.to_string())?;
        let target = destination.join(entry.file_name());
        if metadata.is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            replicate_regular_tree(&entry.path(), &target)?;
        } else if metadata.is_file() {
            match fs::hard_link(entry.path(), &target) {
                Ok(()) => {}
                Err(_) => {
                    fs::copy(entry.path(), &target).map_err(|error| error.to_string())?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn resolve_directory(
    path: &Path,
    relative_to: Option<&Path>,
) -> Result<PathBuf, String> {
    let requested = if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(base) = relative_to {
        base.join(path)
    } else {
        std::env::current_dir()
            .map_err(|e| format!("cannot resolve current directory: {e}"))?
            .join(path)
    };
    let absolute = if requested.is_absolute() {
        requested.clone()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("cannot resolve current directory: {e}"))?
            .join(&requested)
    };
    let mut current = PathBuf::new();
    for component in absolute.components() {
        current.push(component);
        if fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err(format!(
                "delivery directory must not traverse a symlink: {}",
                current.display()
            ));
        }
    }
    let selected = requested.canonicalize().map_err(|e| {
        format!(
            "delivery directory {} is unavailable: {e}",
            requested.display()
        )
    })?;
    if !selected.is_dir() {
        return Err(format!(
            "delivery path {} must resolve to a directory",
            selected.display()
        ));
    }
    Ok(selected)
}

pub(crate) async fn register_delivery(
    pool: &SqlitePool,
    input: &DeliveryInput,
) -> Result<String, sqlx::Error> {
    let collection_ref = input
        .original_source
        .parent()
        .unwrap_or(Path::new(""))
        .display()
        .to_string();
    let source_ref = input.original_source.display().to_string();
    let mut transaction = pool.begin().await?;
    sqlx::query("INSERT OR IGNORE INTO vm_activity_deliveries(delivery_id,collection_ref,source_ref,content_sha256,original_filename,byte_size)
                 SELECT ?,?,?,'',?,? WHERE NOT EXISTS (
                   SELECT 1 FROM vm_activity_deliveries WHERE collection_ref=? AND source_ref=?
                 )")
        .bind(&input.delivery_id).bind(&collection_ref).bind(&source_ref).bind(&input.filename)
        .bind(input.size as i64).bind(&collection_ref).bind(&source_ref)
        .execute(&mut *transaction).await?;
    let delivery_id: String = sqlx::query_scalar(
        "SELECT delivery_id FROM vm_activity_deliveries WHERE collection_ref=? AND source_ref=? ORDER BY content_sha256 = '' DESC, rowid DESC LIMIT 1",
    ).bind(&collection_ref).bind(&source_ref).fetch_one(&mut *transaction).await?;
    sqlx::query(
        "UPDATE vm_activity_deliveries SET original_filename=?, byte_size=? WHERE delivery_id=?",
    )
    .bind(&input.filename)
    .bind(input.size as i64)
    .bind(&delivery_id)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(delivery_id)
}

#[cfg(test)]
mod path_tests {
    use super::*;
    use std::time::Duration;

    fn test_runtime() -> VmActivityRuntime {
        VmActivityRuntime {
            vbox_manage: PathBuf::from("/usr/bin/VBoxManage"),
            expected_vbox_version: String::new(),
            vbox_user_home: PathBuf::from("/tmp/thot-vbox-profile"),
            storage_root: PathBuf::from("/tmp/thot-vms"),
            artifact_root: PathBuf::from("/tmp/thot-artifacts"),
            max_ova_bytes: 1024,
            free_space_reserve: 0,
            output_limit: 1024,
            import_timeout: Duration::from_secs(1),
            startup_timeout: Duration::from_secs(1),
            ssh_timeout: Duration::from_secs(1),
            shutdown_grace: Duration::from_secs(1),
            ssh_secret_file: PathBuf::from("/tmp/thot-ssh-secret"),
            firewall_confirmed: true,
        }
    }

    #[test]
    fn delivery_folder_can_be_absolute_or_relative_outside_project_directory() {
        let root = std::env::temp_dir().join(format!("thot-paths-{}", uuid::Uuid::new_v4()));
        let project_dir = root.join("projects").join("linux");
        let deliveries = root.join("external-deliveries");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&deliveries).unwrap();

        let relative =
            resolve_directory(Path::new("../../external-deliveries"), Some(&project_dir)).unwrap();
        let absolute = resolve_directory(&deliveries, Some(&project_dir)).unwrap();
        assert_eq!(relative, deliveries.canonicalize().unwrap());
        assert_eq!(absolute, relative);

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn run_id_uses_project_archive_stem_and_safe_characters() {
        assert_eq!(
            project_file_component(Path::new("linux_competition.thot.tgz")),
            "linux_competition"
        );
        assert_eq!(
            project_file_component(Path::new("My class.thot.zip")),
            "My_class"
        );
    }

    #[test]
    fn expedient_id_component_preserves_external_id_safely() {
        assert_eq!(
            expedient_external_id_component("student.name+1@example.org"),
            "student.name+1@example.org"
        );
        assert_eq!(
            expedient_external_id_component("student/one"),
            "student%2Fone"
        );
    }

    #[tokio::test]
    async fn listing_and_deleting_runs_removes_only_unreferenced_delivery_rows() {
        let root = std::env::temp_dir().join(format!("thot-runs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let database_path = root.join("thot.sqlite3");
        std::fs::File::create(&database_path).unwrap();
        let database_url = format!("sqlite:{}", database_path.display());
        crate::SqliteStudentRepository::connect(&database_url)
            .await
            .unwrap();
        let service =
            DeliveryRunService::connect(&database_url, root.join("artifacts"), test_runtime())
                .await
                .unwrap();
        sqlx::query("INSERT INTO vm_activity_runs(run_id,project_id,delivery_directory,status,expedient_ids) VALUES('linux-20261026_154512','project','/delivery','completed','[\"student.ova-20261026_154512\",\"student2.ova-20261026_154512\"]')")
            .execute(&service.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO vm_activity_runs(run_id,project_id,delivery_directory,status,expedient_ids) VALUES('other-20261026_154513','project','/delivery','completed','[\"student.ova-20261026_154513\"]')")
            .execute(&service.pool)
            .await
            .unwrap();
        for delivery_id in ["shared-delivery", "orphan-delivery"] {
            sqlx::query("INSERT INTO vm_activity_deliveries(delivery_id,collection_ref,source_ref,content_sha256,original_filename,byte_size) VALUES(?, '/delivery', ?, 'hash', ?, 1)")
                .bind(delivery_id)
                .bind(format!("/delivery/{delivery_id}.ova"))
                .bind(format!("{delivery_id}.ova"))
                .execute(&service.pool)
                .await
                .unwrap();
        }
        sqlx::query("INSERT INTO vm_activity_expedients(expedient_id,run_id,delivery_id,report_path,status) VALUES('student.ova-20261026_154512','linux-20261026_154512','shared-delivery','/reports/one.json','completed')")
            .execute(&service.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO vm_activity_expedients(expedient_id,run_id,delivery_id,report_path,status) VALUES('student2.ova-20261026_154512','linux-20261026_154512','orphan-delivery','/reports/two.json','completed')")
            .execute(&service.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO vm_activity_expedients(expedient_id,run_id,delivery_id,report_path,status) VALUES('student.ova-20261026_154513','other-20261026_154513','shared-delivery','/reports/other.json','completed')")
            .execute(&service.pool)
            .await
            .unwrap();

        let listed = service.list_runs().await.unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].run_id, "other-20261026_154513");
        assert_eq!(listed[0].expedient_ids, vec!["student.ova-20261026_154513"]);
        assert_eq!(listed[1].expedient_ids.len(), 2);
        assert!(service.delete_run("linux-20261026_154512").await.unwrap());
        assert!(
            service
                .get_run("linux-20261026_154512")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(service.list_runs().await.unwrap().len(), 1);
        let remaining_deliveries: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM vm_activity_deliveries")
                .fetch_one(&service.pool)
                .await
                .unwrap();
        assert_eq!(remaining_deliveries, 1);
        assert!(!service.delete_run("missing-run").await.unwrap());

        sqlx::query("INSERT INTO vm_activity_runs(run_id,project_id,delivery_directory,status) VALUES('active-run','project','/delivery','running')")
            .execute(&service.pool)
            .await
            .unwrap();
        assert!(matches!(
            service.delete_run("active-run").await,
            Err(ServiceError::Conflict(_))
        ));
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("service error: {0}")]
    Internal(String),
    #[error(transparent)]
    Storage(#[from] sqlx::Error),
}
