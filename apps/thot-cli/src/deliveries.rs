//! Purpose: List, inspect, and retrieve v1 project delivery sources from the Thot CLI.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

use std::{
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use thot_core::on_demand::{Installation, ResolvedProject};

/// Dispatch independent delivery inspection and retrieval commands.
///
/// # Parameters
/// - `args`: arguments following `thot deliveries`.
pub fn handle(args: &[String]) -> Result<(), String> {
    match args {
        [command, project, group, source] if command == "list" => list(project, group, source),
        [command, project, group, source, file_id, destination] if command == "get" => {
            get(project, group, source, file_id, destination, None)
        }
        [command, project, group, source, file_id, destination, name] if command == "get" => {
            get(project, group, source, file_id, destination, Some(name))
        }
        [command, project, group, source, name] if command == "guess" => {
            guess(project, group, source, name)
        }
        _ => Err("usage: thot deliveries list PROJECT GROUP SOURCE | get PROJECT GROUP SOURCE FILE_ID DESTINATION [NAME] | guess PROJECT GROUP SOURCE NAME".into()),
    }
}

/// Resolve the selected v1 group and its source declaration.
///
/// # Parameters
/// - `project`: project path supplied by the caller.
/// - `group`: group ID selected for delivery inspection.
/// - `source_id`: source key declared in the instance.
fn source(
    project: &str,
    group: &str,
    source_id: &str,
) -> Result<(ResolvedProject, serde_yaml::Value), String> {
    let resolved = thot_core::on_demand::resolve(
        Path::new(project),
        true,
        Some(group),
        &Installation::installed(),
    )
    .map_err(|error| error.to_string())?;
    let value = resolved.instance.value["sources"][source_id].clone();
    if value.is_null() {
        return Err(format!("unknown source {source_id:?}"));
    }
    Ok((resolved, value))
}

/// Print one-level local or paginated Drive source inventory.
///
/// # Parameters
/// - `project`: project directory.
/// - `group`: group ID whose local delivery root is browsed.
/// - `source_id`: source key in the selected instance.
fn list(project: &str, group: &str, source_id: &str) -> Result<(), String> {
    let (resolved, source) = source(project, group, source_id)?;
    match source["kind"].as_str() {
        Some("gdrive") => {
            let folder_url = source["folder_url"]
                .as_str()
                .ok_or("Drive source folder_url missing")?;
            let folder =
                thot_delivery::drive::parse_folder_url(folder_url).map_err(|error| error.reason)?;
            let mut auth =
                thot_delivery::drive::HostAuth::load(true).map_err(|error| error.reason)?;
            for file in
                thot_delivery::drive::list(&folder, &mut auth).map_err(|error| error.reason)?
            {
                println!(
                    "{}\t{}\t{}\t{}",
                    file.name,
                    file.provider_id,
                    file.size_bytes,
                    file.revision.as_deref().unwrap_or("")
                );
            }
            Ok(())
        }
        Some("local") => {
            let source_root = source["path"].as_str().unwrap_or("deliveries");
            let entries =
                thot_delivery::confined::browse(&resolved.root, group, source_root, None, 100_000)
                    .map_err(|error| error.reason)?;
            for entry in entries {
                println!(
                    "{}\t{}",
                    if entry.directory { "directory" } else { "file" },
                    entry.locator
                );
            }
            Ok(())
        }
        _ => Err("unsupported source kind".into()),
    }
}

/// Retrieve one assigned Drive file without overwriting an existing destination.
///
/// # Parameters
/// - `project`: project directory.
/// - `group`: group ID selecting the source configuration.
/// - `source_id`: Drive source ID in the instance.
/// - `file_id`: opaque Drive ID selected by the professor.
/// - `destination`: new local output path.
/// - `name`: optional expected provider filename.
fn get(
    project: &str,
    group: &str,
    source_id: &str,
    file_id: &str,
    destination: &str,
    name: Option<&str>,
) -> Result<(), String> {
    let (resolved, source) = source(project, group, source_id)?;
    if source["kind"].as_str() != Some("gdrive") {
        return Err("standalone get currently supports gdrive sources".into());
    }
    let limits = delivery_limits(&resolved);
    let folder = thot_delivery::drive::parse_folder_url(
        source["folder_url"]
            .as_str()
            .ok_or("Drive source folder_url missing")?,
    )
    .map_err(|error| error.reason)?;
    let mut auth = thot_delivery::drive::HostAuth::load(true).map_err(|error| error.reason)?;
    let receipt = thot_delivery::drive::download(
        &folder,
        &thot_delivery::drive::AssignedDriveFile {
            id: file_id.into(),
            name: name.map(str::to_owned),
        },
        Path::new(destination),
        &limits,
        Instant::now() + Duration::from_secs(3600),
        &AtomicBool::new(false),
        &mut auth,
    )
    .map_err(|error| error.reason)?;
    println!(
        "{}\t{} bytes\tsha256:{}",
        receipt.path.display(),
        receipt.bytes,
        receipt.sha256
    );
    Ok(())
}

/// Print a unique name match as an explicit assignment suggestion.
///
/// # Parameters
/// - `project`: project directory.
/// - `group`: group ID selecting the source configuration.
/// - `source_id`: Drive source ID in the instance.
/// - `name`: exact provider filename to match.
fn guess(project: &str, group: &str, source_id: &str, name: &str) -> Result<(), String> {
    let (_, source) = source(project, group, source_id)?;
    let folder = thot_delivery::drive::parse_folder_url(
        source["folder_url"]
            .as_str()
            .ok_or("Drive source folder_url missing")?,
    )
    .map_err(|error| error.reason)?;
    let mut auth = thot_delivery::drive::HostAuth::load(true).map_err(|error| error.reason)?;
    let matches = thot_delivery::drive::list(&folder, &mut auth)
        .map_err(|error| error.reason)?
        .into_iter()
        .filter(|file| file.name == name)
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [file] => {
            println!("gdrive:{}\t{}", file.provider_id, file.name);
            Ok(())
        }
        [] => Err(format!("no direct Drive file matches {name:?}")),
        _ => Err(format!(
            "multiple direct Drive files match {name:?}; select a file ID explicitly"
        )),
    }
}

/// Resolve effective intake limits for the selected project.
///
/// # Parameters
/// - `project`: resolved v1 project, including user and system settings.
fn delivery_limits(project: &ResolvedProject) -> thot_core::DeliveryLimits {
    thot_core::DeliveryLimits {
        max_bytes: project.settings.value["delivery"]["max_bytes"]
            .as_u64()
            .unwrap_or(134_217_728),
        max_files: project.settings.value["delivery"]["max_files"]
            .as_u64()
            .unwrap_or(10_000) as usize,
    }
}
