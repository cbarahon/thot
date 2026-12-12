//! On-demand planning and durable run inspection.
use std::{error::Error, fs, path::Path};
use thot_engine::{
    control::{self, Active, Authorization, Launch},
    sandbox_repository::on_demand::{self as repository, State},
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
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

fn selection(args: &[String], allow_plan: bool) -> Result<(Option<&Path>, Option<&str>, bool)> {
    let mut args = args.iter();
    let (mut project, mut group, mut plan) = (None, None, false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--project" if project.is_none() => {
                project = Some(Path::new(args.next().ok_or("--project needs a directory")?));
            }
            "--group" if group.is_none() => {
                group = Some(args.next().ok_or("--group needs an ID")?.as_str());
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

pub fn is_sandbox(project: &Path) -> Result<bool> {
    Ok(thot_core::on_demand::discover(project, false).is_ok())
}
pub fn has_local_run(project: &Path, id: &str) -> bool {
    repository::select(project, Some(id)).is_ok()
}
pub fn selected(project: &Path, id: Option<&str>) -> Result<String> {
    let path = repository::select(&thot_core::on_demand::discover(project, false)?, id)?;
    Ok(repository::read_status(&path)?.run_id)
}
pub fn request_cancel(project: &Path, id: Option<&str>) -> Result<()> {
    let path = repository::select(&thot_core::on_demand::discover(project, false)?, id)?;
    let active = active_for(&path)?;
    control::request(&active, "POST", "/v1/cancel", None)?;
    println!("Cancellation requested for {}", active.run_id);
    Ok(())
}
fn active_for(path: &Path) -> Result<Active> {
    let (runtime, _, _) = control::paths()?;
    let active: Active = serde_json::from_slice(&fs::read(runtime.join("active.json"))?)?;
    if active.run != path {
        return Err("selected run has no active engine".into());
    }
    Ok(active)
}
pub fn authorize(approve: bool) -> Result<()> {
    let root = thot_core::on_demand::discover(Path::new("."), false)?;
    let path = repository::select(&root, None)?;
    let active = active_for(&path)?;
    let status = control::request(&active, "GET", "/v1/status", None)?;
    let authorization = Authorization {
        version: 1,
        run_id: active.run_id.clone(),
        digest: status.digest.ok_or("plan is not awaiting authorization")?,
        risks: status.warnings,
        approve,
    };
    control::request(
        &active,
        "POST",
        "/v1/authorization",
        Some(serde_json::to_value(authorization)?),
    )?;
    Ok(())
}
pub fn inspect(project: &Path, id: Option<&str>, _: bool, _: bool) -> Result<()> {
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
pub async fn run(args: &[String], _: &crate::Settings) -> Result<()> {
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
        let plan = thot_engine::planning::prepare_run(start, project.is_some(), group, &install)?;
        print!("{}", serde_yaml::to_string(&plan)?);
        return Ok(());
    }
    let root = thot_core::on_demand::discover(start, project.is_some())?;
    let active = control::launch(Launch {
        project: root,
        group: group.map(str::to_owned),
    })?;
    println!("Run {}\n{}", active.run_id, active.run.display());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let persisted = repository::read_status(&active.run)?;
        if persisted.state.terminal() {
            if persisted.state == State::Completed {
                return Ok(());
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
            if let Ok(status) = control::request(&current, "GET", "/v1/status", None) {
                if status.state == State::Running {
                    return Ok(());
                }
                if status.state == State::AwaitingAuthorization {
                    println!(
                        "Approval required for {}. Use thot authorize --approve or --refuse.",
                        status.warnings.join(", ")
                    );
                    // Keep the launching client attached until running or terminal.
                    while !repository::read_status(&active.run)?.state.terminal() {
                        if let Ok(status) = control::request(&current, "GET", "/v1/status", None)
                            && status.state == State::Running
                        {
                            return Ok(());
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    continue;
                }
            }
        } else if std::time::Instant::now() >= deadline {
            return Err("engine startup confirmation timed out; inspect thot status".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
