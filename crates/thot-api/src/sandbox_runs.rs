//! Daemon adapter for the native KVM sandbox runner and its portable results.
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool, sqlite::SqlitePoolOptions};
use std::{
    path::{Path as FsPath, PathBuf},
    sync::Arc,
};
use thot_engine::sandbox_reports::ReportProjection;

#[derive(Clone)]
pub struct SandboxRunService {
    pool: SqlitePool,
    agent_path: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct SandboxRunRecord {
    pub run_id: String,
    pub project_id: String,
    pub project_path: String,
    pub created_at: String,
    pub status: String,
    pub error: Option<String>,
    pub failure_kind: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StartSandboxRun {
    pub project_path: String,
    #[serde(default)]
    #[serde(alias = "delivery_directory")]
    pub delivery_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ResultQuery {
    #[serde(default)]
    view: ReportProjection,
}

impl SandboxRunService {
    pub async fn connect(database_url: &str, agent_path: PathBuf) -> Result<Self, sqlx::Error> {
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(database_url)
            .await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS native_sandbox_runs (run_id TEXT PRIMARY KEY, project_id TEXT NOT NULL, project_path TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP, status TEXT NOT NULL, error TEXT)")
            .execute(&pool).await?;
        sqlx::query("UPDATE native_sandbox_runs SET status='interrupted', error='daemon restarted while run was active' WHERE status IN ('queued','running')")
            .execute(&pool).await?;
        Ok(Self { pool, agent_path })
    }

    async fn start(&self, request: StartSandboxRun) -> Result<SandboxRunRecord, String> {
        let project_path = FsPath::new(&request.project_path)
            .canonicalize()
            .map_err(|error| format!("cannot resolve project directory: {error}"))?;
        if !project_path.is_dir() {
            return Err("project_path must identify a project directory".into());
        }
        let (config, _) = thot_kvm_alpine::settings::load(&project_path)?;
        thot_kvm_alpine::validate_builtins(&project_path, &config)?;
        let agent_path = self
            .agent_path
            .canonicalize()
            .map_err(|error| format!("cannot resolve native sandbox agent: {error}"))?;
        if !agent_path.is_file() {
            return Err("native sandbox agent is not a regular file".into());
        }
        let delivery_path = request
            .delivery_path
            .map(|path| {
                FsPath::new(&path)
                    .canonicalize()
                    .map(|path| path.display().to_string())
                    .map_err(|error| format!("cannot resolve delivery path: {error}"))
            })
            .transpose()?;
        let run_id = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO native_sandbox_runs(run_id,project_id,project_path,status) VALUES(?,?,?,'queued')")
            .bind(&run_id).bind(&config.project_id).bind(project_path.display().to_string())
            .execute(&self.pool).await.map_err(|error| error.to_string())?;
        let record = self
            .record(&run_id)
            .await?
            .ok_or("new sandbox run record disappeared")?;
        let pool = self.pool.clone();
        let worker_project = project_path.clone();
        let worker_id = run_id.clone();
        tokio::spawn(async move {
            let _ = sqlx::query("UPDATE native_sandbox_runs SET status='running' WHERE run_id=? AND status='queued'")
                .bind(&worker_id).execute(&pool).await;
            let run_id_for_worker = worker_id.clone();
            let result = tokio::task::spawn_blocking(move || {
                let id = uuid::Uuid::parse_str(&run_id_for_worker)
                    .expect("run ID was generated as a UUID");
                thot_kvm_alpine::run_with_id(
                    &worker_project,
                    &agent_path,
                    id,
                    delivery_path.as_deref(),
                )
            })
            .await;
            let (status, error) = match result {
                Ok(Ok(())) => ("complete", None),
                Ok(Err(error)) => ("failed", Some(error)),
                Err(error) => (
                    "failed",
                    Some(format!("native sandbox worker stopped: {error}")),
                ),
            };
            let _ = sqlx::query("UPDATE native_sandbox_runs SET status=?,error=? WHERE run_id=?")
                .bind(status)
                .bind(error)
                .bind(worker_id)
                .execute(&pool)
                .await;
        });
        Ok(record)
    }

    pub async fn active_run_exists(&self) -> Result<bool, sqlx::Error> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM native_sandbox_runs WHERE status IN ('queued','running')",
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(count > 0)
    }

    async fn records(&self) -> Result<Vec<SandboxRunRecord>, String> {
        let rows = sqlx::query("SELECT run_id,project_id,project_path,created_at,status,error FROM native_sandbox_runs ORDER BY created_at DESC,run_id DESC")
            .fetch_all(&self.pool).await.map_err(|error| error.to_string())?;
        Ok(rows
            .into_iter()
            .map(|row| SandboxRunRecord {
                run_id: row.get("run_id"),
                project_id: row.get("project_id"),
                project_path: row.get("project_path"),
                created_at: row.get("created_at"),
                status: row.get("status"),
                error: row.get("error"),
                failure_kind: failure_kind(&row.get::<Option<String>, _>("error")),
            })
            .collect())
    }

    async fn record(&self, run_id: &str) -> Result<Option<SandboxRunRecord>, String> {
        let row = sqlx::query("SELECT run_id,project_id,project_path,created_at,status,error FROM native_sandbox_runs WHERE run_id=?")
            .bind(run_id).fetch_optional(&self.pool).await.map_err(|error| error.to_string())?;
        Ok(row.map(|row| SandboxRunRecord {
            run_id: row.get("run_id"),
            project_id: row.get("project_id"),
            project_path: row.get("project_path"),
            created_at: row.get("created_at"),
            status: row.get("status"),
            error: row.get("error"),
            failure_kind: failure_kind(&row.get::<Option<String>, _>("error")),
        }))
    }

    async fn results(&self, run_id: &str, view: ReportProjection) -> Result<Option<Value>, String> {
        let Some(record) = self.record(run_id).await? else {
            return Ok(None);
        };
        let mut results = Vec::new();
        if record.status == "complete" {
            let run_dir = run_directory(&record)?;
            let reports = thot_engine::sandbox_repository::read_run_results(&run_dir)?;
            results = thot_engine::sandbox_reports::project_reports(&reports, view);
        }
        Ok(Some(json!({"run":record,"results":results})))
    }

    async fn artifact(&self, run_id: &str, digest: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(record) = self.record(run_id).await? else {
            return Ok(None);
        };
        if record.status != "complete" {
            return Ok(None);
        }
        let run_dir = run_directory(&record)?;
        thot_engine::sandbox_repository::read_run_artifact(&run_dir, digest, 128 * 1024 * 1024)
            .map(Some)
    }
}

fn failure_kind(error: &Option<String>) -> Option<String> {
    let error = error.as_deref()?.to_ascii_lowercase();
    if error.contains("matched no student value") || error.contains("required parameter is missing")
    {
        Some("missing_input".into())
    } else if error.contains("parameter")
        || error.contains("selector")
        || error.contains("cardinality")
    {
        Some("binding_error".into())
    } else {
        Some("infrastructure_failure".into())
    }
}

fn run_directory(record: &SandboxRunRecord) -> Result<PathBuf, String> {
    let run_id = uuid::Uuid::parse_str(&record.run_id).map_err(|_| "invalid stored run ID")?;
    let project = FsPath::new(&record.project_path)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let results_root = project
        .join("results")
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let run_dir = results_root.join(run_id.to_string());
    let metadata =
        std::fs::symlink_metadata(&run_dir).map_err(|_| "native run directory is unavailable")?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("native run directory is not a regular directory".into());
    }
    let canonical_run = run_dir.canonicalize().map_err(|error| error.to_string())?;
    if !canonical_run.starts_with(&results_root) {
        return Err("native run directory escaped its project results root".into());
    }
    Ok(canonical_run)
}

pub(super) fn router(service: SandboxRunService) -> Router {
    Router::new()
        .route(
            "/api/v1/sandbox/projects/validate",
            axum::routing::post(validate_project),
        )
        .route("/api/v1/sandbox/runs", get(list_runs).post(start_run))
        .route("/api/v1/sandbox/runs/{run_id}", get(get_run))
        .route(
            "/api/v1/sandbox/runs/{run_id}/artifacts/{digest}",
            get(get_artifact),
        )
        .with_state(Arc::new(service))
}

async fn validate_project(
    Json(request): Json<StartSandboxRun>,
) -> Result<Json<Value>, SandboxApiError> {
    tokio::task::spawn_blocking(move || {
        let path = FsPath::new(&request.project_path).canonicalize().map_err(|e| SandboxApiError::bad_request(e.to_string()))?;
        let (config, _) = thot_kvm_alpine::settings::load(&path).map_err(SandboxApiError::bad_request)?;
        thot_kvm_alpine::validate_builtins(&path, &config).map_err(SandboxApiError::bad_request)?;
        let mut plan = thot_kvm_alpine::effective_test_plan(&path, &config).map_err(SandboxApiError::bad_request)?;
        redact_sensitive_parameters(&mut plan);
        Ok(Json(json!({"project_path": path, "valid": true, "project_id": config.project_id, "effective_plan": plan})))
    }).await.map_err(|e| SandboxApiError::internal(e.to_string()))?
}

async fn list_runs(
    State(service): State<Arc<SandboxRunService>>,
) -> Result<Json<Vec<SandboxRunRecord>>, SandboxApiError> {
    service
        .records()
        .await
        .map(Json)
        .map_err(SandboxApiError::internal)
}

async fn start_run(
    State(service): State<Arc<SandboxRunService>>,
    Json(request): Json<StartSandboxRun>,
) -> Result<(StatusCode, Json<Value>), SandboxApiError> {
    service
        .start(request)
        .await
        .map(|record| (StatusCode::ACCEPTED, Json(json!({"run":record}))))
        .map_err(SandboxApiError::bad_request)
}

async fn get_run(
    State(service): State<Arc<SandboxRunService>>,
    Path(run_id): Path<String>,
    Query(query): Query<ResultQuery>,
) -> Result<Json<Value>, SandboxApiError> {
    service
        .results(&run_id, query.view)
        .await
        .map_err(SandboxApiError::internal)?
        .map(Json)
        .ok_or_else(|| SandboxApiError(StatusCode::NOT_FOUND, "sandbox run not found".into()))
}

async fn get_artifact(
    State(service): State<Arc<SandboxRunService>>,
    Path((run_id, digest)): Path<(String, String)>,
) -> Result<Response, SandboxApiError> {
    let bytes = service
        .artifact(&run_id, &digest)
        .await
        .map_err(SandboxApiError::not_found)?
        .ok_or_else(|| SandboxApiError(StatusCode::NOT_FOUND, "artifact not found".into()))?;
    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        )
        .header(header::CONTENT_LENGTH, bytes.len())
        .body(Body::from(bytes))
        .map_err(|error| SandboxApiError::internal(error.to_string()))
}

struct SandboxApiError(StatusCode, String);
impl SandboxApiError {
    fn bad_request(message: String) -> Self {
        Self(StatusCode::BAD_REQUEST, message)
    }
    fn not_found(message: String) -> Self {
        Self(StatusCode::NOT_FOUND, message)
    }
    fn internal(message: String) -> Self {
        tracing::error!(%message, "native sandbox API failure");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "native sandbox operation failed".into(),
        )
    }
}
impl IntoResponse for SandboxApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}

fn redact_sensitive_parameters(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => {
            for (key, value) in object.iter_mut() {
                let key = key.to_ascii_lowercase();
                if [
                    "password",
                    "passwd",
                    "pass",
                    "secret",
                    "token",
                    "credential",
                    "auth",
                ]
                .iter()
                .any(|marker| key.contains(marker))
                {
                    *value = serde_json::json!("[REDACTED]");
                } else {
                    redact_sensitive_parameters(value);
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                redact_sensitive_parameters(value);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_failure_classification_keeps_infrastructure_errors_distinct() {
        assert_eq!(
            failure_kind(&Some(
                "project preparation failed: apt-get unavailable".into()
            ))
            .as_deref(),
            Some("infrastructure_failure")
        );
        assert_eq!(
            failure_kind(&Some("parameter `disk_path` is missing".into())).as_deref(),
            Some("binding_error")
        );
        assert_eq!(failure_kind(&None), None);
    }
}
