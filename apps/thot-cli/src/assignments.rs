//! Purpose: Review and atomically import file assignments into a v1 instance document.
//! Author: Carlos; created 2026-12-13; last edited by Codex on 2026-12-15.

use serde_yaml::{Mapping, Value};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};
use thot_core::on_demand::Installation;

/// Dispatch the reviewed instance assignment import command.
///
/// # Parameters
/// - `args`: arguments following `thot assignments`.
pub fn handle(args: &[String]) -> Result<(), String> {
    match args {
        [command, project, group, student, delivery, source, locator] if command == "import" => {
            import(project, group, student, delivery, source, locator, None)
        }
        [command, project, group, student, delivery, source, locator, name] if command == "import" => {
            import(project, group, student, delivery, source, locator, Some(name))
        }
        [command, project_flag, project, instance_flag, instance, student, delivery, source, locator]
            if command == "import" && project_flag == "--project" && instance_flag == "--instance" =>
        {
            import(project, instance, student, delivery, source, locator, None)
        }
        [command, project_flag, project, instance_flag, instance, student, delivery, source, locator, name]
            if command == "import" && project_flag == "--project" && instance_flag == "--instance" =>
        {
            import(project, instance, student, delivery, source, locator, Some(name))
        }
        _ => Err("usage: thot assignments import PROJECT GROUP STUDENT_ID DELIVERY_ID SOURCE_ID LOCATOR [NAME] | import --project PATH --instance ID STUDENT_ID DELIVERY_ID SOURCE_ID LOCATOR [NAME]".into()),
    }
}

/// Validate a proposed assignment, ask for instructor confirmation, and atomically update one resource binding.
///
/// # Parameters
/// - `project`: selected v1 project path.
/// - `group`: instance group ID.
/// - `student_id`: roster student receiving the assignment.
/// - `delivery_id`: logical delivery declared by the assessment.
/// - `source_id`: local or Drive source declared in the instance.
/// - `locator`: `file:` or `gdrive:` locator appropriate for the source.
/// - `name`: optional expected/display filename.
fn import(
    project: &str,
    group: &str,
    student_id: &str,
    delivery_id: &str,
    source_id: &str,
    locator: &str,
    name: Option<&str>,
) -> Result<(), String> {
    let resolved = thot_core::on_demand::resolve(
        Path::new(project),
        true,
        Some(group),
        &Installation::installed(),
    )
    .map_err(|error| error.to_string())?;
    thot_core::on_demand::validate_id(student_id, "student_id")?;
    thot_core::on_demand::validate_id(delivery_id, "delivery_id")?;
    thot_core::on_demand::validate_id(source_id, "source_id")?;
    if !resolved.instance.value["students"]
        .as_sequence()
        .is_some_and(|students| {
            students
                .iter()
                .any(|student| student["student_id"].as_str() == Some(student_id))
        })
    {
        return Err(format!("unknown student ID {student_id:?}"));
    }
    if resolved.assessment.value["deliveries"]
        .get(delivery_id)
        .is_none()
    {
        return Err(format!("unknown logical delivery {delivery_id:?}"));
    }
    let source = &resolved.instance.value["sources"][source_id];
    let kind = source["kind"].as_str().ok_or("source kind missing")?;
    match kind {
        "local" => {
            let relative = locator
                .strip_prefix("file:")
                .ok_or("local assignments require a file: locator")?;
            thot_core::on_demand::validate_local_path(relative, "locator")?;
        }
        "gdrive" => {
            thot_delivery::drive::parse_folder_url(
                source["folder_url"]
                    .as_str()
                    .ok_or("Drive folder_url missing")?,
            )
            .map_err(|error| error.reason)?;
            let id = locator
                .strip_prefix("gdrive:")
                .ok_or("Drive assignments require a gdrive: file ID")?;
            if id.is_empty()
                || id.len() > 256
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            {
                return Err("invalid Drive file ID".into());
            }
        }
        _ => return Err("unsupported source kind".into()),
    }
    if name
        .is_some_and(|value| value.is_empty() || value.len() > 255 || value.contains(['/', '\0']))
    {
        return Err("name must be a display filename without separators".into());
    }
    let path = resolved
        .root
        .join("instances")
        .join(group)
        .join("instance.yaml");
    let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("instance document must be a regular file".into());
    }
    let mut document = resolved.instance.value;
    let assignments = document["assignments"]
        .as_sequence_mut()
        .ok_or("instance assignments must be a sequence")?;
    if assignments.iter().any(|assignment| {
        assignment["student_id"].as_str() == Some(student_id)
            && assignment["resources"].get(delivery_id).is_some()
    }) {
        return Err(format!(
            "student {student_id:?} already has {delivery_id:?}; edit the instance explicitly to replace it"
        ));
    }
    let index = assignments
        .iter()
        .position(|assignment| assignment["student_id"].as_str() == Some(student_id));
    if index.is_none() {
        assignments.push(
            serde_yaml::from_value(
                serde_yaml::to_value(serde_json::json!({"student_id":student_id,"resources":{}}))
                    .map_err(|error| error.to_string())?,
            )
            .map_err(|error| error.to_string())?,
        );
    }
    let index = index.unwrap_or(assignments.len() - 1);
    let assignment = &mut assignments[index];
    if !assignment["resources"].is_mapping() {
        assignment["resources"] = Value::Mapping(Mapping::new());
    }
    let mut binding = Mapping::new();
    binding.insert(Value::from("source"), Value::from(source_id));
    binding.insert(Value::from("locator"), Value::from(locator));
    if let Some(name) = name {
        binding.insert(Value::from("name"), Value::from(name));
    }
    assignment["resources"][delivery_id] = Value::Mapping(binding);
    println!(
        "Proposed assignment for {student_id} / {delivery_id}: source={source_id} locator={locator} name={}",
        name.unwrap_or("(provider name)")
    );
    print!("Write this assignment to {}? [y/N] ", path.display());
    io::stdout().flush().map_err(|error| error.to_string())?;
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|error| error.to_string())?;
    if !answer.trim().eq_ignore_ascii_case("y") {
        return Err("assignment import declined".into());
    }
    let bytes = serde_yaml::to_string(&document).map_err(|error| error.to_string())?;
    atomic_replace(
        &path,
        bytes.as_bytes(),
        metadata.permissions().mode() & 0o777,
    )
}

/// Replace one instance file atomically while preserving its prior permission bits.
///
/// # Parameters
/// - `path`: regular instance file checked by the caller.
/// - `bytes`: complete serialized YAML document.
/// - `mode`: existing permission bits to retain on the replacement.
pub(crate) fn atomic_replace(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let parent = path.parent().ok_or("instance path has no parent")?;
    let temporary = parent.join(format!(".instance-{}.partial", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)
        .map_err(|error| error.to_string())?;
    let result = (|| {
        file.write_all(bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        let current = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
        if current.file_type().is_symlink() || !current.is_file() {
            return Err("instance document changed type before update".into());
        }
        fs::rename(&temporary, path).map_err(|error| error.to_string())?;
        OpenOptions::new()
            .read(true)
            .open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
