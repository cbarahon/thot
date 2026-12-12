//! On-demand planning and durable run inspection.
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};
use thot_engine::sandbox_repository::on_demand::{self as repository, RunWriter, State};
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
pub fn request_cancel(_: &Path, _: Option<&str>) -> Result<()> {
    Err("run cancellation requires the local engine supervisor".into())
}
pub fn inspect(project: &Path, id: Option<&str>, _: bool, _: bool) -> Result<()> {
    let path = repository::select(&thot_core::on_demand::discover(project, false)?, id)?;
    let status = repository::read_status(&path)?;
    print!("{}", serde_yaml::to_string(&status)?);
    Ok(())
}
pub fn watch(project: &Path, id: Option<&str>) -> Result<()> {
    let path = repository::select(&thot_core::on_demand::discover(project, false)?, id)?;
    loop {
        let status = repository::read_status(&path)?;
        print!("{}", serde_yaml::to_string(&status)?);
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
    let home = std::env::var_os("HOME").ok_or("HOME is required to locate the shared cache")?;
    let cache = PathBuf::from(home).join(".cache/thot");
    fs::create_dir_all(&cache)?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or("XDG_RUNTIME_DIR is required for private runtime storage")?
        .join("thot");
    fs::create_dir_all(&runtime)?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700))?;
    let mut writer = RunWriter::begin(&root, &cache, &runtime, group)?;
    println!(
        "Run {}
{}",
        writer.status().run_id,
        writer.path().display()
    );
    writer.transition(State::Validating, None)?;
    let result = thot_engine::planning::prepare_run(&root, true, group, &install);
    let plan = match result {
        Ok(plan) => plan,
        Err(error) => {
            writer.transition(State::Failed, Some(error.clone()))?;
            return Err(error.into());
        }
    };
    if let Err(error) = writer.freeze(&plan) {
        writer.transition(State::Failed, Some(error.clone()))?;
        return Err(error.into());
    }
    let message = "on-demand dispatch requires the local engine supervisor";
    writer.transition(State::Failed, Some(message.into()))?;
    Err(message.into())
}
