//! A local run owns its worker and operational log. Graded evidence stays in results/ID.
use std::{
    error::Error,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;
type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn root(project: &Path) -> PathBuf {
    project.join("results/.jobs")
}
pub fn validate_project(project: &Path, show_effective: bool) -> Result<()> {
    let project = project.canonicalize()?;
    let (config, runtime) = thot_kvm_alpine::settings::load(&project)?;
    thot_kvm_alpine::validate_builtins(&project, &config)?;
    if show_effective {
        println!("project:\n{}", serde_yaml::to_string(&config)?);
        println!("runtime defaults:\n{}", serde_yaml::to_string(&runtime)?);
        let plan = thot_kvm_alpine::effective_test_plan(&project, &config)?;
        println!(
            "effective test parameter plan:\n{}",
            serde_yaml::to_string(&plan)?
        );
    } else {
        println!(
            "Project `{}` ({}) is valid: {} sandbox platform(s), {} evaluation test(s).",
            config.name,
            config.project_id,
            config.sandbox_platforms.len(),
            config
                .sandbox_platforms
                .iter()
                .map(|platform| platform.tests.len())
                .sum::<usize>()
        );
    }
    Ok(())
}
pub fn is_sandbox(project: &Path) -> Result<bool> {
    let path = project.join("configuration.thot.yaml");
    if !path.is_file() {
        return Ok(false);
    }
    let raw: serde_yaml::Value = serde_yaml::from_reader(File::open(path)?)?;
    Ok(raw.get("sandbox_platforms").is_some()
        || matches!(
            raw["schema_version"].as_str(),
            Some("thot.dev/v2" | "thot.dev/v3")
        ))
}
pub fn launch(project: &Path, agent: Option<PathBuf>, delivery: Option<&str>) -> Result<()> {
    let project = project.canonicalize()?;
    let (config, _) = thot_kvm_alpine::settings::load(&project)?;
    let agent = agent
        .or_else(crate::sandbox_commands::find_agent)
        .ok_or("install thot-alpine-agent beside thot or specify --agent PATH")?
        .canonicalize()?;
    let id = Uuid::new_v4();
    let result_run_id = new_result_run_id(&project);
    let jobs = root(&project);
    fs::create_dir_all(&jobs)?;
    let guard = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(jobs.join("launch.lock"))?;
    guard.lock()?;
    if let Ok(previous) = selected(&project, None)
        && running(&jobs.join(previous.to_string()))?
    {
        return Err(format!("evaluation {previous} is already running; use thot status").into());
    }
    let dir = jobs.join(id.to_string());
    fs::create_dir(&dir)?;
    fs::write(dir.join("result-run-id"), &result_run_id)?;
    // fd 0 carries the lock across exec. A dead worker releases it even after SIGKILL.
    let lock = File::create_new(dir.join("worker.lock"))?;
    lock.lock()?;
    let log = File::create_new(dir.join("worker.log"))?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("__sandbox-worker")
        .arg(&project)
        .arg(id.to_string())
        .arg(agent)
        .arg(&result_run_id)
        .stdin(lock)
        .stdout(log.try_clone()?)
        .stderr(log);
    if let Some(path) = delivery {
        command.arg(std::path::absolute(path)?);
    }
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    command.spawn()?;
    let tmp = jobs.join(id.to_string() + ".latest");
    fs::write(&tmp, id.to_string())?;
    fs::rename(tmp, jobs.join("latest"))?;
    println!(
        "Started {} in the background\nRun {result_run_id}\nProject {}\nFrom the project folder: thot status   |   thot log   |   thot report",
        config.name,
        project.display()
    );
    Ok(())
}

pub fn has_local_run(project: &Path, id: &str) -> bool {
    result_run_id(project, id).is_some()
}

pub fn result_run_id(project: &Path, id: &str) -> Option<String> {
    let direct = project.join("results").join(id);
    if direct.is_dir() {
        return Some(id.to_owned());
    }
    let uuid = Uuid::parse_str(id).ok()?;
    fs::read_to_string(root(project).join(uuid.to_string()).join("result-run-id"))
        .ok()
        .map(|value| value.trim().to_owned())
}

fn new_result_run_id(project: &Path) -> String {
    let base = format!("run_{}", chrono::Utc::now().format("%Y-%m-%d-%H-%M-%S"));
    let results = project.join("results");
    let mut candidate = base.clone();
    let mut suffix = 0u32;
    while results.join(&candidate).exists() {
        suffix += 1;
        candidate = format!("{base}-{suffix:02}");
    }
    candidate
}

pub fn request_cancel(project: &Path, id: Option<&str>) -> Result<()> {
    let id = selected(project, id)?;
    let dir = root(project).join(id.to_string());
    if !running(&dir)? {
        return Err(format!("local run {id} is not running").into());
    }
    let marker = dir.join("cancel.request");
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
    {
        Ok(mut file) => {
            writeln!(file, "cancel requested")?;
            file.sync_all()?;
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    println!("Cancellation requested for local run {id}.");
    println!("The worker will stop after the current blocking operation and clean up its guest.");
    Ok(())
}

pub fn worker(
    project: &Path,
    id: Uuid,
    agent: &Path,
    result_run_id: &str,
    delivery: Option<&str>,
) -> Result<()> {
    let dir = root(project).join(id.to_string());
    let heartbeat = File::create_new(dir.join("worker.heartbeat"))?;
    let (done, stop) = std::sync::mpsc::channel::<()>();
    let result = std::thread::scope(move |scope| {
        scope.spawn(move || {
            while matches!(
                stop.recv_timeout(std::time::Duration::from_secs(10)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                if heartbeat
                    .set_modified(std::time::SystemTime::now())
                    .is_err()
                {
                    break;
                }
            }
        });
        let result =
            thot_kvm_alpine::run_with_result_id(project, agent, id, result_run_id, delivery);
        drop(done);
        result
    });
    let state = match &result {
        Ok(()) => "finished".to_owned(),
        Err(error) if error == "evaluation cancelled by request" => "cancelled".to_owned(),
        Err(error) => format!("failed: {error}"),
    };
    fs::write(dir.join("outcome.tmp"), &state)?;
    fs::rename(dir.join("outcome.tmp"), dir.join("outcome"))?;
    result.map_err(Into::into)
}
pub fn selected(project: &Path, id: Option<&str>) -> Result<Uuid> {
    let id = match id {
        Some(id) if Uuid::parse_str(id).is_ok() => id.to_owned(),
        Some(id) => {
            let jobs = fs::read_dir(root(project))?;
            let mut matching = None;
            for entry in jobs.flatten() {
                let path = entry.path();
                if path.join("result-run-id").is_file()
                    && fs::read_to_string(path.join("result-run-id"))
                        .is_ok_and(|value| value.trim() == id)
                {
                    matching = entry.file_name().to_str().map(str::to_owned);
                    break;
                }
            }
            matching.ok_or_else(|| format!("no local evaluation found for run {id:?}"))?
        }
        None => fs::read_to_string(root(project).join("latest")).map_err(
            |_| "no local evaluation selected; start one with thot run or specify a run ID",
        )?,
    };
    Ok(id.trim().parse()?)
}
fn running(dir: &Path) -> Result<bool> {
    let lock = File::open(dir.join("worker.lock"))?;
    match lock.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

fn print_aligned_table(headers: &[&str], rows: &[Vec<String>]) -> io::Result<()> {
    let widths = (0..headers.len())
        .map(|column| {
            rows.iter()
                .filter_map(|row| row.get(column))
                .map(|value| value.chars().count())
                .fold(headers[column].chars().count(), usize::max)
        })
        .collect::<Vec<_>>();
    let mut output = io::stdout().lock();
    writeln!(output)?;
    for row in std::iter::once(headers.iter().map(|value| *value).collect::<Vec<_>>()).chain(
        rows.iter()
            .map(|row| row.iter().map(String::as_str).collect()),
    ) {
        for (column, value) in row.iter().enumerate() {
            if column > 0 {
                write!(output, "  ")?;
            }
            if column + 1 == headers.len() {
                write!(output, "{value}")?;
            } else {
                write!(output, "{value:<width$}", width = widths[column])?;
            }
        }
        writeln!(output)?;
    }
    Ok(())
}

pub fn inspect(project: &Path, id: Option<&str>, log: bool, follow: bool) -> Result<()> {
    let id = selected(project, id)?;
    let dir = root(project).join(id.to_string());
    let display_id = result_run_id(project, &id.to_string()).unwrap_or_else(|| id.to_string());
    let mut file =
        File::open(dir.join("worker.log")).map_err(|e| format!("cannot read run {id}: {e}"))?;
    if log {
        let mut output = io::stdout().lock();
        let mut offset = 0u64;
        loop {
            file.seek(SeekFrom::Start(offset))?;
            let copied = io::copy(&mut file, &mut output)?;
            offset = offset.saturating_add(copied);
            output.flush()?;
            if !follow || !running(&dir)? {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            file = File::open(dir.join("worker.log"))?;
        }
        return Ok(());
    }
    let active = running(&dir)?;
    let outcome = match fs::read_to_string(dir.join("outcome")) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if active && dir.join("cancel.request").exists() {
                "cancelling".into()
            } else if active {
                "running".into()
            } else {
                "interrupted".into()
            }
        }
        Err(e) => return Err(e.into()),
    };
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(8192)))?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail)?;
    println!(
        "Run {display_id}   {outcome}\nLast update: {}",
        String::from_utf8_lossy(&tail)
            .lines()
            .rev()
            .find(|line| !line.starts_with("Error:") && !line.starts_with("  diagnostic:"))
            .unwrap_or("Starting worker")
    );
    if active
        && let Ok(age) = fs::metadata(dir.join("worker.log"))
            .and_then(|m| m.modified())
            .and_then(|t| t.elapsed().map_err(io::Error::other))
    {
        println!("Operation log updated {}s ago", age.as_secs());
        if age >= std::time::Duration::from_secs(30) {
            println!(
                "The worker is alive but the current operation has not reported progress recently."
            );
        }
    }
    let reports_dir = project.join("results").join(&display_id);
    let reports = fs::read_dir(&reports_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| fs::read(entry.path().join("expedient.json")).ok())
        .filter_map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .collect::<Vec<_>>();
    let reports = reports
        .into_iter()
        .filter_map(|row| {
            let id = row["student_id"].as_str()?.to_owned();
            Some((id, row))
        })
        .collect::<std::collections::HashMap<_, _>>();
    let log_text = fs::read_to_string(dir.join("worker.log")).unwrap_or_default();
    let (config, _) = thot_kvm_alpine::settings::load(project)?;
    let roster = thot_kvm_alpine::read_students_file(project, &config.students_file)?;
    let students = roster["students"]
        .as_sequence()
        .ok_or("students file must contain a students list")?;
    let all_tests = config
        .sandbox_platforms
        .iter()
        .map(|platform| platform.tests.len())
        .sum::<usize>();
    let headers = [
        "Student",
        "State",
        "Started",
        "Finished",
        "Tests passed/total",
        "Infra failures",
        "Current test",
    ];
    let mut rows = Vec::with_capacity(students.len());
    for student_record in students {
        let student = student_record["student_id"].as_str().unwrap_or("?");
        let report = reports.get(student);
        let tests = report
            .and_then(|report| report["tests"].as_array())
            .cloned()
            .unwrap_or_default();
        let passed = tests
            .iter()
            .filter(|test| test["result"]["assessment"] == "passed")
            .count();
        let infra = tests
            .iter()
            .filter(|test| test["result"]["assessment"] == "pending")
            .count();
        let total = all_tests;
        let state = student_state(
            report,
            active,
            log_text.contains(&format!("{student}: checking ")),
        );
        let student_lines = log_text
            .lines()
            .filter(|line| {
                line.contains(&format!("{student}: checking "))
                    || line.contains(&format!("{student}: removing the disposable student VM"))
                    || line.contains(&format!("{student}: pending infrastructure review"))
                    || line
                        .split_once(&format!("{student}: "))
                        .is_some_and(|(_, detail)| detail.contains('/'))
            })
            .collect::<Vec<_>>();
        let test_lines = student_lines
            .iter()
            .filter(|line| line.contains(&format!("{student}: checking ")))
            .copied()
            .collect::<Vec<_>>();
        let started = test_lines
            .first()
            .and_then(|line| line.split_whitespace().next())
            .unwrap_or("-");
        let finished = if matches!(state, "ok" | "review" | "X" | "error") {
            student_lines
                .iter()
                .rev()
                .find_map(|line| {
                    let timestamp = line.split_whitespace().next()?;
                    (timestamp.len() >= 19
                        && timestamp.as_bytes().get(4) == Some(&b'-')
                        && timestamp.as_bytes().get(7) == Some(&b'-'))
                    .then_some(timestamp)
                })
                .unwrap_or("-")
        } else {
            "-"
        };
        let current = if matches!(state, "ok" | "review" | "X" | "error") {
            "-"
        } else {
            test_lines
                .last()
                .and_then(|line| {
                    line.split_once(&format!("{student}: checking "))
                        .map(|(_, test)| test)
                })
                .unwrap_or("-")
        };
        rows.push(vec![
            student.to_owned(),
            state.to_owned(),
            started.to_owned(),
            finished.to_owned(),
            format!("{passed}/{total}"),
            infra.to_string(),
            current.to_owned(),
        ]);
    }
    print_aligned_table(&headers, &rows)?;
    if active
        && let Ok(age) = fs::metadata(dir.join("worker.heartbeat"))
            .and_then(|m| m.modified())
            .and_then(|t| t.elapsed().map_err(io::Error::other))
    {
        println!("Worker heartbeat {}s ago", age.as_secs());
    }
    Ok(())
}

fn student_state(report: Option<&serde_json::Value>, active: bool, checking: bool) -> &'static str {
    if report.is_some_and(|report| report["delivery_status"] == "not_delivered") {
        "X"
    } else if report.is_some_and(|report| report["infrastructure_pending"] == true) {
        "error"
    } else if report.is_some_and(|report| report["assessment_status"] == "complete") {
        "ok"
    } else if report.is_some() {
        "review"
    } else if active && checking {
        "running"
    } else if active {
        "pending"
    } else {
        "error"
    }
}

pub fn watch(project: &Path, id: Option<&str>) -> Result<()> {
    let selected_id = selected(project, id)?;
    loop {
        print!("\x1b[2J\x1b[H");
        inspect(project, Some(&selected_id.to_string()), false, false)?;
        io::stdout().flush()?;
        if !running(&root(project).join(selected_id.to_string()))? {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    Ok(())
}

pub async fn run(args: &[String], settings: &crate::Settings) -> Result<()> {
    if args.first().is_some_and(|arg| arg == "cancel")
        && is_sandbox(Path::new("."))?
        && (args.len() == 1
            || args
                .get(1)
                .is_some_and(|id| has_local_run(Path::new("."), id)))
    {
        if args.len() > 2 {
            return Err("usage: thot run cancel [RUN_ID]".into());
        }
        return request_cancel(Path::new("."), args.get(1).map(String::as_str));
    }
    if matches!(
        args.first().map(String::as_str),
        Some("list" | "status" | "checks" | "delete" | "expedient" | "cancel" | "cleanup")
    ) {
        if args == ["list"] && is_sandbox(Path::new("."))? {
            let jobs = root(Path::new("."));
            if jobs.is_dir() {
                let mut entries =
                    fs::read_dir(jobs)?.collect::<std::result::Result<Vec<_>, _>>()?;
                entries.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
                for entry in entries {
                    let name = entry.file_name();
                    if name
                        .to_str()
                        .and_then(|s| Uuid::parse_str(s).ok())
                        .is_some()
                    {
                        inspect(Path::new("."), name.to_str(), false, false)?;
                    }
                }
            }
            return Ok(());
        }
        if args.first().is_some_and(|s| s == "status")
            && is_sandbox(Path::new("."))?
            && args.len() <= 2
        {
            return inspect(
                Path::new("."),
                args.get(1).map(String::as_str),
                false,
                false,
            );
        }
        return crate::delivery_commands::handle(args, settings).await;
    }
    let args = args.strip_prefix(&["create".into()]).unwrap_or(args);
    let mut args = args.iter();
    let (mut project, mut agent, mut delivery) = (None, None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--agent" => agent = Some(PathBuf::from(args.next().ok_or("--agent needs a path")?)),
            "--deliveries" => {
                delivery = Some(
                    args.next()
                        .ok_or("--deliveries needs a directory")?
                        .as_str(),
                )
            }
            "--project" if project.is_none() => {
                project = Some(args.next().ok_or("--project needs a path")?.clone())
            }
            path if !path.starts_with('-') && project.is_none() => project = Some(path.into()),
            _ => return Err("usage: thot run [PROJECT] [--deliveries DIR] [--agent PATH]".into()),
        }
    }
    let project = match project {
        Some(p) => p,
        None => crate::delivery_commands::discover_project()?,
    };
    let path = Path::new(&project);
    let path = if path
        .file_name()
        .is_some_and(|s| s == "configuration.thot.yaml" || s == "configuration.yaml")
    {
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    } else {
        path
    };
    if is_sandbox(path)? {
        return launch(path, agent, delivery);
    }
    if agent.is_some() {
        return Err("--agent selects a KVM guest agent and requires a sandbox project".into());
    }
    let mut submit = vec!["create".into(), path.to_string_lossy().into_owned()];
    if let Some(dir) = delivery {
        submit.extend(["--deliveries".into(), dir.into()]);
    }
    crate::delivery_commands::handle(&submit, settings).await?;
    println!("Follow this evaluation with thot status or thot log.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infrastructure_pending_results_remain_visible_as_cli_errors() {
        let report = serde_json::json!({
            "assessment_status": "pending",
            "infrastructure_pending": true,
            "tests": [{"result": {"assessment": "pending"}}]
        });
        assert_eq!(student_state(Some(&report), false, false), "error");
        assert_eq!(student_state(Some(&report), true, true), "error");
    }

    #[test]
    fn unassigned_students_keep_the_not_delivered_status() {
        let report = serde_json::json!({"delivery_status": "not_delivered"});
        assert_eq!(student_state(Some(&report), false, false), "X");
    }

    #[test]
    fn local_cancel_request_is_idempotent_and_requires_a_running_worker() {
        let project = std::env::temp_dir().join(format!("thot-cancel-{}", Uuid::new_v4()));
        let id = Uuid::new_v4();
        let dir = root(&project).join(id.to_string());
        fs::create_dir_all(&dir).unwrap();
        let worker_lock = File::create(dir.join("worker.lock")).unwrap();
        worker_lock.lock().unwrap();

        request_cancel(&project, Some(&id.to_string())).unwrap();
        request_cancel(&project, Some(&id.to_string())).unwrap();
        assert!(dir.join("cancel.request").is_file());

        drop(worker_lock);
        fs::remove_dir_all(project).unwrap();
    }
}
