//! Purpose: Plan, launch, inspect, and supervise v1 on-demand runs from the Thot CLI.
//! Author: Carlos; created 2026-10-22; last edited 2026-12-15.
use std::{
    error::Error,
    fs,
    io::{IsTerminal, Write},
    path::Path,
};
use thot_engine::{
    control::{self, Active, Launch},
    sandbox_repository::on_demand::{self as repository, State},
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
mod authorization;

/// Keep the terminal informed while a synchronous preparation step is running.
fn with_progress<T>(message: &str, operation: impl FnOnce() -> Result<T>) -> Result<T> {
    use std::sync::mpsc;
    eprintln!("Thot: {message}");
    let (stop, stopped) = mpsc::channel::<()>();
    let label = message.to_owned();
    let reporter = std::thread::spawn(move || {
        while let Err(mpsc::RecvTimeoutError::Timeout) =
            stopped.recv_timeout(std::time::Duration::from_secs(8))
        {
            eprintln!("Thot: still working — {label}");
        }
    });
    let result = operation();
    let _ = stop.send(());
    let _ = reporter.join();
    result
}

/// Compile and report either a selected v1 project plan or its effective YAML.
///
/// # Parameters
/// - `args`: optional project path and group selector.
/// - `show_effective`: print the compiled plan when true, otherwise print a summary.
pub fn validate_project(args: &[String], show_effective: bool) -> Result<()> {
    let (project, group, _) = selection(args, false)?;
    let plan = thot_engine::planning::compile(
        project.unwrap_or(Path::new(".")),
        project.is_some(),
        group,
        &thot_core::on_demand::Installation::installed(),
    )?;
    if show_effective {
        print!("{}", serde_yaml::to_string(&plan)?);
    } else {
        println!(
            "{} / {}: {} students, {} workflow nodes. Plan {}",
            plan.project_name(),
            plan.group(),
            plan.student_count(),
            plan.node_count(),
            plan.digest(),
        );
    }
    Ok(())
}

/// Parse project, group, and optional planning flags from command arguments.
///
/// # Parameters
/// - `args`: CLI argument slice to parse.
/// - `allow_plan`: permit one `--plan` flag when true.
fn selection(args: &[String], allow_plan: bool) -> Result<(Option<&Path>, Option<&str>, bool)> {
    let mut args = args.iter();
    let (mut project, mut group, mut plan) = (None, None, false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--project" if project.is_none() => {
                project = Some(Path::new(args.next().ok_or("--project needs a directory")?));
            }
            "--group" | "--instance" if group.is_none() => {
                group = Some(args.next().ok_or("--instance needs an ID")?.as_str());
            }
            "--plan" if allow_plan && !plan => plan = true,
            path if !path.starts_with('-') && project.is_none() => project = Some(Path::new(path)),
            _ => {
                return Err(
                    format!("unsupported or repeated run selection argument {arg:?}").into(),
                );
            }
        }
    }
    Ok((project, group, plan))
}

/// Request cancellation from the selected run's active local engine.
///
/// # Parameters
/// - `project`: selected v1 project root.
/// - `id`: optional run ID, defaulting to the current run.
pub fn request_cancel(project: &Path, id: Option<&str>) -> Result<()> {
    let path = repository::select(&thot_core::on_demand::discover(project, false)?, id)?;
    let active = active_for(&path)?;
    control::request(&active, "POST", "/v1/cancel", None)?;
    println!("Cancellation requested for {}", active.run_id);
    Ok(())
}
/// Load active engine metadata only when it owns the selected run path.
///
/// # Parameters
/// - `path`: selected run directory.
fn active_for(path: &Path) -> Result<Active> {
    let (runtime, _, _) = control::paths()?;
    let active: Active = serde_json::from_slice(&fs::read(runtime.join("active.json"))?)?;
    if active.run != path {
        return Err("selected run has no active engine".into());
    }
    Ok(active)
}
/// Approve or refuse the active run's exact frozen risk set.
///
/// # Parameters
/// - `approve`: approve risks when true, refuse the pending run otherwise.
pub fn authorize(approve: bool) -> Result<()> {
    let root = thot_core::on_demand::discover(Path::new("."), false)?;
    let path = repository::select(&root, None)?;
    let active = active_for(&path)?;
    let status = control::request(&active, "GET", "/v1/status", None)?;
    let decision = authorization::PendingDecision::from_status(&active, &status)?;
    authorization::submit(&active, &decision, approve)?;
    Ok(())
}
/// Print live status when available or the durable terminal status from disk.
///
/// # Parameters
/// - `project`: selected v1 project root.
/// - `id`: optional run ID, defaulting to the selected run.
/// - `_verbose`: reserved compatibility flag; currently unused.
/// - `_follow`: reserved compatibility flag; use `watch` instead.
pub fn inspect(project: &Path, id: Option<&str>, _verbose: bool, _follow: bool) -> Result<()> {
    let path = repository::select(&thot_core::on_demand::discover(project, false)?, id)?;
    let status = repository::read_status(&path)?;
    if !status.state.terminal()
        && let Ok(active) = active_for(&path)
        && let Ok(live) = control::request(&active, "GET", "/v1/status", None)
    {
        print!("{}", serde_yaml::to_string(&live)?);
        return Ok(());
    }
    print!("{}", serde_yaml::to_string(&status)?);
    Ok(())
}
/// Poll and print a selected run until its durable state becomes terminal.
///
/// # Parameters
/// - `project`: selected v1 project root.
/// - `id`: optional run ID, defaulting to the selected run.
pub fn watch(project: &Path, id: Option<&str>) -> Result<()> {
    let path = repository::select(&thot_core::on_demand::discover(project, false)?, id)?;
    loop {
        let status = repository::read_status(&path)?;
        inspect(project, Some(&status.run_id), false, false)?;
        if status.state.terminal() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}
/// Plan a selected v1 project, verify host authorization, and launch its detached engine.
///
/// # Parameters
/// - `args`: arguments following `thot run`, including optional project, group, and plan flag.
pub fn run(args: &[String]) -> Result<()> {
    if args.first().is_some_and(|arg| arg == "checks") {
        return reevaluate_checks(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "cancel") {
        return request_cancel(Path::new("."), args.get(1).map(String::as_str));
    }
    if args == ["list"] {
        let root = thot_core::on_demand::discover(Path::new("."), false)?;
        for entry in fs::read_dir(root.join("runs"))? {
            let entry = entry?;
            if let Some(id) = entry.file_name().to_str()
                && repository::select(&root, Some(id)).is_ok()
            {
                inspect(&root, Some(id), false, false)?;
            }
        }
        return Ok(());
    }
    let (project, group, show_plan) = selection(args, true)?;
    let install = thot_core::on_demand::Installation::installed();
    let start = project.unwrap_or(Path::new("."));
    if show_plan {
        let plan = with_progress("planning the assessment", || {
            Ok(thot_engine::planning::prepare_run(
                start,
                project.is_some(),
                group,
                &install,
            )?)
        })?;
        print!("{}", serde_yaml::to_string(&plan)?);
        return Ok(());
    }
    eprintln!("Welcome to Thot.");
    let group = prepare_csv_instance(start, project.is_some(), group)?;
    let plan = with_progress("planning the assessment", || {
        Ok(thot_engine::planning::prepare_run(
            start,
            project.is_some(),
            group.as_deref(),
            &install,
        )?)
    })?;
    eprintln!("Thot: plan ready; checking launch requirements.");
    let frozen: serde_json::Value = serde_json::to_value(plan)?;
    let needs_drive = frozen["plan"]["sources"]
        .as_object()
        .is_some_and(|sources| sources.values().any(|source| source["kind"] == "drive"));
    if needs_drive {
        eprintln!("Thot: checking Google Drive authorization.");
        thot_delivery::drive::HostAuth::load(true)
            .and_then(|mut auth| auth.ensure_authorized())
            .map_err(|error| error.reason)?;
    }
    let root = thot_core::on_demand::discover(start, project.is_some())?;
    eprintln!("Thot: starting the run engine.");
    let active = control::launch(Launch {
        project: root,
        group,
    })?;
    println!("Run {}\n{}", active.run_id, active.run.display());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut fallback_printed = false;
    let mut submitted = false;
    let mut displayed: Option<authorization::PendingDecision> = None;
    let mut local_refusal = false;
    let mut engine_confirmed = false;
    let mut last_status_error: Option<String> = None;
    let stdin = std::io::stdin();
    let stderr = std::io::stderr();
    let interactive = stdin.is_terminal() && stderr.is_terminal();
    loop {
        let persisted = repository::read_status(&active.run)?;
        if persisted.state.terminal() {
            if persisted.state == State::Completed {
                return Ok(());
            }
            if local_refusal && persisted.state == State::Cancelled {
                return Err("run cancelled after local authorization refusal".into());
            }
            return Err(persisted
                .error
                .unwrap_or_else(|| format!("run ended as {:?}", persisted.state))
                .into());
        }
        let current = match active_for(&active.run) {
            Ok(current) => current,
            Err(_) if repository::read_status(&active.run)?.state.terminal() => continue,
            Err(error) => return Err(error),
        };
        if current.endpoint.is_some() {
            match control::request(&current, "GET", "/v1/status", None) {
                Ok(status) => {
                    engine_confirmed = true;
                    last_status_error = None;
                    if status.state == State::Running {
                        return Ok(());
                    }
                    if status.state == State::AwaitingAuthorization && !submitted {
                        let pending =
                            authorization::PendingDecision::from_status(&current, &status)?;
                        if interactive {
                            if displayed.as_ref() != Some(&pending) {
                                let mut output = stderr.lock();
                                authorization::begin(&current, &pending, &mut output)?;
                                displayed = Some(pending.clone());
                            }
                            let mut input = stdin.lock();
                            let mut output = stderr.lock();
                            match authorization::poll_answer(&mut input, &mut output) {
                                Ok(Some(Some(answer))) => {
                                    let refreshed = active_for(&active.run)?;
                                    if refreshed.run_id != pending.run_id
                                        || refreshed.project != current.project
                                    {
                                        return Err(
                                            "engine identity changed while awaiting authorization"
                                                .into(),
                                        );
                                    }
                                    let latest =
                                        control::request(&refreshed, "GET", "/v1/status", None)?;
                                    if latest.state != State::AwaitingAuthorization {
                                        submitted = true;
                                    } else {
                                        let fresh = authorization::PendingDecision::from_status(
                                            &refreshed, &latest,
                                        )?;
                                        if fresh != pending {
                                            authorization::begin(&refreshed, &fresh, &mut output)?;
                                            displayed = Some(fresh);
                                        } else {
                                            match authorization::submit(
                                                &refreshed, &pending, answer,
                                            ) {
                                                Ok(()) => {
                                                    submitted = true;
                                                    local_refusal = !answer;
                                                }
                                                Err(error) => {
                                                    match control::request(&refreshed, "GET", "/v1/status", None) {
                                                    Ok(latest) if latest.state != State::AwaitingAuthorization => submitted = true,
                                                    _ => return Err(format!("authorization submission for run {} is uncertain ({error}); inspect the run and use thot authorize --approve or --refuse if it remains pending", pending.run_id).into()),
                                                }
                                                }
                                            }
                                        }
                                    }
                                }
                                Ok(Some(None)) => {
                                    authorization::print_fallback(&current.project, &mut output)?;
                                    submitted = true;
                                }
                                Ok(None) => {}
                                Err(error) => {
                                    writeln!(
                                        output,
                                        "Could not read authorization answer: {error}"
                                    )?;
                                    authorization::print_fallback(&current.project, &mut output)?;
                                    submitted = true;
                                }
                            }
                        } else if !fallback_printed {
                            authorization::print_fallback(&current.project, &mut stderr.lock())?;
                            fallback_printed = true;
                            submitted = true;
                        }
                    }
                }
                Err(error) => {
                    if last_status_error.as_deref() != Some(&error) {
                        writeln!(
                            stderr.lock(),
                            "Waiting for run {} status: {error}",
                            active.run_id
                        )?;
                        last_status_error = Some(error);
                    }
                }
            }
        }
        if !engine_confirmed && std::time::Instant::now() >= deadline {
            return Err("engine startup confirmation timed out; inspect thot status".into());
        }
        if local_refusal && repository::read_status(&active.run)?.state == State::Cancelled {
            return Err("run cancelled after local authorization refusal".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Prepare the selected CSV-backed instance before compiling a new run.
///
/// Prepared legacy instances without a roster continue through the existing path.
/// Ambiguous CSV-only projects stop before any run is frozen or launched.
fn prepare_csv_instance(
    start: &Path,
    explicit: bool,
    selected: Option<&str>,
) -> Result<Option<String>> {
    let root = thot_core::on_demand::discover(start, explicit)?;
    let instances = root.join("instances");
    let mut candidates = if instances.is_dir() {
        fs::read_dir(&instances)?
            .filter_map(std::result::Result::ok)
            .filter(|entry| {
                entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && entry.path().join("students.csv").is_file()
            })
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    candidates.sort();
    let id = match selected {
        Some(id) if candidates.iter().any(|candidate| candidate == id) => id.to_owned(),
        Some(id) => return Ok(Some(id.to_owned())),
        None => match candidates.as_slice() {
            [] => return Ok(None),
            [id] => id.clone(),
            _ => {
                return Err(format!(
                    "select an instance with --instance ({})",
                    candidates.join(", ")
                )
                .into());
            }
        },
    };
    eprintln!("Thot: preparing roster for instance {id}.");
    crate::instance::prepare(
        start,
        &[
            "--project".into(),
            root.display().to_string(),
            "--instance".into(),
            id.clone(),
        ],
    )?;
    Ok(Some(id))
}

/// Recompute checks, rubrics, and grades for a terminal run from committed test evidence.
///
/// # Parameters
/// - `args`: optional run ID; without one, the project's selected run is used.
fn reevaluate_checks(args: &[String]) -> Result<()> {
    if args.len() > 1 || args.first().is_some_and(|id| id.starts_with('-')) {
        return Err("usage: thot run checks [RUN_ID]".into());
    }
    let root = thot_core::on_demand::discover(Path::new("."), false)?;
    let run = repository::select(&root, args.first().map(String::as_str))?;
    let (runtime, _, cache) = control::paths()?;
    let writer = repository::RunWriter::reopen(&run, &cache, &runtime)?;
    if !matches!(writer.status().state, State::Completed | State::Failed) {
        return Err("checks can only be reevaluated after a run is completed or failed".into());
    }
    let project = writer.status().project.clone();
    let group = writer.status().group.clone();
    let candidate = thot_engine::planning::prepare_run(
        &project,
        true,
        group.as_deref(),
        &thot_core::on_demand::Installation::installed(),
    )?;
    writer.update_evaluation_plan(&candidate)?;
    let evaluations = thot_engine::grading::evaluate_run_fresh(&run)?;
    for evaluation in evaluations {
        writer.replace_evaluation(evaluation)?;
    }
    println!(
        "Updated the evaluation plan and reevaluated checks, rubrics, and grades for {}",
        writer.status().run_id
    );
    Ok(())
}

#[cfg(test)]
mod instance_preparation_tests {
    use super::prepare_csv_instance;
    use std::{fs, path::PathBuf, time::SystemTime};

    fn project() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "thot-run-preparation-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("instances/cohort")).expect("create instance");
        fs::create_dir_all(root.join("definition")).expect("create definition");
        fs::write(
            root.join("project.yaml"),
            "schema_version: thot.project/v1\nproject_id: fixture\n",
        )
        .expect("write project");
        fs::write(
            root.join("definition/assessment.yaml"),
            "schema_version: thot.assessment/v1\nname: Fixture\nplatforms: []\n",
        )
        .expect("write assessment");
        fs::write(
            root.join("instances/cohort/students.csv"),
            "student_id,site\nstudent-01,https://example.invalid\n",
        )
        .expect("write roster");
        root
    }

    #[test]
    fn auto_prepares_the_only_csv_instance_before_new_run_planning() {
        let root = project();
        let selected = prepare_csv_instance(&root, true, None).expect("prepare instance");
        assert_eq!(selected.as_deref(), Some("cohort"));
        assert!(root.join("instances/cohort/instance.yaml").is_file());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ambiguous_csv_instances_stop_before_preparing_either() {
        let root = project();
        fs::create_dir_all(root.join("instances/other")).expect("create second instance");
        fs::write(
            root.join("instances/other/students.csv"),
            "student_id\nstudent-02\n",
        )
        .expect("write second roster");
        let error = prepare_csv_instance(&root, true, None).expect_err("ambiguity must stop");
        assert!(error.to_string().contains("cohort, other"));
        assert!(!root.join("instances/cohort/instance.yaml").exists());
        assert!(!root.join("instances/other/instance.yaml").exists());
        let _ = fs::remove_dir_all(root);
    }
}
