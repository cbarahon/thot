use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};
use thot_delivery::{build_agent, default_student_input_root};

pub fn handle(args: &[String]) -> Result<(), Box<dyn Error>> {
    let Some(action) = args.first().map(String::as_str) else {
        return Err(
            "usage: thot deliveries list [PROJECT_DIR] | get <NAME> [PROJECT_DIR] [--output PATH]"
                .into(),
        );
    };
    let (project_dir, name, output) = match action {
        "list" => {
            if args.len() > 2 {
                return Err("usage: thot deliveries list [PROJECT_DIR]".into());
            }
            (
                args.get(1)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(".")),
                None,
                None,
            )
        }
        "get" => {
            let name = args
                .get(1)
                .ok_or("deliveries get requires a deliverable name")?
                .clone();
            let mut project = None;
            let mut output = None;
            let mut index = 2;
            while index < args.len() {
                if args[index] == "--output" {
                    index += 1;
                    output = Some(PathBuf::from(
                        args.get(index).ok_or("--output requires a path")?,
                    ));
                } else if project.is_none() {
                    project = Some(PathBuf::from(&args[index]));
                } else {
                    return Err(
                        "usage: thot deliveries get <NAME> [PROJECT_DIR] [--output PATH]".into(),
                    );
                }
                index += 1;
            }
            (
                project.unwrap_or_else(|| PathBuf::from(".")),
                Some(name),
                output,
            )
        }
        _ => return Err(
            "usage: thot deliveries list [PROJECT_DIR] | get <NAME> [PROJECT_DIR] [--output PATH]"
                .into(),
        ),
    };
    let project_dir = project_dir.canonicalize()?;
    let mut agent = project_agent(&project_dir)?;
    match name {
        None => {
            println!("NAME\tID\tREVISION\tSIZE\tCREATED\tMODIFIED");
            for delivery in agent.list()? {
                println!(
                    "{}\t{}\t{}\t{}\t{}\t{}",
                    delivery
                        .name
                        .replace('\t', "\\t")
                        .replace('\r', "\\r")
                        .replace('\n', "\\n"),
                    delivery.provider_id.as_deref().unwrap_or("—"),
                    delivery.revision.as_deref().unwrap_or("—"),
                    delivery.size_bytes,
                    delivery.created_at.as_deref().unwrap_or("—"),
                    delivery.modified_at.as_deref().unwrap_or("—")
                );
            }
        }
        Some(name) => {
            let destination = match output {
                Some(path) => path,
                None if !name.is_empty()
                    && name != "."
                    && name != ".."
                    && !name.contains('/')
                    && !name.contains('\\') =>
                {
                    PathBuf::from(&name)
                }
                None => {
                    return Err("deliverable names containing path separators require an explicit --output path".into());
                }
            };
            if destination.exists() {
                return Err(
                    format!("output path already exists: {}", destination.display()).into(),
                );
            }
            let item = agent.get(&name, &destination)?;
            println!(
                "Retrieved {} ({} bytes, sha256 {}) to {}",
                item.info.name,
                item.info.size_bytes,
                item.sha256,
                item.path.display()
            );
        }
    }
    Ok(())
}

pub(crate) fn project_agent(
    project: &Path,
) -> Result<Box<dyn thot_delivery::DeliveryAgent>, Box<dyn Error>> {
    if crate::jobs::is_sandbox(project)? {
        let (config, _) = thot_kvm_alpine::settings::load(project)?;
        return Ok(sandbox_agent(project, &config)?);
    }
    let path = thot_engine::project_config::configuration_file(project)?;
    let config = thot_engine::project_config::parse_configuration(&fs::read(path)?)?;
    let source =
        thot_engine::delivery_source::DeliverySource::new(&config, project, None, u64::MAX)?;
    Ok(source.agent(true)?)
}

pub(crate) fn sandbox_agent(
    project: &Path,
    config: &thot_core::sandbox_project::SandboxProject,
) -> Result<Box<dyn thot_delivery::DeliveryAgent>, thot_delivery::DeliveryError> {
    let input_root = default_student_input_root(config);
    build_agent(
        config.delivery_agent.as_ref(),
        project,
        config.delivery_folder.as_deref(),
        input_root.as_deref(),
        &config.delivery_limits,
    )
}
