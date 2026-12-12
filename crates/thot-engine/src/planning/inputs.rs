use std::{collections::BTreeMap, io::ErrorKind, path::Path};

use serde::Serialize;
use serde_yaml::{Mapping, Value};
use thot_core::on_demand::{
    ResolvedProject, Result, keys, list, map, string, validate_label, validate_local_path,
};

use super::id;

#[derive(Debug, Serialize)]
pub(super) struct Delivery {
    kind: &'static str,
    required: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct Student {
    student_id: String,
    name: String,
    assignments: BTreeMap<String, Assignment>,
}

#[derive(Debug, Serialize)]
struct Assignment {
    source: String,
    source_directory: String,
    locator: String,
}

pub(super) fn deliveries(assessment: &Value) -> Result<BTreeMap<String, Delivery>> {
    let empty = Mapping::new();
    let definitions = assessment
        .get("deliveries")
        .map(|value| map(value, "deliveries"))
        .transpose()?
        .unwrap_or(&empty);
    let mut deliveries = BTreeMap::new();
    for (name, value) in definitions {
        let name = id(name, "deliveries")?;
        let path = format!("deliveries.{name}");
        keys(value, &path, &["kind", "required"])?;
        if value["kind"].as_str() != Some("file") {
            return Err(format!("{path}.kind: only file deliveries are supported"));
        }
        let required = value
            .get("required")
            .map_or(Some(true), Value::as_bool)
            .ok_or_else(|| format!("{path}.required: expected a boolean"))?;
        if !required {
            return Err(format!(
                "{path}.required: optional deliveries are unsupported"
            ));
        }
        deliveries.insert(
            name.to_owned(),
            Delivery {
                kind: "file",
                required,
            },
        );
    }
    Ok(deliveries)
}

pub(super) fn students(
    project: &ResolvedProject,
    deliveries: &BTreeMap<String, Delivery>,
) -> Result<Vec<Student>> {
    let instance = &project.instance.value;
    let instance_root = project.root.join("instances").join(&project.group);
    let empty = Mapping::new();
    let mut sources = BTreeMap::new();
    for (key, source) in instance
        .get("sources")
        .map(|value| map(value, "sources"))
        .transpose()?
        .unwrap_or(&empty)
    {
        let name = id(key, "sources")?;
        let field = format!("sources.{name}");
        keys(source, &field, &["kind", "path", "folder_url"])?;
        if source["kind"].as_str() != Some("local") || source.get("folder_url").is_some() {
            return Err(format!(
                "{field}: only local sources with an optional path are supported"
            ));
        }
        let field = format!("{field}.path");
        let relative = source
            .get("path")
            .map(|value| string(value, &field))
            .transpose()?
            .unwrap_or("deliveries");
        validate_local_path(relative, &field)?;
        if relative != "deliveries" && !relative.starts_with("deliveries/") {
            return Err(format!(
                "{field}: source must be inside this instance's deliveries directory"
            ));
        }
        check_existing(&instance_root, relative, true, &field)?;
        sources.insert(name, relative);
    }

    let roster = list(&instance["students"], "students")?;
    if roster.is_empty() {
        return Err("students: at least one student is required".into());
    }
    let mut indexes = BTreeMap::new();
    let mut students = Vec::new();
    for (index, record) in roster.iter().enumerate() {
        let field = format!("students[{index}]");
        keys(
            record,
            &field,
            &["student_id", "name", "email", "properties"],
        )?;
        for unsupported in ["email", "properties"] {
            if record.get(unsupported).is_some() {
                super::unsupported_unless_empty(record, &field, unsupported, false).map_err(
                    |_| {
                        format!(
                            "{field}.{unsupported}: unsupported in the Bash assessment workflow"
                        )
                    },
                )?;
            }
        }
        let student_id = string(&record["student_id"], &format!("{field}.student_id"))?;
        if student_id.is_empty()
            || student_id.len() > 256
            || student_id.contains('\0')
            || indexes.insert(student_id, index).is_some()
        {
            return Err(format!(
                "{field}.student_id: invalid or duplicate student ID {student_id:?}"
            ));
        }
        let name = match record.get("name") {
            Some(name) => {
                validate_label(name, &format!("{field}.name"))?;
                name.as_str().unwrap()
            }
            None => student_id,
        };
        students.push(Student {
            student_id: student_id.to_owned(),
            name: name.to_owned(),
            assignments: BTreeMap::new(),
        });
    }

    let mut assigned = std::collections::BTreeSet::new();
    for (index, assignment) in instance
        .get("assignments")
        .map(|value| list(value, "assignments"))
        .transpose()?
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        let field = format!("assignments[{index}]");
        keys(
            assignment,
            &field,
            &["student_id", "student_ids", "resources"],
        )?;
        if assignment.get("student_ids").is_some() {
            return Err(format!(
                "{field}.student_ids: shared assignments are unsupported"
            ));
        }
        let student_id = string(&assignment["student_id"], &format!("{field}.student_id"))?;
        let student = *indexes
            .get(student_id)
            .ok_or_else(|| format!("{field}.student_id: unknown student {student_id:?}"))?;
        if !assigned.insert(student) {
            return Err(format!(
                "{field}.student_id: student already has an assignment"
            ));
        }
        let resources = map(&assignment["resources"], &format!("{field}.resources"))?;
        if resources.is_empty() {
            return Err(format!("{field}.resources: expected at least one delivery"));
        }
        for (resource, binding) in resources {
            let resource = id(resource, &format!("{field}.resources"))?;
            let field = format!("{field}.resources.{resource}");
            if !deliveries.contains_key(resource) {
                return Err(format!("{field}: unknown logical delivery"));
            }
            keys(binding, &field, &["source", "locator", "name"])?;
            if binding.get("name").is_some() {
                return Err(format!(
                    "{field}.name: custom delivery names are unsupported"
                ));
            }
            let source = id(&binding["source"], &format!("{field}.source"))?;
            let source_directory = sources
                .get(source)
                .ok_or_else(|| format!("{field}.source: unknown source {source:?}"))?;
            let locator = string(&binding["locator"], &format!("{field}.locator"))?;
            let relative = locator
                .strip_prefix("file:")
                .ok_or_else(|| format!("{field}.locator: expected a file: locator"))?;
            validate_local_path(relative, &format!("{field}.locator"))?;
            check_existing(
                &instance_root.join(source_directory),
                relative,
                false,
                &format!("{field}.locator"),
            )?;
            students[student].assignments.insert(
                resource.to_owned(),
                Assignment {
                    source: source.to_owned(),
                    source_directory: (*source_directory).to_owned(),
                    locator: locator.to_owned(),
                },
            );
        }
    }
    Ok(students)
}

// Missing paths are resolved as assignments, not evidence of absence. Acquisition
// re-opens the components relative to the instance and verifies the staged bytes.
fn check_existing(root: &Path, relative: &str, last_is_dir: bool, field: &str) -> Result<()> {
    let mut path = root.to_path_buf();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        match path.symlink_metadata() {
            Ok(meta)
                if if last_is_dir || parts.peek().is_some() {
                    meta.is_dir()
                } else {
                    meta.is_file()
                } => {}
            Ok(_) => {
                return Err(format!(
                    "{field}: invalid type or symlink at {}",
                    path.display()
                ));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::PermissionDenied
                ) =>
            {
                return Ok(());
            }
            Err(error) => return Err(format!("{field}: {}: {error}", path.display())),
        }
    }
    Ok(())
}
