//! Purpose: Validate logical deliveries, typed sources, roster rows, and frozen assignments.
//! Author: Carlos; created 2026-12-12; last edited by Codex on 2026-12-15.

use std::{collections::BTreeMap, io::ErrorKind, path::Path};

use serde::Serialize;
use serde_yaml::{Mapping, Value};
use thot_core::on_demand::{
    ResolvedProject, Result, keys, list, map, string, validate_label, validate_local_path,
};

use super::id;

/// A typed source frozen from the selected instance document.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Source {
    /// Local original tree confined to the selected instance.
    Local { path: String },
    /// Drive folder selected by its canonical HTTPS URL.
    Drive { folder_url: String },
}

#[derive(Debug, Serialize)]
pub(super) struct Delivery {
    pub(super) kind: &'static str,
    required: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct Student {
    student_id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    properties: BTreeMap<String, String>,
    assignments: BTreeMap<String, Assignment>,
}

#[derive(Debug, Serialize)]
struct Assignment {
    source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_directory: Option<String>,
    locator: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

/// Validate and type the logical file deliveries declared by an assessment.
///
/// # Parameters
/// - `assessment`: resolved assessment YAML mapping.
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
        let kind = match value["kind"].as_str() {
            Some("file") => "file",
            Some("directory") => "directory",
            _ => return Err(format!("{path}.kind: expected file or directory")),
        };
        let required = value
            .get("required")
            .map_or(Some(true), Value::as_bool)
            .ok_or_else(|| format!("{path}.required: expected a boolean"))?;
        deliveries.insert(name.to_owned(), Delivery { kind, required });
    }
    Ok(deliveries)
}

/// Validate roster assignments and return typed source and student snapshots.
///
/// # Parameters
/// - `project`: selected v1 project and instance documents.
/// - `deliveries`: validated logical delivery declarations.
pub(super) fn students(
    project: &ResolvedProject,
    deliveries: &BTreeMap<String, Delivery>,
) -> Result<(Vec<Student>, BTreeMap<String, Source>)> {
    read_students(
        &project.instance.value,
        &project.root.join("instances").join(&project.group),
        deliveries,
    )
}

pub(super) fn read_students(
    instance: &Value,
    instance_root: &Path,
    deliveries: &BTreeMap<String, Delivery>,
) -> Result<(Vec<Student>, BTreeMap<String, Source>)> {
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
        match source["kind"].as_str() {
            Some("local") if source.get("folder_url").is_none() => {
                let path_field = format!("{field}.path");
                let relative = source
                    .get("path")
                    .map(|value| string(value, &path_field))
                    .transpose()?
                    .unwrap_or("deliveries");
                validate_local_path(relative, &path_field)?;
                if relative != "deliveries" && !relative.starts_with("deliveries/") {
                    return Err(format!(
                        "{path_field}: source must be inside this instance's deliveries directory"
                    ));
                }
                check_existing(instance_root, relative, true, &path_field)?;
                sources.insert(
                    name.to_owned(),
                    Source::Local {
                        path: relative.to_owned(),
                    },
                );
            }
            Some("gdrive") if source.get("path").is_none() => {
                let folder_url = string(
                    source.get("folder_url").ok_or_else(|| {
                        format!("{field}.folder_url: required for a gdrive source")
                    })?,
                    &format!("{field}.folder_url"),
                )?;
                let folder = thot_delivery::drive::parse_folder_url(folder_url)
                    .map_err(|error| format!("{field}.folder_url: {}", error.reason))?;
                sources.insert(
                    name.to_owned(),
                    Source::Drive {
                        folder_url: folder.url,
                    },
                );
            }
            _ => {
                return Err(format!(
                    "{field}: expected local with path or gdrive with folder_url"
                ));
            }
        }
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
        let mut properties = BTreeMap::new();
        if let Some(raw) = record.get("properties") {
            for (key, value) in map(raw, &format!("{field}.properties"))? {
                let key = string(key, &format!("{field}.properties key"))?;
                if value.is_null() {
                    continue;
                }
                let value = string(value, &format!("{field}.properties.{key}"))?;
                if key == "handtime_url" {
                    let url = url::Url::parse(value).map_err(|_| {
                        format!("{field}.properties.{key}: expected an HTTP(S) URL")
                    })?;
                    if !matches!(url.scheme(), "http" | "https")
                        || url.host_str().is_none()
                        || !url.username().is_empty()
                        || url.password().is_some()
                        || url.query().is_some()
                        || url.fragment().is_some()
                    {
                        return Err(format!(
                            "{field}.properties.{key}: expected an HTTP(S) URL without credentials, query, or fragment"
                        ));
                    }
                }
                properties.insert(
                    key.to_owned(),
                    if key == "handtime_url" {
                        value.trim_end_matches('/').to_owned()
                    } else {
                        value.to_owned()
                    },
                );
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
        let email = record
            .get("email")
            .map(|value| string(value, &format!("{field}.email")))
            .transpose()?
            .map(str::to_owned);
        students.push(Student {
            student_id: student_id.to_owned(),
            name: name.to_owned(),
            email,
            properties,
            assignments: BTreeMap::new(),
        });
    }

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
            &["student_id", "student_ids", "resources", "reason"],
        )?;
        if assignment.get("student_ids").is_some() {
            return Err(format!(
                "{field}.student_ids: shared assignments are unsupported"
            ));
        }
        let student = match assignment.get("student_id") {
            Some(Value::Null) => None,
            Some(value) => {
                let student_id = string(value, &format!("{field}.student_id"))?;
                if student_id.trim().is_empty() {
                    None
                } else {
                    Some(*indexes.get(student_id).ok_or_else(|| {
                        format!("{field}.student_id: unknown student {student_id:?}")
                    })?)
                }
            }
            None => {
                return Err(format!(
                    "{field}.student_id: required; use a blank value for review"
                ));
            }
        };
        if student.is_none()
            && assignment["reason"]
                .as_str()
                .is_some_and(|s| s.starts_with("explicit CSV reference"))
        {
            continue;
        }
        let resources = map(&assignment["resources"], &format!("{field}.resources"))?;
        if resources.is_empty() {
            return Err(format!("{field}.resources: expected at least one delivery"));
        }
        for (resource, binding) in resources {
            let unclassified = student.is_none() && resource.as_str() == Some("");
            let resource = if unclassified {
                ""
            } else {
                id(resource, &format!("{field}.resources"))?
            };
            let field = format!("{field}.resources.{resource}");
            if !unclassified && !deliveries.contains_key(resource) {
                return Err(format!("{field}: unknown logical delivery"));
            }
            keys(binding, &field, &["source", "locator", "name"])?;
            let source = id(&binding["source"], &format!("{field}.source"))?;
            let source_definition = &instance["sources"][source];
            if source_definition.is_null() {
                return Err(format!("{field}.source: unknown source {source:?}"));
            }
            let locator = string(&binding["locator"], &format!("{field}.locator"))?;
            let source_directory = match sources.get(source) {
                Some(Source::Local { path }) => Some(path.clone()),
                Some(Source::Drive { .. }) => None,
                None => return Err(format!("{field}.source: unknown source {source:?}")),
            };
            match source_definition["kind"].as_str() {
                Some("local") => {
                    let relative = locator.strip_prefix("file:").ok_or_else(|| {
                        format!("{field}.locator: expected a file: locator for local source")
                    })?;
                    validate_local_path(relative, &format!("{field}.locator"))?;
                    check_existing(
                        &instance_root.join(
                            source_directory
                                .as_deref()
                                .ok_or("local source path missing")?,
                        ),
                        relative,
                        deliveries
                            .get(resource)
                            .is_some_and(|delivery| delivery.kind == "directory"),
                        &format!("{field}.locator"),
                    )?;
                }
                Some("gdrive") => {
                    if deliveries
                        .get(resource)
                        .is_some_and(|delivery| delivery.kind == "directory")
                    {
                        return Err(format!(
                            "{field}: directory deliveries currently require a local source"
                        ));
                    }
                    let file_id = locator
                        .strip_prefix("gdrive:")
                        .ok_or_else(|| format!("{field}.locator: expected a gdrive: file ID"))?;
                    if file_id.is_empty()
                        || file_id.len() > 256
                        || !file_id
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                    {
                        return Err(format!("{field}.locator: invalid opaque Drive file ID"));
                    }
                }
                _ => return Err(format!("{field}.source: unsupported source kind")),
            }
            let name = binding
                .get("name")
                .map(|value| string(value, &format!("{field}.name")))
                .transpose()?
                .map(str::to_owned);
            let Some(student) = student else { continue };
            if name.as_ref().is_some_and(|name| {
                name.is_empty() || name.len() > 255 || name.contains(['/', '\0'])
            }) {
                return Err(format!(
                    "{field}.name: expected a display filename without path separators"
                ));
            }
            if students[student].assignments.contains_key(resource) {
                return Err(format!(
                    "{field}: student already has an assignment for {resource:?}"
                ));
            }
            students[student].assignments.insert(
                resource.to_owned(),
                Assignment {
                    source: source.to_owned(),
                    source_directory,
                    locator: locator.to_owned(),
                    name,
                },
            );
        }
    }
    Ok((students, sources))
}

/// Check existing source components without following links; absent assignments remain intake evidence.
///
/// # Parameters
/// - `root`: selected group instance root.
/// - `relative`: validated slash-separated relative path.
/// - `last_is_dir`: require the final existing component to be a directory.
/// - `field`: configuration field path used in diagnostics.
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
