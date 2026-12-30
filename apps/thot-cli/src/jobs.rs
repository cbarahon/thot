//! Purpose: Plan, launch, inspect, and supervise v1 on-demand runs from the Thot CLI.
//! Author: Carlos; created 2026-10-22; last edited 2026-12-15.
use std::{
    error::Error,
    fs,
    io::{IsTerminal, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};
use thot_engine::{
    attention::Attention,
    control::{self, Active, Launch, RetryRequest},
    sandbox_repository::on_demand::{self as repository, State},
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
mod authorization;
mod local;
mod status;
pub use status::{show, watch};

/// Exit code of a completed run in which some students need attention.
const NEEDS_ATTENTION: u8 = 3;

/// Report the end of a run and choose the exit code of the command.
///
/// - `status`: saved status of a run that has ended.
fn finished(status: &repository::Status) -> ExitCode {
    if status.state != State::Completed {
        return ExitCode::FAILURE;
    }
    match &status.attention {
        Some(attention) if attention.students > 0 => ExitCode::from(NEEDS_ATTENTION),
        _ => ExitCode::SUCCESS,
    }
}

/// Show which students need attention, when there are any.
fn print_attention(attention: Option<&Attention>) {
    if let Some(attention) = attention.filter(|attention| attention.students > 0) {
        eprintln!("{attention}");
    }
}

/// Write a duration as hours, minutes and seconds, such as `1 h 5 min`.
fn readable(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let parts = [
        (seconds / 3600, "h"),
        (seconds / 60 % 60, "min"),
        (seconds % 60, "s"),
    ]
    .into_iter()
    .filter(|(amount, _)| *amount > 0)
    .map(|(amount, unit)| format!("{amount} {unit}"))
    .collect::<Vec<_>>();
    if parts.is_empty() {
        "0 s".into()
    } else {
        parts.join(" ")
    }
}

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
    let plan = offline_plan(&selection(args, false)?)?;
    if show_effective {
        print!("{}", serde_yaml::to_string(&plan)?);
    } else {
        let frozen = serde_yaml::to_value(&plan)?;
        let snapshots = &frozen["plan"]["snapshots"];
        crate::instance::readiness(&snapshots["assessment"], &snapshots["instance"]);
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

/// What the professor chose to validate, plan or run.
#[derive(Debug, Default, PartialEq)]
struct RunSelection<'a> {
    project: Option<&'a Path>,
    instance: Option<&'a str>,
    /// Student IDs. Empty means the whole class.
    students: Vec<String>,
    plan: bool,
    /// Install missing packages without asking. Only for the local platform.
    yes: bool,
}

/// Parse project, instance, students and planning flags from command arguments.
///
/// # Parameters
/// - `args`: CLI argument slice to parse.
/// - `allow_plan`: accept the arguments of `thot run`: `--plan`, `--student` and `--yes`.
fn selection(args: &[String], allow_plan: bool) -> Result<RunSelection<'_>> {
    let mut args = args.iter();
    let mut selected = RunSelection::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--project" if selected.project.is_none() => {
                selected.project =
                    Some(Path::new(args.next().ok_or("--project needs a directory")?));
            }
            "--group" | "--instance" if selected.instance.is_none() => {
                selected.instance = Some(args.next().ok_or("--instance needs an ID")?.as_str());
            }
            "--student" if allow_plan => {
                let id = args.next().ok_or("--student needs a student ID")?;
                selected.students.push(id.clone());
            }
            "--plan" if allow_plan && !selected.plan => selected.plan = true,
            "--yes" if allow_plan => selected.yes = true,
            path if !path.starts_with('-') && selected.project.is_none() => {
                selected.project = Some(Path::new(path));
            }
            _ => {
                return Err(
                    format!("unsupported or repeated run selection argument {arg:?}").into(),
                );
            }
        }
    }
    Ok(selected)
}

/// Choose a run: the given one, the one in progress in this project, or the latest.
///
/// The run in progress is not always the latest, because an older one can be completed. Inside
/// the folder of an instance, only the runs of that instance are considered.
///
/// # Parameters
/// - `start`: folder where the command runs.
/// - `id`: run ID, if one was given.
pub fn chosen_run(start: &Path, id: Option<&str>) -> Result<std::path::PathBuf> {
    let root = thot_core::on_demand::discover(start, false)?;
    if id.is_some() {
        return Ok(repository::select(&root, id)?);
    }
    let instance = thot_core::on_demand::enclosing_instance(&root, start)?;
    if let Some(run) = running_in(&root) {
        // A run that has just started may not know its instance yet.
        let of_run = repository::read_status(&run)?.group;
        if instance.is_none() || of_run.is_none() || of_run == instance {
            return Ok(run);
        }
    }
    Ok(match instance {
        Some(instance) => repository::latest_of(&root, &instance)?,
        None => repository::select(&root, None)?,
    })
}

/// Find the run in progress of one project.
fn running_in(root: &Path) -> Option<std::path::PathBuf> {
    let (runtime, _, _) = control::paths().ok()?;
    let active: Active =
        serde_json::from_slice(&fs::read(runtime.join("active.json")).ok()?).ok()?;
    let runs = root.join("runs").canonicalize().ok()?;
    let status = repository::read_status(&active.run).ok()?;
    (active.run.parent() == Some(&runs) && !status.state.terminal()).then_some(active.run)
}

/// Request cancellation from the selected run's active local engine.
///
/// # Parameters
/// - `project`: selected v1 project root.
/// - `id`: optional run ID, defaulting to the current run.
pub fn request_cancel(project: &Path, id: Option<&str>) -> Result<()> {
    let path = chosen_run(project, id)?;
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
    let path = chosen_run(Path::new("."), None)?;
    let active = active_for(&path)?;
    let status = control::request(&active, "GET", "/v1/status", None)?;
    let decision = authorization::PendingDecision::from_status(&active, &status)?;
    authorization::submit(&active, &decision, approve)?;
    Ok(())
}
/// Print as YAML the live status when available or the durable terminal status from disk.
///
/// # Parameters
/// - `project`: selected v1 project root.
/// - `id`: optional run ID, defaulting to the selected run.
pub fn inspect(project: &Path, id: Option<&str>) -> Result<()> {
    let path = chosen_run(project, id)?;
    let status = repository::read_status(&path)?;
    if !status.state.terminal()
        && let Ok(active) = active_for(&path)
        && let Ok(live) = control::request(&active, "GET", "/v1/status", None)
    {
        print!("{}", serde_yaml::to_string(&live)?);
        return Ok(());
    }
    print!("{}", serde_yaml::to_string(&status)?);
    print_attention(status.attention.as_ref());
    Ok(())
}
/// Plan a selected v1 project, verify host authorization, and launch its detached engine.
///
/// # Parameters
/// - `args`: arguments following `thot run`, including optional project, instance, students
///   and plan flag.
pub fn run(args: &[String]) -> Result<ExitCode> {
    if args.first().is_some_and(|arg| arg == "checks") {
        reevaluate_checks(&args[1..])?;
        return Ok(ExitCode::SUCCESS);
    }
    if args.first().is_some_and(|arg| arg == "retry") {
        return retry(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "cancel") {
        request_cancel(Path::new("."), args.get(1).map(String::as_str))?;
        return Ok(ExitCode::SUCCESS);
    }
    if args == ["list"] {
        let start = Path::new(".");
        let root = thot_core::on_demand::discover(start, false)?;
        let instance = thot_core::on_demand::enclosing_instance(&root, start)?;
        for entry in fs::read_dir(root.join("runs"))? {
            let entry = entry?;
            if let Some(id) = entry.file_name().to_str()
                && let Ok(run) = repository::select(&root, Some(id))
                && (instance.is_none() || repository::read_status(&run)?.group == instance)
            {
                inspect(&root, Some(id))?;
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    let selected = selection(args, true)?;
    let project = selected.project;
    let install = thot_core::on_demand::Installation::installed();
    let start = project.unwrap_or(Path::new("."));
    if selected.plan {
        let mut plan = offline_plan(&selected)?;
        let image = planned_image(&mut plan);
        print!("{}", serde_yaml::to_string(&plan)?);
        if let Some(image) = image {
            eprintln!("{image}");
        }
        local::describe(&plan)?;
        if !plan.test_packages().is_empty() {
            let packages = plan.test_packages().iter().map(String::as_str);
            eprintln!(
                "Packages added for the tests: {}",
                packages.collect::<Vec<_>>().join(", ")
            );
        }
        eprintln!(
            "Longest possible time per student: {} ({} selected), plus the time to copy files and save results.",
            readable(plan.longest_student_time()),
            plan.student_count(),
        );
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!("Welcome to Thot.");
    let group = prepare_csv_instance(start, project.is_some(), selected.instance)?;
    let plan = with_progress("planning the assessment", || {
        Ok(thot_engine::planning::prepare_run(
            start,
            project.is_some(),
            group.as_deref(),
            &selected.students,
            &install,
        )?)
    })?;
    eprintln!("Thot: plan ready; checking launch requirements.");
    local::describe(&plan)?;
    if calculates_digest(&plan) {
        eprintln!(
            "Thot: platform.image_sha512 is not set. The image is downloaded before the run starts, unless it has not changed since the last run."
        );
    }
    ensure_drive(&plan)?;
    local::ensure_packages(&plan, selected.yes)?;
    let root = thot_core::on_demand::discover(start, project.is_some())?;
    eprintln!("Thot: starting the run engine.");
    let active = control::launch(Launch {
        project: root,
        group,
        students: selected.students,
    })?;
    println!("Run {}\n{}", active.run_id, active.run.display());
    supervise(&active)
}

/// Check the access to Google Drive, if the project uses it.
fn ensure_drive(plan: &thot_engine::planning::CompiledPlan) -> Result<()> {
    let compiled = serde_json::to_value(plan)?;
    let needs_drive = compiled["plan"]["sources"]
        .as_object()
        .is_some_and(|sources| sources.values().any(|source| source["kind"] == "drive"));
    if needs_drive {
        eprintln!("Thot: checking Google Drive authorization.");
        thot_delivery::drive::HostAuth::load(true)
            .and_then(|mut auth| auth.ensure_authorized())
            .map_err(|error| error.reason)?;
    }
    Ok(())
}

/// What `thot run retry` has to complete.
#[derive(Debug, Default, PartialEq)]
struct RetrySelection {
    run: Option<String>,
    students: Vec<String>,
    tests: Vec<String>,
    plan: bool,
    yes: bool,
}

/// Parse the arguments that follow `thot run retry`.
fn retry_selection(args: &[String]) -> Result<RetrySelection> {
    let mut args = args.iter();
    let mut selected = RetrySelection::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--student" => {
                let id = args.next().ok_or("--student needs a student ID")?;
                selected.students.push(id.clone());
            }
            "--test" => {
                let id = args.next().ok_or("--test needs a test ID")?;
                selected.tests.push(id.clone());
            }
            "--plan" if !selected.plan => selected.plan = true,
            "--yes" => selected.yes = true,
            id if !id.starts_with('-') && selected.run.is_none() => {
                selected.run = Some(id.to_owned());
            }
            _ => {
                return Err(
                    "usage: thot run retry [RUN_ID] [--plan] [--student ID]... [--test ID]... [--yes]"
                        .into(),
                );
            }
        }
    }
    Ok(selected)
}

/// Complete a finished run: execute only what has no result, and grade it again.
///
/// # Parameters
/// - `args`: arguments that follow `thot run retry`.
fn retry(args: &[String]) -> Result<ExitCode> {
    let selected = retry_selection(args)?;
    let run = chosen_run(Path::new("."), selected.run.as_deref())?;
    let mut status = repository::read_status(&run)?;
    if !status.state.terminal() && !selected.plan && control::wake_agent(&run.canonicalize()?)? {
        status = repository::read_status(&run)?;
        if !status.state.terminal() {
            println!(
                "Run {} had been interrupted, and now it continues. Follow it with thot status --watch, and use thot run retry again if something is still missing.",
                status.run_id
            );
            return Ok(ExitCode::SUCCESS);
        }
    }
    if !status.state.terminal() {
        return Err(format!(
            "run {} has not finished; use thot status or thot cancel",
            status.run_id
        )
        .into());
    }
    let root = repository::project_of(&run)?;
    let plan = if selected.plan {
        offline_plan(&RunSelection {
            project: Some(&root),
            instance: status.group.as_deref(),
            ..RunSelection::default()
        })?
    } else {
        let group = prepare_csv_instance(&root, true, status.group.as_deref())?;
        with_progress("planning the assessment", || {
            Ok(thot_engine::planning::prepare_run(
                &root,
                true,
                group.as_deref(),
                &[],
                &thot_core::on_demand::Installation::installed(),
            )?)
        })?
    };
    if !selected.plan {
        ensure_drive(&plan)?;
    }
    let prepared = with_progress(
        "comparing the run with the project and the submissions",
        || {
            Ok(thot_engine::retry::prepare(
                &run,
                &plan,
                &selected.students,
                &selected.tests,
                Default::default(),
            )?)
        },
    )?;
    for warning in &prepared.plan.warnings {
        eprintln!("Warning: {warning}");
    }
    if prepared.nothing_to_do() {
        println!("The run is already complete");
        return Ok(ExitCode::SUCCESS);
    }
    if prepared.plan.steps.is_empty() {
        println!(
            "Every test of {} has a result. The run only has to be graded.",
            status.run_id
        );
    } else {
        println!(
            "Tests to execute in {}:\n{}",
            status.run_id,
            prepared.plan.summary()
        );
    }
    match &prepared.image {
        Some(image) => eprintln!("{}", image.summary()),
        None if !plan.provider_kind()?.uses_image() => {}
        None => eprintln!(
            "Warning: the project asks for another image than the run used, so these tests run on another system."
        ),
    }
    local::describe(&plan)?;
    if selected.plan {
        return Ok(ExitCode::SUCCESS);
    }
    local::ensure_packages(&plan, selected.yes)?;
    eprintln!("Thot: starting the run engine.");
    let active = control::launch_retry(
        run,
        RetryRequest {
            students: selected.students,
            tests: selected.tests,
        },
    )?;
    println!("Run {}\n{}", active.run_id, active.run.display());
    supervise(&active)
}

/// Follow a run until its tests start, and ask for authorization if it needs it.
///
/// # Parameters
/// - `active`: run that has just been launched.
fn supervise(active: &Active) -> Result<ExitCode> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut fallback_printed = false;
    let mut submitted = false;
    let mut displayed: Option<authorization::PendingDecision> = None;
    let mut image_shown = false;
    let mut local_refusal = false;
    let mut engine_confirmed = false;
    let mut last_status_error: Option<String> = None;
    let stdin = std::io::stdin();
    let stderr = std::io::stderr();
    let interactive = stdin.is_terminal() && stderr.is_terminal();
    loop {
        let persisted = repository::read_status(&active.run)?;
        // Until a retry starts, the saved image is the one of the previous execution.
        if !image_shown
            && persisted.before_retry.is_none()
            && let Some(image) = saved_image(&active.run)
        {
            eprintln!("{}", image.summary());
            image_shown = true;
        }
        if persisted.state.terminal() {
            if let Some(error) = persisted.retry_error {
                return Err(if local_refusal {
                    "the retry was refused, so the run did not change".into()
                } else {
                    error.into()
                });
            }
            if persisted.state == State::Completed {
                print_attention(persisted.attention.as_ref());
                return Ok(finished(&persisted));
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
                        if !image_shown && let Some(image) = saved_image(&active.run) {
                            eprintln!("{}", image.summary());
                        }
                        eprintln!("{}", background_hint(&active.run_id, lingering()));
                        return Ok(ExitCode::SUCCESS);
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

/// Tell that a run continues without this command, and how to follow it.
///
/// # Parameters
/// - `run`: run ID.
/// - `lingering`: whether the services of this account continue after it logs out, if known.
fn background_hint(run: &str, lingering: Option<bool>) -> String {
    let mut hint = format!(
        "\nRun {run} continues in the background.\n  Follow it:  thot status --watch\n  Stop it:    thot cancel"
    );
    if lingering == Some(false) {
        hint.push_str(
            "\nStay logged in until it ends. If you log out, for example when you close an SSH \
             connection, the run stops, and it continues when you log in again. To avoid it: \
             loginctl enable-linger \"$USER\"",
        );
    }
    hint
}

/// Tell whether systemd keeps the services of this account when it logs out.
fn lingering() -> Option<bool> {
    let user = std::env::var("USER").ok().filter(|user| !user.is_empty())?;
    fs::exists(Path::new("/var/lib/systemd/linger").join(user)).ok()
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
    let id = thot_core::on_demand::select_instance(&root, start, selected)?;
    if thot_core::on_demand::roster::resolve_roster_csv(&root, &id, false)?.is_some() {
        crate::instance::candidate(&root, &id, crate::instance::Mode::Launch)?;
    }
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
    let run = chosen_run(Path::new("."), args.first().map(String::as_str))?;
    let (runtime, _, cache) = control::paths()?;
    let mut writer = repository::RunWriter::reopen(&run, &cache, &runtime)?;
    writer.require_regradable()?;
    // The run is read where it is now, so a project can be moved between runs.
    let project = writer.project()?;
    let group = writer.status().group.clone();
    let frozen = thot_engine::recovery::frozen(&run)?;
    let candidate = thot_engine::planning::prepare_reevaluation(
        &project,
        true,
        group.as_deref(),
        &thot_core::on_demand::Installation::installed(),
        &frozen,
    )?;
    let changes = writer.reevaluate(&candidate)?;
    if !changes.accepted.is_empty() {
        println!("Changes since the run that do not affect its saved results:");
        for change in &changes.accepted {
            println!("  {change}");
        }
    }
    println!(
        "Updated the evaluation plan and reevaluated checks, rubrics, and grades for {}",
        writer.status().run_id
    );
    Ok(())
}

/// Whether the image has an address without a digest, so that Thot has to download it first.
fn calculates_digest(plan: &thot_engine::planning::CompiledPlan) -> bool {
    let request = plan.image_request();
    request.url.is_some() && request.sha512.is_none()
}

/// Find the image that a run would use now, without downloading it.
///
/// # Parameters
/// - `plan`: compiled plan. It gets the image, if one is found.
///
/// # Returns
/// Text for the professor. A plan can be read without Internet access, so this is not an error.
/// Nothing on a platform without images.
fn planned_image(plan: &mut thot_engine::planning::CompiledPlan) -> Option<String> {
    if !plan.provider_kind().is_ok_and(|kind| kind.uses_image()) {
        return None;
    }
    if calculates_digest(plan) {
        return Some(format!(
            "Image: {}\nWarning: platform.image_sha512 is not set. The run downloads the image to calculate its digest, and shows it.",
            plan.image_request().url.unwrap_or_default()
        ));
    }
    let found = (|| {
        let (_, _, cache) = control::paths()?;
        let image = thot_engine::providers::provider_for(plan.provider_kind()?)?.resolve_image(
            &plan.image_request(),
            &cache,
            std::time::Instant::now() + Duration::from_secs(60),
            &std::sync::atomic::AtomicBool::new(false),
        )?;
        let summary = image.summary();
        plan.set_image(image)?;
        Ok::<_, String>(summary)
    })();
    Some(found.unwrap_or_else(|error| format!("Image: not known. {error}")))
}

/// Read the image of a run, once its plan has been saved.
fn saved_image(run: &Path) -> Option<thot_core::sandbox_contracts::provider::ResolvedImage> {
    thot_engine::recovery::frozen(run).ok()?.plan.image.clone()
}

/// List the prepared systems, with the space that they take and when they were last used.
pub fn show_cache() -> Result<()> {
    let (_, _, cache) = control::paths()?;
    let baselines = thot_engine::providers::baselines(&cache)?;
    if baselines.is_empty() {
        println!("No prepared systems in {}", cache.display());
        return Ok(());
    }
    let mut total = 0;
    for (system, baseline) in &baselines {
        total += baseline.bytes;
        let used = match baseline.last_used {
            _ if baseline.in_use => "in use".to_owned(),
            Some(time) => format!(
                "last used {}",
                chrono::DateTime::<chrono::Local>::from(time).format("%Y-%m-%d")
            ),
            None => "last use not known".to_owned(),
        };
        println!(
            "{system} {}  {}  {used}\n  {}",
            baseline.version.as_deref().unwrap_or("(version not known)"),
            size(baseline.bytes),
            baseline.path.display()
        );
    }
    println!(
        "Total: {} in {} prepared systems.\nThot does not delete them. To free space, delete the folder of one that is not in use; Thot prepares it again if a run needs it.",
        size(total),
        baselines.len()
    );
    Ok(())
}

/// Write a size in the largest unit that keeps it above 1.
fn size(bytes: u64) -> String {
    let gib = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if gib >= 1.0 {
        format!("{gib:.1} GiB")
    } else {
        format!("{:.0} MiB", gib * 1024.0)
    }
}

fn offline_plan(selected: &RunSelection) -> Result<thot_engine::planning::CompiledPlan> {
    let start = selected.project.unwrap_or(Path::new("."));
    let root = thot_core::on_demand::discover(start, selected.project.is_some())?;
    let id = thot_core::on_demand::select_instance(&root, start, selected.instance)?;
    let candidate = thot_core::on_demand::roster::resolve_roster_csv(&root, &id, false)?
        .is_some()
        .then(|| crate::instance::candidate(&root, &id, crate::instance::Mode::Validate))
        .transpose()?;
    Ok(thot_engine::planning::compile_candidate(
        &root,
        true,
        Some(&id),
        &selected.students,
        &thot_core::on_demand::Installation::installed(),
        candidate,
    )?)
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

#[cfg(test)]
mod run_selection_tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn students_can_be_repeated_and_belong_only_to_run() {
        let line = args("course --instance demo --student ana --student bo --plan --yes");
        assert_eq!(
            selection(&line, true).unwrap(),
            RunSelection {
                project: Some(Path::new("course")),
                instance: Some("demo"),
                students: vec!["ana".into(), "bo".into()],
                plan: true,
                yes: true,
            }
        );
        assert!(selection(&line, false).is_err());
        let error = selection(&args("--student"), true).unwrap_err();
        assert_eq!(error.to_string(), "--student needs a student ID");
    }

    #[test]
    fn retry_accepts_one_run_and_several_students_and_tests() {
        let line = args("run_1 --student ana --test divide --test invalid --plan --yes");
        assert_eq!(
            retry_selection(&line).unwrap(),
            RetrySelection {
                run: Some("run_1".into()),
                students: vec!["ana".into()],
                tests: vec!["divide".into(), "invalid".into()],
                plan: true,
                yes: true,
            }
        );
        for wrong in ["run_1 run_2", "--group a", "--test", "--plan --plan"] {
            assert!(retry_selection(&args(wrong)).is_err(), "{wrong}");
        }
    }

    #[test]
    fn exit_code_tells_how_the_run_ended() {
        let status = |state: &str, attention: Option<usize>| -> repository::Status {
            serde_json::from_value(serde_json::json!({
                "schema_version":"thot.status/v1", "run_id":"run-1", "project":"/project",
                "group":null, "state":state, "updated_at":"2026-12-27T10:00:00Z",
                "committed_attempts":0, "error":null,
                "attention":attention.map(|students| serde_json::json!({
                    "students":students, "items":[]
                }))
            }))
            .unwrap()
        };
        assert_eq!(finished(&status("completed", None)), ExitCode::SUCCESS);
        assert_eq!(finished(&status("completed", Some(0))), ExitCode::SUCCESS);
        assert_eq!(finished(&status("completed", Some(1))), ExitCode::from(3));
        assert_eq!(finished(&status("failed", None)), ExitCode::FAILURE);
        assert_eq!(finished(&status("cancelled", None)), ExitCode::FAILURE);
    }

    #[test]
    fn background_hint_warns_only_when_the_run_stops_at_logout() {
        let hint = background_hint("run_1", Some(false));
        assert!(hint.contains("Run run_1 continues in the background"));
        assert!(hint.contains("thot status --watch"));
        assert!(hint.contains("loginctl enable-linger"));
        for lingering in [Some(true), None] {
            assert!(!background_hint("run_1", lingering).contains("linger"));
        }
    }

    #[test]
    fn instance_folder_selects_its_own_latest_run() {
        let root = std::env::temp_dir().join(format!("thot-chosen-{}", uuid::Uuid::new_v4()));
        for instance in ["a", "b", "empty"] {
            fs::create_dir_all(root.join("instances").join(instance).join("deliveries")).unwrap();
        }
        fs::write(root.join("project.yaml"), "").unwrap();
        let error = chosen_run(&root, None).unwrap_err().to_string();
        assert!(error.contains("has no runs yet"), "{error}");
        let runs = [
            ("run_20261230_100000_000", "a"),
            ("run_20261230_110000_000", "a"),
            ("run_20261230_120000_000", "b"),
        ];
        for (id, instance) in runs {
            fs::create_dir_all(root.join("runs").join(id)).unwrap();
            let status = serde_json::json!({
                "schema_version":thot_core::run_files::STATUS_SCHEMA, "run_id":id,
                "group":instance, "state":"completed", "updated_at":"2026-12-30T10:00:00Z",
                "committed_attempts":0, "error":null
            });
            let file = root.join("runs").join(id).join("status.yaml");
            fs::write(file, serde_yaml::to_string(&status).unwrap()).unwrap();
        }
        let chosen = |folder: &str, id| {
            chosen_run(&root.join(folder), id)
                .map(|run| run.file_name().unwrap().to_str().unwrap().to_owned())
                .map_err(|error| error.to_string())
        };
        assert_eq!(chosen("", None).unwrap(), runs[2].0);
        assert_eq!(chosen("instances", None).unwrap(), runs[2].0);
        assert_eq!(chosen("instances/a", None).unwrap(), runs[1].0);
        assert_eq!(chosen("instances/a/deliveries", None).unwrap(), runs[1].0);
        assert_eq!(chosen("instances/a", Some(runs[2].0)).unwrap(), runs[2].0);
        let error = chosen("instances/empty", None).unwrap_err();
        assert!(error.contains("\"empty\" has no runs"), "{error}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn durations_are_readable() {
        assert_eq!(readable(Duration::from_secs(3900)), "1 h 5 min");
        assert_eq!(readable(Duration::from_secs(61)), "1 min 1 s");
        assert_eq!(readable(Duration::ZERO), "0 s");
    }
}
