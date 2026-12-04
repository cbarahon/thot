//! Sandbox project validation and submission endpoints.
use axum::{
    Json, Router,
    extract::{Path, Query},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path as FsPath, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use thot_engine::sandbox_repository::ProjectRunRepository;
use uuid::Uuid;

static ACTIVE_RUNS: AtomicUsize = AtomicUsize::new(0);
static RUN_PROJECTS: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();

pub(super) fn has_active_runs() -> bool {
    ACTIVE_RUNS.load(Ordering::Acquire) > 0
}

struct ActiveRun;

impl ActiveRun {
    fn start() -> Self {
        ACTIVE_RUNS.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for ActiveRun {
    fn drop(&mut self) {
        ACTIVE_RUNS.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectRequest {
    project_path: String,
    #[serde(default)]
    delivery_directory: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProjectPathQuery {
    project_path: String,
}

#[derive(Debug, Serialize)]
struct AcceptedRun {
    run_id: String,
    project_id: String,
    status: &'static str,
}

pub(super) fn router() -> Router {
    Router::new()
        .route("/api/v1/sandbox/projects/validate", post(validate_project))
        .route("/api/v1/sandbox/runs", post(create_run))
        .route("/api/v1/sandbox/runs/{run_id}", get(get_run))
}

async fn validate_project(
    Json(request): Json<ProjectRequest>,
) -> Result<Json<serde_json::Value>, super::ApiError> {
    let project = project_directory(&request.project_path)?;
    let validation = thot_kvm_alpine::validate_project(&project)
        .map_err(|error| super::ApiError(error, StatusCode::BAD_REQUEST))?;
    let mut effective_plan = validation.effective_plan;
    redact_sensitive_parameters(&mut effective_plan);
    Ok(Json(serde_json::json!({
        "project_path": project,
        "project_id": validation.config.project_id,
        "valid": true,
        "effective_plan": effective_plan
    })))
}

async fn create_run(
    Json(request): Json<ProjectRequest>,
) -> Result<(StatusCode, Json<AcceptedRun>), super::ApiError> {
    let project = project_directory(&request.project_path)?;
    let validation = thot_kvm_alpine::validate_project(&project)
        .map_err(|error| super::ApiError(error, StatusCode::BAD_REQUEST))?;
    let results = project.join("results");
    match std::fs::symlink_metadata(&results) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(super::ApiError(
                "project results path must be a real directory".into(),
                StatusCode::BAD_REQUEST,
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&results).map_err(|error| {
                super::ApiError(
                    format!("cannot create project results directory: {error}"),
                    StatusCode::BAD_REQUEST,
                )
            })?;
        }
        Err(error) => {
            return Err(super::ApiError(error.to_string(), StatusCode::BAD_REQUEST));
        }
    }

    let agent = std::env::var_os("THOT_ALPINE_AGENT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/local/bin/thot-alpine-agent"));
    let metadata = std::fs::symlink_metadata(&agent).map_err(|error| {
        super::ApiError(
            format!(
                "sandbox guest agent is unavailable at {}: {error}",
                agent.display()
            ),
            StatusCode::SERVICE_UNAVAILABLE,
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(super::ApiError(
            "sandbox guest agent must be a regular executable".into(),
            StatusCode::SERVICE_UNAVAILABLE,
        ));
    }

    let run_id = Uuid::new_v4().to_string();
    let worker_project = project.clone();
    let worker_agent = agent.clone();
    let delivery = request.delivery_directory;
    let worker_id = Uuid::parse_str(&run_id).expect("new UUID is valid");
    let registry = RUN_PROJECTS.get_or_init(|| Mutex::new(HashMap::new()));
    registry
        .lock()
        .map_err(|_| {
            super::ApiError(
                "sandbox run registry is unavailable".into(),
                StatusCode::INTERNAL_SERVER_ERROR,
            )
        })?
        .insert(run_id.clone(), project.clone());
    let active = ActiveRun::start();
    let registry_id = run_id.clone();
    tokio::task::spawn_blocking(move || {
        let _active = active;
        if let Err(error) = thot_kvm_alpine::run_with_id(
            &worker_project,
            &worker_agent,
            worker_id,
            delivery.as_deref(),
        ) {
            tracing::error!(run_id = %worker_id, %error, "sandbox API run failed");
        }
        if let Some(registry) = RUN_PROJECTS.get()
            && let Ok(mut registry) = registry.lock()
        {
            registry.remove(&registry_id);
        }
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(AcceptedRun {
            run_id,
            project_id: validation.config.project_id,
            status: "queued",
        }),
    ))
}

async fn get_run(
    Path(run_id): Path<String>,
    Query(query): Query<ProjectPathQuery>,
) -> Result<Json<serde_json::Value>, super::ApiError> {
    let id = Uuid::parse_str(&run_id)
        .map_err(|_| super::ApiError("invalid sandbox run id".into(), StatusCode::BAD_REQUEST))?
        .to_string();
    let project = project_directory(&query.project_path)?;
    let results = project.join("results");
    let results_meta = std::fs::symlink_metadata(&results)
        .map_err(|error| super::ApiError(error.to_string(), StatusCode::NOT_FOUND))?;
    if results_meta.file_type().is_symlink() || !results_meta.is_dir() {
        return Err(super::ApiError(
            "project results directory is not a real directory".into(),
            StatusCode::BAD_REQUEST,
        ));
    }
    let run_dir = results.join(&id);
    if std::fs::symlink_metadata(&run_dir).is_err()
        && RUN_PROJECTS
            .get()
            .and_then(|registry| registry.lock().ok())
            .and_then(|registry| registry.get(&id).cloned())
            .as_deref()
            == Some(project.as_path())
    {
        return Ok(Json(serde_json::json!({"run_id":id,"status":"queued"})));
    }
    let run_meta = std::fs::symlink_metadata(&run_dir)
        .map_err(|_| super::ApiError("sandbox run not found".into(), StatusCode::NOT_FOUND))?;
    if run_meta.file_type().is_symlink()
        || !run_meta.is_dir()
        || run_dir.parent() != Some(results.as_path())
    {
        return Err(super::ApiError(
            "sandbox run path is invalid".into(),
            StatusCode::BAD_REQUEST,
        ));
    }
    let verification = ProjectRunRepository::verify_run(&run_dir)
        .map_err(|error| super::ApiError(error, StatusCode::CONFLICT))?;
    if verification.run_id != id {
        return Err(super::ApiError(
            "sandbox run identity does not match its directory".into(),
            StatusCode::CONFLICT,
        ));
    }
    Ok(Json(serde_json::json!(verification)))
}

fn project_directory(value: &str) -> Result<PathBuf, super::ApiError> {
    let path = FsPath::new(value);
    if !path.is_absolute() {
        return Err(super::ApiError(
            "project_path must be absolute".into(),
            StatusCode::BAD_REQUEST,
        ));
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        super::ApiError(
            format!("project path is unavailable: {error}"),
            StatusCode::BAD_REQUEST,
        )
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(super::ApiError(
            "project_path must be a real directory".into(),
            StatusCode::BAD_REQUEST,
        ));
    }
    path.canonicalize().map_err(|error| {
        super::ApiError(
            format!("cannot resolve project path: {error}"),
            StatusCode::BAD_REQUEST,
        )
    })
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
