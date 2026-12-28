//! Purpose: Coordinate on-demand run validation, approval, execution, and supervision.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.

use super::*;
use crate::{execution::RunOutcome, planning, sandbox_repository::on_demand::State};
use axum::{
    Json, Router,
    extract::State as AxumState,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use std::{io, sync::Arc, time::Duration};
use thot_core::sandbox_contracts::provider::{ImageRequest, ProviderConfiguration, ResolvedImage};
use tokio::sync::{Mutex, mpsc};

struct Server {
    token: String,
    authorization_claimed: std::sync::atomic::AtomicBool,
    status: Mutex<ControlStatus>,
    commands: mpsc::Sender<Action>,
}
enum Action {
    Authorization(Authorization),
    Cancel,
}

fn authenticated(headers: &HeaderMap, server: &Server) -> bool {
    headers
        .get("authorization")
        .and_then(|header| header.to_str().ok())
        .is_some_and(|header| header == format!("Bearer {}", server.token))
}
async fn status(
    AxumState(server): AxumState<Arc<Server>>,
    headers: HeaderMap,
) -> std::result::Result<Json<ControlStatus>, StatusCode> {
    if !authenticated(&headers, &server) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(Json(server.status.lock().await.clone()))
}
async fn authorize(
    AxumState(server): AxumState<Arc<Server>>,
    headers: HeaderMap,
    Json(approval): Json<Authorization>,
) -> StatusCode {
    if !authenticated(&headers, &server) {
        return StatusCode::UNAUTHORIZED;
    }
    let current = server.status.lock().await;
    if current.state != State::AwaitingAuthorization
        || approval.version != 1
        || approval.run_id != current.run_id
        || current.digest.as_deref() != Some(&approval.digest)
        || approval.risks != current.warnings
    {
        return StatusCode::CONFLICT;
    }
    if server
        .authorization_claimed
        .swap(true, std::sync::atomic::Ordering::SeqCst)
    {
        return StatusCode::CONFLICT;
    }
    drop(current);
    if server
        .commands
        .send(Action::Authorization(approval))
        .await
        .is_err()
    {
        return StatusCode::CONFLICT;
    }
    StatusCode::ACCEPTED
}
async fn cancel(AxumState(server): AxumState<Arc<Server>>, headers: HeaderMap) -> StatusCode {
    if !authenticated(&headers, &server) {
        return StatusCode::UNAUTHORIZED;
    }
    if server.status.lock().await.state.terminal() {
        return StatusCode::CONFLICT;
    }
    if server.commands.send(Action::Cancel).await.is_err() {
        return StatusCode::CONFLICT;
    }
    StatusCode::ACCEPTED
}

/// Choose the image of a new run. Nothing is returned when the professor cancels it.
///
/// # Parameters
/// - `plan`: compiled plan without an image.
/// - `cache`: shared immutable cache root.
/// - `actions`: requests received while the image is chosen, which can include a download.
async fn choose_image(
    plan: &planning::CompiledPlan,
    cache: &Path,
    actions: &mut mpsc::Receiver<Action>,
) -> Result<Option<ResolvedImage>> {
    let provider = crate::providers::provider_for(plan.provider_kind()?)?;
    let request = plan.image_request();
    let [url, sha512, version] =
        [request.url, request.sha512, request.version].map(|text| text.map(str::to_owned));
    let deadline = std::time::Instant::now() + plan.preparation_timeout();
    let cache = cache.to_owned();
    cancellable(actions, move |stop| {
        let request = ImageRequest {
            url: url.as_deref(),
            sha512: sha512.as_deref(),
            version: version.as_deref(),
        };
        provider.resolve_image(&request, &cache, deadline, &stop)
    })
    .await
}

/// Do a long step of the preparation. Nothing is returned when the professor cancels it.
///
/// # Parameters
/// - `actions`: requests received meanwhile.
/// - `step`: work, which has to stop soon after its signal is set.
async fn cancellable<T: Send + 'static>(
    actions: &mut mpsc::Receiver<Action>,
    step: impl FnOnce(Arc<std::sync::atomic::AtomicBool>) -> Result<T> + Send + 'static,
) -> Result<Option<T>> {
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = cancel.clone();
    let mut search = tokio::task::spawn_blocking(move || step(stop));
    let found = loop {
        tokio::select! {
            found = &mut search => break found.map_err(|error| error.to_string())?,
            Some(_) = actions.recv() => cancel.store(true, std::sync::atomic::Ordering::SeqCst),
        }
    };
    if cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(None);
    }
    found.map(Some)
}

/// Why a retry ended before it changed the run.
enum Stopped {
    Cancelled,
    Failed(String),
}

impl From<String> for Stopped {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// Compare the run with the current project, ask for authorization and change the run.
///
/// The run is not changed until the last step, so an error or a cancellation leaves it as it was.
///
/// # Returns
/// The plan of the whole run and the configuration of its platform.
async fn start_retry(
    request: RetryRequest,
    active: &Active,
    group: Option<String>,
    authorization_timeout: Duration,
    provider: Arc<dyn thot_core::sandbox_contracts::provider::SandboxProvider>,
    server: &Server,
    actions: &mut mpsc::Receiver<Action>,
) -> std::result::Result<(Value, ProviderConfiguration), Stopped> {
    let (runtime, _, cache) = paths()?;
    let installed = thot_core::on_demand::Installation::installed();
    let project = active.project.clone();
    let compiled = tokio::task::spawn_blocking(move || {
        planning::prepare_run(
            &project,
            true,
            group.as_deref(),
            &[],
            &thot_core::on_demand::Installation::installed(),
        )
    })
    .await
    .map_err(|error| error.to_string())??;
    let run = active.run.clone();
    let (compiled, mut prepared) = cancellable(actions, move |stop| {
        let prepared =
            crate::retry::prepare(&run, &compiled, &request.students, &request.tests, stop)?;
        Ok((compiled, prepared))
    })
    .await?
    .ok_or(Stopped::Cancelled)?;
    if prepared.nothing_to_do() {
        return Err(Stopped::Failed(crate::retry::COMPLETE.into()));
    }
    if prepared.image.is_none() {
        let image = choose_image(&compiled, &cache, actions)
            .await?
            .ok_or(Stopped::Cancelled)?;
        prepared.set_image(&image)?;
    }
    let staged = active
        .run
        .join(crate::sandbox_repository::on_demand::STAGED_PLAN);
    compiled.stage_files(&staged)?;
    let mut configuration = planning::configuration_from_value(
        &prepared.envelope["plan"],
        &installed.catalog,
        &staged,
    )?;
    let checked = configuration.clone();
    tokio::task::spawn_blocking(move || provider.preflight(&checked, &cache))
        .await
        .map_err(|error| error.to_string())??;
    let warnings: Vec<String> = serde_json::from_value(prepared.envelope["plan"]["risks"].clone())
        .map_err(|error| error.to_string())?;
    {
        let mut current = server.status.lock().await;
        current.digest = prepared.envelope["digest"].as_str().map(str::to_owned);
        current.warnings = warnings.clone();
    }
    let mut approval = None;
    if !warnings.is_empty() {
        transition(&runtime, server, State::AwaitingAuthorization, None, None).await?;
        match tokio::time::timeout(authorization_timeout, actions.recv()).await {
            Ok(Some(Action::Authorization(answer))) if answer.approve => approval = Some(answer),
            Ok(Some(_)) => return Err(Stopped::Cancelled),
            _ => return Err(Stopped::Failed("authorization timed out".into())),
        }
    } else if actions.try_recv().is_ok() {
        return Err(Stopped::Cancelled);
    }
    persist(
        &runtime,
        Command::ApplyRetry {
            run_id: active.run_id.clone(),
            plan: prepared.envelope.clone(),
            retry: prepared.plan,
            approval,
        },
    )
    .await?;
    configuration.files = active.run.clone();
    Ok((prepared.envelope, configuration))
}

/// Retries preserve the terminal notification until the agent acknowledges its durable write.
async fn persist(runtime: &Path, command: Command) -> Result<()> {
    loop {
        match rpc(runtime, &command) {
            Ok(_) => return Ok(()),
            Err(error) if error.starts_with("agent transport:") => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(error) => return Err(error),
        }
    }
}

async fn transition(
    runtime: &Path,
    server: &Server,
    state: State,
    error: Option<String>,
    attention: Option<Attention>,
) -> Result<()> {
    let run_id = server.status.lock().await.run_id.clone();
    persist(
        runtime,
        Command::State {
            run_id,
            state: state.clone(),
            error: error.clone(),
            attention: attention.clone(),
        },
    )
    .await?;
    let mut status = server.status.lock().await;
    status.state = state;
    status.error = error;
    status.attention = attention;
    Ok(())
}

/// Choose the final state of a run and what to save with it.
///
/// Only an error that stopped the class makes the run fail. Problems of single students are
/// found in their saved results, so they are the same after an engine restart.
///
/// # Parameters
/// - `result`: how the execution ended.
/// - `run`: run directory containing the frozen plan and the student results.
pub(crate) fn final_state(
    result: Result<RunOutcome>,
    run: &Path,
) -> (State, Option<String>, Option<Attention>) {
    match result {
        Ok(RunOutcome::Cancelled) => (State::Cancelled, None, None),
        Ok(RunOutcome::Completed) => match crate::attention::run_attention(run) {
            Ok(attention) => (State::Completed, None, Some(attention)),
            Err(error) => (State::Failed, Some(error), None),
        },
        Err(error) => (State::Failed, Some(error), None),
    }
}

#[tokio::main]
pub async fn engine_main(
    provider: Arc<dyn thot_core::sandbox_contracts::provider::SandboxProvider>,
) -> Result<()> {
    let bootstrap: Bootstrap =
        serde_json::from_reader(io::stdin()).map_err(|error| error.to_string())?;
    // fd 3 is the inherited account lock. Keep it open until the process exits.
    if unsafe { libc::fcntl(3, libc::F_GETFD) } < 0 {
        return Err("engine has no inherited account lock".into());
    }
    // Keep the account lock in this engine, never in helper tools or daemons.
    if unsafe { libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err("cannot protect inherited account lock".into());
    }
    let (runtime, _, _) = paths()?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| error.to_string())?;
    let endpoint = format!(
        "http://{}",
        listener.local_addr().map_err(|error| error.to_string())?
    );
    let status = crate::sandbox_repository::on_demand::read_status(&bootstrap.active.run)?;
    let (sender, mut actions) = mpsc::channel(8);
    let server = Arc::new(Server {
        token: bootstrap.token,
        authorization_claimed: std::sync::atomic::AtomicBool::new(false),
        status: Mutex::new(ControlStatus::from_status(
            status,
            bootstrap.active.project.clone(),
        )),
        commands: sender,
    });
    let router = Router::new()
        .route("/v1/status", get(status_handler))
        .route("/v1/authorization", post(authorize))
        .route("/v1/cancel", post(cancel))
        .with_state(server.clone());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let service = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
    });
    durable(
        &runtime.join("endpoint.json"),
        &serde_json::json!({"run_id": bootstrap.active.run_id, "endpoint": endpoint}),
    )?;
    persist(
        &runtime,
        Command::Ready {
            run_id: bootstrap.active.run_id.clone(),
            endpoint,
        },
    )
    .await?;
    let installed = thot_core::on_demand::Installation::installed();
    let (value, configuration, cache) = if bootstrap.resume {
        let catalog = installed.catalog.clone();
        let run = bootstrap.active.run.clone();
        let recovered = tokio::task::spawn_blocking(move || -> Result<_> {
            let value = crate::recovery::frozen(&run)?;
            crate::recovery::approved(&run, &value)?;
            crate::recovery::verify_tools(&value, &catalog, &run)?;
            let configuration = planning::configuration_from_value(&value["plan"], &catalog, &run)?;
            Ok((value, configuration))
        })
        .await
        .map_err(|e| e.to_string())?;
        let (value, configuration) = match recovered {
            Ok(value) => value,
            Err(error) => {
                transition(
                    &runtime,
                    &server,
                    State::Failed,
                    Some(format!("recovery refused: {error}")),
                    None,
                )
                .await?;
                let _ = stop.send(());
                let _ = service.await;
                return Ok(());
            }
        };
        {
            let mut status = server.status.lock().await;
            status.digest = value["digest"].as_str().map(str::to_owned);
            status.warnings = serde_json::from_value(value["plan"]["risks"].clone())
                .map_err(|e| e.to_string())?;
        }
        let (_, _, cache) = paths()?;
        (value, configuration, cache)
    } else if let Some(request) = bootstrap.retry.clone() {
        transition(&runtime, &server, State::Validating, None, None).await?;
        let started = start_retry(
            request,
            &bootstrap.active,
            bootstrap.group.clone(),
            Duration::from_secs(bootstrap.authorization_timeout_seconds),
            provider.clone(),
            &server,
            &mut actions,
        )
        .await;
        match started {
            Ok((value, configuration)) => (value, configuration, paths()?.2),
            Err(stopped) => {
                let (state, error) = match stopped {
                    Stopped::Cancelled => (State::Cancelled, None),
                    Stopped::Failed(error) => (State::Failed, Some(error)),
                };
                transition(&runtime, &server, state, error, None).await?;
                let _ = stop.send(());
                let _ = service.await;
                return Ok(());
            }
        }
    } else {
        transition(&runtime, &server, State::Validating, None, None).await?;
        let project = bootstrap.active.project.clone();
        let group = bootstrap.group.clone();
        let students = bootstrap.students.clone();
        let compilation = tokio::task::spawn_blocking(move || {
            planning::prepare_run(
                &project,
                true,
                group.as_deref(),
                &students,
                &thot_core::on_demand::Installation::installed(),
            )
        });
        let mut plan = match compilation.await.map_err(|error| error.to_string())? {
            Ok(plan) => plan,
            Err(error) => {
                transition(&runtime, &server, State::Failed, Some(error), None).await?;
                let _ = stop.send(());
                let _ = service.await;
                return Ok(());
            }
        };
        // The plan keeps this image, so the whole class and a resumed run use the same one.
        let (_, _, cache) = paths()?;
        match choose_image(&plan, &cache, &mut actions).await {
            Ok(Some(image)) => plan.set_image(image)?,
            outcome => {
                let (state, error) = match outcome {
                    Err(error) => (State::Failed, Some(error)),
                    _ => (State::Cancelled, None),
                };
                transition(&runtime, &server, state, error, None).await?;
                let _ = stop.send(());
                let _ = service.await;
                return Ok(());
            }
        }
        // The local agent copies these files into the run when it saves the plan.
        let run = bootstrap.active.run.clone();
        let staged = run.join(crate::sandbox_repository::on_demand::STAGED_PLAN);
        if let Err(error) = plan.stage_files(&staged) {
            transition(&runtime, &server, State::Failed, Some(error), None).await?;
            let _ = stop.send(());
            let _ = service.await;
            return Ok(());
        }
        let mut configuration = plan.provider_configuration(&installed.catalog, &staged)?;
        let preflight_provider = provider.clone();
        let preflight_configuration = configuration.clone();
        let preflight_cache = cache.clone();
        let checked = tokio::task::spawn_blocking(move || {
            preflight_provider.preflight(&preflight_configuration, &preflight_cache)
        })
        .await
        .map_err(|error| error.to_string())?;
        if let Err(error) = checked {
            transition(&runtime, &server, State::Failed, Some(error), None).await?;
            let _ = stop.send(());
            let _ = service.await;
            return Ok(());
        }
        persist(
            &runtime,
            Command::Freeze {
                run_id: bootstrap.active.run_id.clone(),
                plan: serde_json::to_value(&plan).map_err(|error| error.to_string())?,
            },
        )
        .await?;
        configuration.files = run;
        let value = serde_json::to_value(&plan).map_err(|error| error.to_string())?;
        {
            let mut current = server.status.lock().await;
            current.digest = Some(plan.digest().into());
            current.warnings = serde_json::from_value(value["plan"]["risks"].clone())
                .map_err(|error| error.to_string())?;
        }
        let warnings = server.status.lock().await.warnings.clone();
        if !warnings.is_empty() {
            transition(&runtime, &server, State::AwaitingAuthorization, None, None).await?;
            let action = tokio::time::timeout(
                Duration::from_secs(bootstrap.authorization_timeout_seconds),
                actions.recv(),
            )
            .await;
            match action {
                Ok(Some(Action::Authorization(approval))) => {
                    let approved = approval.approve;
                    persist(
                        &runtime,
                        Command::Approval {
                            run_id: bootstrap.active.run_id.clone(),
                            approval,
                        },
                    )
                    .await?;
                    if !approved {
                        transition(&runtime, &server, State::Cancelled, None, None).await?;
                        let _ = stop.send(());
                        let _ = service.await;
                        return Ok(());
                    }
                }
                Ok(Some(_)) => {
                    transition(&runtime, &server, State::Cancelled, None, None).await?;
                    let _ = stop.send(());
                    let _ = service.await;
                    return Ok(());
                }
                _ => {
                    transition(
                        &runtime,
                        &server,
                        State::Failed,
                        Some("authorization timed out".into()),
                        None,
                    )
                    .await?;
                    let _ = stop.send(());
                    let _ = service.await;
                    return Ok(());
                }
            }
        }
        (value, configuration, cache)
    };
    // A retry has already changed the run, so it is cancelled like a run in progress.
    if !bootstrap.resume && bootstrap.retry.is_none() && actions.try_recv().is_ok() {
        transition(&runtime, &server, State::Cancelled, None, None).await?;
    } else {
        transition(&runtime, &server, State::Running, None, None).await?;
        let running = Arc::new(crate::execution::Running {
            cancel: Default::default(),
            channel: Arc::new(std::sync::Mutex::new(None)),
        });
        // A download belongs to the local agent, so it has to be told separately. This has its
        // own thread because the agent may be restarting.
        let cancel = {
            let (running, runtime) = (running.clone(), runtime.clone());
            let run_id = bootstrap.active.run_id.clone();
            move || {
                running.cancel();
                let (runtime, run_id) = (runtime.clone(), run_id.clone());
                std::thread::spawn(move || {
                    let _ = durable_rpc(&runtime, &Command::CancelAcquire { run_id });
                });
            }
        };
        if actions.try_recv().is_ok() {
            cancel();
        }
        let worker_running = running.clone();
        let updates = server.clone();
        let mut work = tokio::task::spawn_blocking(move || {
            let run = bootstrap.active.run.clone();
            let run_id = bootstrap.active.run_id.clone();
            if bootstrap.resume {
                crate::recovery::reconcile(
                    provider.as_ref(),
                    &run,
                    &cache,
                    &mut crate::recovery::active_owner(&runtime, &run_id),
                )?;
                durable_rpc(
                    &runtime,
                    &Command::Unfinished {
                        run_id: run_id.clone(),
                        outcome: "interrupted".into(),
                        all: false,
                    },
                )?;
                if bootstrap.recovery_exhausted {
                    return Err("engine recovery budget exhausted; verified resources removed and evidence preserved".into());
                }
            }
            if bootstrap.resume {
                provider.preflight(&configuration, &cache)?;
            }
            let history = crate::recovery::history(&run)?;
            updates.status.blocking_lock().progress = history.committed;
            let result = crate::execution::execute(
                value,
                provider,
                configuration,
                installed.catalog,
                bootstrap.active,
                runtime.clone(),
                cache,
                worker_running,
                history,
                move |progress| {
                    updates.status.blocking_lock().progress = progress;
                },
            );
            if matches!(result, Ok(RunOutcome::Cancelled)) {
                durable_rpc(
                    &runtime,
                    &Command::Unfinished {
                        run_id: run_id.clone(),
                        outcome: "cancelled".into(),
                        all: true,
                    },
                )?;
            }
            for evaluation in crate::grading::evaluate_run(&run)? {
                durable_rpc(
                    &runtime,
                    &Command::Evaluation {
                        run_id: run_id.clone(),
                        evaluation,
                    },
                )?;
            }
            Ok(final_state(result, &run))
        });
        let result: Result<_> = loop {
            tokio::select! {
                result=&mut work=>break result.map_err(|error|error.to_string())?,
                action=actions.recv()=>{if action.is_some(){cancel();}}
            }
        };
        let (runtime, _, _) = paths()?;
        let (state, error, attention) =
            result.unwrap_or_else(|error| (State::Failed, Some(error), None));
        transition(&runtime, &server, state, error, attention).await?;
    }
    let _ = stop.send(());
    let _ = service.await;
    Ok(())
}
async fn status_handler(
    state: AxumState<Arc<Server>>,
    headers: HeaderMap,
) -> std::result::Result<Json<ControlStatus>, StatusCode> {
    status(state, headers).await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn server() -> (Arc<Server>, mpsc::Receiver<Action>) {
        let (commands, receiver) = mpsc::channel(8);
        (
            Arc::new(Server {
                token: "private".into(),
                authorization_claimed: std::sync::atomic::AtomicBool::new(false),
                status: Mutex::new(ControlStatus {
                    version: 1,
                    run_id: "run_test".into(),
                    project: "/project".into(),
                    state: State::AwaitingAuthorization,
                    progress: 0,
                    warnings: vec!["student-network".into()],
                    error: None,
                    digest: Some("digest".into()),
                    attention: None,
                }),
                commands,
            }),
            receiver,
        )
    }
    fn headers(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
        headers
    }
    fn approval() -> Authorization {
        Authorization {
            version: 1,
            run_id: "run_test".into(),
            digest: "digest".into(),
            risks: vec!["student-network".into()],
            approve: true,
        }
    }
    #[tokio::test]
    async fn control_authentication_and_exact_pending_approval_are_required() {
        let (server, mut receiver) = server();
        assert_eq!(
            cancel(AxumState(server.clone()), headers("wrong")).await,
            StatusCode::UNAUTHORIZED
        );
        let mut wrong = approval();
        wrong.digest = "wrong".into();
        assert_eq!(
            authorize(AxumState(server.clone()), headers("private"), Json(wrong)).await,
            StatusCode::CONFLICT
        );
        assert!(receiver.try_recv().is_err());
        assert_eq!(
            authorize(
                AxumState(server.clone()),
                headers("private"),
                Json(approval())
            )
            .await,
            StatusCode::ACCEPTED
        );
        assert!(matches!(
            receiver.recv().await,
            Some(Action::Authorization(_))
        ));
        assert_eq!(
            authorize(
                AxumState(server.clone()),
                headers("private"),
                Json(approval())
            )
            .await,
            StatusCode::CONFLICT
        );
    }
    #[tokio::test]
    async fn terminal_status_remains_inspectable_and_rejects_control() {
        let (server, _) = server();
        server.status.lock().await.state = State::Completed;
        assert_eq!(
            status(AxumState(server.clone()), headers("private"))
                .await
                .unwrap()
                .0
                .state,
            State::Completed
        );
        assert_eq!(
            cancel(AxumState(server.clone()), headers("private")).await,
            StatusCode::CONFLICT
        );
        assert_eq!(
            authorize(AxumState(server), headers("private"), Json(approval())).await,
            StatusCode::CONFLICT
        );
    }
    #[tokio::test]
    async fn terminal_notification_replays_after_a_lost_acknowledgment() {
        let directory =
            std::env::temp_dir().join(format!("thot-terminal-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let listener =
            std::os::unix::net::UnixListener::bind(directory.join("agent.sock")).unwrap();
        let receiver = std::thread::spawn(move || {
            let mut messages = Vec::new();
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                let message: serde_json::Value = serde_json::from_reader(&mut socket).unwrap();
                messages.push(message);
                if attempt == 1 {
                    serde_json::to_writer(socket, &serde_json::json!({"acknowledged":true}))
                        .unwrap();
                }
            }
            assert_eq!(messages[0], messages[1]);
        });
        persist(
            &directory,
            Command::State {
                run_id: "run_test".into(),
                state: State::Completed,
                error: None,
                attention: None,
            },
        )
        .await
        .unwrap();
        receiver.join().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}
