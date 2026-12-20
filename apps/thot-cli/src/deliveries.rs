//! Purpose: Discover, inspect, retrieve, and match v1 project delivery sources from the Thot CLI.
//! Author: Carlos; created 2026-12-13; last edited by Codex on 2026-12-15.

use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use thot_core::on_demand::{Installation, ResolvedProject};
use thot_delivery::matching::{IntakeFile, RosterStudent, assignment_rows, match_files};

/// Dispatch independent delivery inspection and retrieval commands.
///
/// # Parameters
/// - `args`: arguments following `thot deliveries`.
pub fn handle(args: &[String]) -> Result<(), String> {
    match args {
        [command, rest @ ..] if command == "guess" => guess_command(rest, true),
        [command, source] if command == "list" => list(None, None, source),
        [command, group, source] if command == "list" => list(None, Some(group), source),
        [command, project, group, source] if command == "list" => {
            list(Some(project), Some(group), source)
        }
        [command, source, file_id, destination] if command == "get" => {
            get(None, None, source, file_id, destination, None)
        }
        [command, group, source, file_id, destination] if command == "get" => {
            get(None, Some(group), source, file_id, destination, None)
        }
        [command, project, group, source, file_id, destination] if command == "get" => {
            get(Some(project), Some(group), source, file_id, destination, None)
        }
        [command, source, file_id, destination, name] if command == "get" => {
            get(None, None, source, file_id, destination, Some(name))
        }
        [command, group, source, file_id, destination, name] if command == "get" => {
            get(None, Some(group), source, file_id, destination, Some(name))
        }
        [command, project, group, source, file_id, destination, name] if command == "get" => {
            get(Some(project), Some(group), source, file_id, destination, Some(name))
        }
        _ => Err("usage: thot deliveries guess [PROJECT] [GROUP] [SOURCE] [STUDENT_ID] | list [PROJECT] [GROUP] SOURCE | get [PROJECT] [GROUP] SOURCE FILE_ID DESTINATION [NAME]".into()),
    }
}

/// Parse optional context flags or the legacy positional form for delivery matching.
///
/// # Parameters
/// - `args`: arguments following `thot deliveries guess`.
pub(crate) fn guess_for_prepare(args: &[String]) -> Result<(), String> {
    guess_command(args, false)
}

fn guess_command(args: &[String], acquire_lock: bool) -> Result<(), String> {
    let mut project = None;
    let mut group = None;
    let mut source = None;
    let mut student = None;
    let mut positional = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let value = args[index].as_str();
        if matches!(
            value,
            "--project" | "--group" | "--instance" | "--source" | "--student"
        ) {
            let argument = args
                .get(index + 1)
                .ok_or_else(|| format!("{value} requires a value"))?;
            let slot = match value {
                "--project" => &mut project,
                "--group" | "--instance" => &mut group,
                "--source" => &mut source,
                _ => &mut student,
            };
            if slot.replace(argument.as_str()).is_some() {
                return Err(format!("{value} was provided more than once"));
            }
            index += 2;
        } else if value.starts_with('-') {
            return Err(format!("unknown guess option {value:?}"));
        } else {
            positional.push(value);
            index += 1;
        }
    }
    if positional.is_empty() {
        return guess_all(project, group, source, student, acquire_lock);
    }
    if project.is_some() || group.is_some() || source.is_some() || student.is_some() {
        return Err("use context flags or positional context arguments, not both".into());
    }
    match positional.as_slice() {
        [project] => guess_all(Some(project), None, None, None, acquire_lock),
        [project, group] => guess_all(Some(project), Some(group), None, None, acquire_lock),
        [project, group, source] => guess_all(Some(project), Some(group), Some(source), None, acquire_lock),
        [project, group, source, student] => {
            guess_all(Some(project), Some(group), Some(source), Some(student), acquire_lock)
        }
        _ => Err("usage: thot deliveries guess [--project PATH] [--instance ID] [--group ID] [--source ID] [--student ID]".into()),
    }
}

/// Infer delivery assignments from configured source files and the project roster.
///
/// # Parameters
/// - `project`: optional project path; the current directory is discovered by default.
/// - `group`: optional group ID; it is inferred when the project has exactly one group.
/// - `source_id`: optional source ID; every configured Drive source is scanned when omitted.
/// - `student_id`: optional roster filter useful for reviewing one student's match.
fn guess_all(
    project: Option<&str>,
    group: Option<&str>,
    source_id: Option<&str>,
    student_id: Option<&str>,
    acquire_lock: bool,
) -> Result<(), String> {
    guess_all_with_installation_and_lock(
        project,
        group,
        source_id,
        student_id,
        &Installation::installed(),
        acquire_lock,
    )
}

#[cfg(test)]
fn guess_all_with_installation(
    project: Option<&str>,
    group: Option<&str>,
    source_id: Option<&str>,
    student_id: Option<&str>,
    installation: &Installation,
) -> Result<(), String> {
    guess_all_with_installation_and_lock(project, group, source_id, student_id, installation, true)
}

fn guess_all_with_installation_and_lock(
    project: Option<&str>,
    group: Option<&str>,
    source_id: Option<&str>,
    student_id: Option<&str>,
    installation: &Installation,
    acquire_lock: bool,
) -> Result<(), String> {
    let resolved = thot_core::on_demand::resolve(
        Path::new(project.unwrap_or(".")),
        project.is_some(),
        group,
        installation,
    )
    .map_err(|error| error.to_string())?;
    let instance_directory = resolved.root.join("instances").join(&resolved.group);
    let _lock = if acquire_lock {
        Some(
            crate::instance::InstanceLock::acquire(&instance_directory)
                .map_err(|error| error.to_string())?,
        )
    } else {
        None
    };
    let instance_path = instance_directory.join("instance.yaml");
    let current_instance: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(&instance_path).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    if acquire_lock && current_instance != resolved.instance.value {
        return Err(
            "instance changed while delivery inventory waited for its lock; retry the command"
                .into(),
        );
    }
    let configured = effective_sources(&resolved)?;
    let sources = configured.as_mapping().ok_or_else(|| {
        "no delivery sources found; configure sources in sources.yaml or the group instance"
            .to_owned()
    })?;
    let deliveries = resolved.assessment.value["deliveries"]
        .as_mapping().filter(|deliveries| !deliveries.is_empty())
        .ok_or("assessment has no logical deliveries; declare at least one in definition/assessment.yaml")?;
    let mut auth = None;
    let selected_sources = if let Some(id) = source_id {
        if configured
            .get(id)
            .and_then(serde_yaml::Value::as_mapping)
            .is_none()
        {
            return Err(format!(
                "unknown source {id:?}; choose one of the configured sources"
            ));
        }
        vec![id.to_owned()]
    } else {
        sources
            .keys()
            .filter_map(serde_yaml::Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let mut files = Vec::<IntakeFile>::new();
    for selected in &selected_sources {
        let source = &configured[selected];
        if let Some(role) = source.get("delivery")
            && !deliveries.contains_key(role)
        {
            return Err(format!(
                "source {selected:?}.delivery must name a logical delivery from the assessment"
            ));
        }
        match source["kind"].as_str() {
            Some("gdrive" | "drive") => {
                let folder = thot_delivery::drive::parse_folder_url(
                    source["folder_url"]
                        .as_str()
                        .ok_or_else(|| format!("source {selected:?} is missing folder_url"))?,
                )
                .map_err(|error| error.reason)?;
                let auth = match &mut auth {
                    Some(auth) => auth,
                    slot @ None => slot.insert(
                        thot_delivery::drive::HostAuth::load(true).map_err(|error| error.reason)?,
                    ),
                };
                let source_files = thot_delivery::drive::list(&folder, auth)
                    .map_err(|error| format!("source {selected:?}: {}", error.reason))?;
                files.extend(source_files.into_iter().map(|file| IntakeFile {
                    source: selected.clone(),
                    locator: format!("gdrive:{}", file.provider_id),
                    name: file.name,
                    reference_error: None,
                }));
            }
            Some("local") => {
                let relative = source["path"].as_str().unwrap_or("deliveries");
                thot_core::on_demand::validate_local_path(relative, "source.path")
                    .map_err(|error| error.to_string())?;
                if relative != "deliveries" && !relative.starts_with("deliveries/") {
                    return Err(format!(
                        "source {selected:?}.path must be inside deliveries/"
                    ));
                }
                let root = resolved
                    .root
                    .join("instances")
                    .join(&resolved.group)
                    .join(relative);
                let local_files = thot_delivery::inventory::local_files(&root)?;
                files.extend(local_files.into_iter().map(|(locator, name)| IntakeFile {
                    source: selected.clone(),
                    locator: format!("file:{locator}"),
                    name,
                    reference_error: None,
                }));
            }
            _ => return Err(format!("unsupported delivery source kind for {selected:?}")),
        }
    }
    let roster_path = resolved
        .root
        .join("instances")
        .join(&resolved.group)
        .join("students.csv");
    let roster_path = if roster_path.is_file() {
        roster_path
    } else {
        resolved.root.join("students.csv")
    };
    let roster = roster(&roster_path, &resolved.instance.value["students"])?;
    let mut invalid_references = Vec::new();
    for selected in &selected_sources {
        let Some(column) = configured[selected]["reference_column"].as_str() else {
            if !configured[selected]["reference_column"].is_null() {
                return Err(format!(
                    "source {selected:?}.reference_column must be a CSV header string"
                ));
            }
            continue;
        };
        if !roster
            .first()
            .is_some_and(|student| student.properties.contains_key(column))
        {
            return Err(format!(
                "source {selected:?}.reference_column {column:?} is not an extra students.csv column"
            ));
        }
        for student in &roster {
            let Some(reference) = student.properties.get(column).map(|value| value.trim()) else {
                continue;
            };
            if reference.is_empty() {
                continue;
            }
            let count = files
                .iter()
                .filter(|file| {
                    file.source == *selected
                        && thot_delivery::matching::reference_matches(reference, file)
                })
                .count();
            if count != 1 {
                invalid_references.push(IntakeFile {
                    source: selected.clone(),
                    locator: reference.to_owned(),
                    name: format!("explicit-reference-{}.txt", student.id),
                    reference_error: Some(if count == 0 {
                        format!("explicit CSV reference in {column:?} was not found in source {selected:?}")
                    } else {
                        format!("explicit CSV reference in {column:?} matches {count} files in source {selected:?}")
                    }),
                });
            }
        }
    }
    files.extend(invalid_references);
    let selected_roster: Vec<_> = roster
        .iter()
        .filter(|student| student_id.is_none_or(|id| student.id == id))
        .collect();
    if selected_roster.is_empty() {
        return Err(match student_id {
            Some(id) => format!("student {id:?} is absent from the roster"),
            None => "the roster is empty; provide students.csv with a student identifier and name"
                .into(),
        });
    }
    files.sort_by(|a, b| (&a.source, &a.name, &a.locator).cmp(&(&b.source, &b.name, &b.locator)));
    let matches = match_files(&files, &configured, deliveries, &roster, student_id);
    let matched_students: BTreeSet<_> = matches
        .iter()
        .filter_map(|row| row.student.as_ref().ok().copied())
        .collect();
    let matched_files = matches.iter().filter(|row| row.student.is_ok()).count();
    let delivery_roles = deliveries
        .keys()
        .filter_map(serde_yaml::Value::as_str)
        .collect::<BTreeSet<_>>();
    let matched_roles = matches
        .iter()
        .filter_map(|row| Some((*row.student.as_ref().ok()?, row.role?)))
        .collect::<BTreeSet<_>>();
    let path = resolved
        .root
        .join("instances")
        .join(&resolved.group)
        .join("instance.yaml");
    let mut instance = resolved.instance.value;
    // Keep imported CSV properties intact. Assignment rows are updated independently.
    let mut instance_sources = configured.clone();
    if let Some(mapping) = instance_sources.as_mapping_mut() {
        for (_, configured_source) in mapping {
            if let Some(configured_source) = configured_source.as_mapping_mut() {
                configured_source.remove(serde_yaml::Value::from("extensions"));
                configured_source.remove(serde_yaml::Value::from("delivery"));
                configured_source.remove(serde_yaml::Value::from("reference_column"));
                if configured_source
                    .get("kind")
                    .and_then(serde_yaml::Value::as_str)
                    == Some("drive")
                {
                    configured_source.insert(
                        serde_yaml::Value::from("kind"),
                        serde_yaml::Value::from("gdrive"),
                    );
                }
            }
        }
    }
    instance["sources"] = instance_sources;
    instance["assignments"] = assignment_rows(&matches);
    let yaml = serde_yaml::to_string(&instance).map_err(|error| error.to_string())?;
    let backup = path.with_file_name(format!(
        "instance.bak_{}",
        chrono::Utc::now().format("%Y%m%d_%H%M%S_%9f")
    ));
    let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("instance document must be a regular file".into());
    }
    fs::copy(&path, &backup)
        .map_err(|error| format!("could not back up {}: {error}", path.display()))?;
    crate::assignments::atomic_replace(
        &path,
        yaml.as_bytes(),
        metadata.permissions().mode() & 0o777,
    )?;
    let instance_directory = path.parent().ok_or("instance path has no parent")?;
    if acquire_lock && instance_directory.join(".instance-state.yaml").is_file() {
        crate::instance::update_state(
            instance_directory,
            yaml.as_bytes(),
            &crate::instance::preparation_input_digest(&resolved.root, &resolved.group)
                .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
    }
    println!(
        "Matched {matched_files} of {} files to {} students. Wrote {} (backup: {}).",
        files.len(),
        matched_students.len(),
        path.display(),
        backup.display()
    );
    println!(
        "Submissions without an assignment ({})",
        files.len() - matched_files
    );
    for row in &matches {
        if let Err(reason) = &row.student {
            println!(
                "  {:?} [{} / {}] — {reason}",
                row.file.name, row.file.source, row.file.locator
            );
        }
    }
    println!(
        "Students without any assignment ({})",
        selected_roster.len() - matched_students.len()
    );
    for student in &selected_roster {
        if !matched_students.contains(student.id.as_str()) {
            println!("  {:?} — {:?}", student.id, student.name);
        }
    }
    println!("Missing delivery roles");
    for student in &selected_roster {
        let missing = delivery_roles
            .iter()
            .filter(|role| !matched_roles.contains(&(student.id.as_str(), **role)))
            .copied()
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            println!("  {:?}: {}", student.id, missing.join(", "));
        }
    }
    if matched_files != files.len() {
        println!(
            "Review the blank student IDs in {} before running the assessment.",
            path.display()
        );
    }
    Ok(())
}

/// Load roster identities from CSV when supplied, otherwise use the instance roster.
///
/// # Parameters
/// - `path`: optional project CSV path.
/// - `fallback`: existing instance roster used when no CSV is present.
fn roster(path: &Path, fallback: &serde_yaml::Value) -> Result<Vec<RosterStudent>, String> {
    if path.exists() {
        return parse_roster_csv(&fs::read_to_string(path).map_err(|error| error.to_string())?);
    }
    Ok(fallback
        .as_sequence()
        .into_iter()
        .flatten()
        .map(|row| RosterStudent {
            id: row["student_id"].as_str().unwrap_or_default().to_owned(),
            name: row["name"].as_str().unwrap_or_default().to_owned(),
            email: row["email"].as_str().map(str::to_owned),
            properties: row["properties"]
                .as_mapping()
                .into_iter()
                .flatten()
                .filter_map(|(key, value)| {
                    Some((key.as_str()?.to_owned(), value.as_str()?.to_owned()))
                })
                .collect(),
        })
        .filter(|row| !row.id.is_empty())
        .collect())
}

/// Parse common English, Spanish, and Catalan roster CSV headers.
///
/// # Parameters
/// - `csv`: UTF-8 CSV text containing identity columns.
fn parse_roster_csv(csv: &str) -> Result<Vec<RosterStudent>, String> {
    let rows = csv
        .lines()
        .map(parse_csv_row)
        .collect::<Result<Vec<_>, _>>()?;
    let header = rows
        .first()
        .ok_or("students.csv is empty")?
        .iter()
        .map(|item| normalize(item))
        .collect::<Vec<_>>();
    let find = |names: &[&str]| {
        header
            .iter()
            .position(|name| names.iter().any(|candidate| name == candidate))
    };
    let id_col = find(&["studentid", "idstudent", "id", "niu", "username", "usuari"]);
    let name_col = find(&["name", "nom", "fullname", "nomcomplet"]);
    let given_col = find(&["givenname", "firstname", "nom", "nombre"]);
    let surname_col = find(&["surname", "lastname", "cognoms", "apellidos"]);
    let email_col = find(&["email", "emailaddress", "adrecaelectronica", "correu"]);
    let identity_cols = [id_col, name_col, given_col, surname_col, email_col]
        .into_iter()
        .flatten()
        .collect::<BTreeSet<_>>();
    rows.iter()
        .skip(1)
        .filter(|row| !row.iter().all(|cell| cell.trim().is_empty()))
        .map(|row| {
            let cell = |index: Option<usize>| {
                index
                    .and_then(|i| row.get(i))
                    .map(String::as_str)
                    .unwrap_or("")
                    .trim()
            };
            let email = cell(email_col);
            let name = if name_col.is_some() && given_col != name_col {
                cell(name_col).to_owned()
            } else {
                [cell(given_col), cell(surname_col)]
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let id = id_col
                .map(|index| cell(Some(index)).to_owned())
                .filter(|id| !id.is_empty())
                .or_else(|| (!email.is_empty()).then(|| email.to_owned()))
                .ok_or("students.csv needs student_id or email column")?;
            let properties = row
                .iter()
                .enumerate()
                .filter(|(index, _)| !identity_cols.contains(index))
                .filter_map(|(index, value)| {
                    let header = rows[0].get(index)?.clone();
                    Some((header, value.trim().to_owned()))
                })
                .collect();
            Ok(RosterStudent {
                id,
                name,
                email: (!email.is_empty()).then(|| email.to_owned()),
                properties,
            })
        })
        .collect()
}

/// Convert a UTF-8 CSV row into cells while honoring quoted commas and escaped quotes.
///
/// # Parameters
/// - `line`: one physical CSV record.
fn parse_csv_row(line: &str) -> Result<Vec<String>, String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = line.chars().peekable();
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                cells.push(std::mem::take(&mut cell));
            }
            _ => cell.push(ch),
        }
    }
    if quoted {
        return Err("students.csv contains an unterminated quoted field".into());
    }
    cells.push(cell);
    Ok(cells)
}

/// Normalize an identity token for case- and punctuation-insensitive filename matching.
///
/// # Parameters
/// - `value`: roster or provider filename text.
fn normalize(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .map(|ch| match ch {
            'à' | 'á' | 'â' | 'ä' | 'ã' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        })
        .filter(|ch| ch.is_alphanumeric())
        .collect()
}

/// Student identity fields used by the delivery matching heuristic.
/// Resolve the selected v1 group and its source declaration.
///
/// # Parameters
/// - `project`: project path supplied by the caller.
/// - `group`: group ID selected for delivery inspection.
/// - `source_id`: source key declared in the instance.
fn source(
    project: Option<&str>,
    group: Option<&str>,
    source_id: &str,
) -> Result<(ResolvedProject, serde_yaml::Value), String> {
    let resolved = thot_core::on_demand::resolve(
        Path::new(project.unwrap_or(".")),
        project.is_some(),
        group,
        &Installation::installed(),
    )
    .map_err(|error| error.to_string())?;
    let sources = effective_sources(&resolved)?;
    let value = sources[source_id].clone();
    if value.is_null() {
        return Err(format!("unknown source {source_id:?}"));
    }
    Ok((resolved, value))
}

/// Merge project, instance-local and inline source settings in increasing precedence.
fn effective_sources(resolved: &ResolvedProject) -> Result<serde_yaml::Value, String> {
    let mut sources = serde_yaml::Mapping::new();
    let instance_dir = resolved.root.join("instances").join(&resolved.group);
    for path in [
        resolved.root.join("sources.yaml"),
        instance_dir.join("sources.yaml"),
    ] {
        if !path.is_file() {
            continue;
        }
        let document: serde_yaml::Value = serde_yaml::from_slice(
            &fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?,
        )
        .map_err(|error| format!("{}: {error}", path.display()))?;
        let entries = document["sources"]
            .as_mapping()
            .ok_or_else(|| format!("{} must contain a sources mapping", path.display()))?;
        sources.extend(entries.clone());
    }
    if let Some(inline) = resolved.instance.value["sources"].as_mapping() {
        for (id, value) in inline {
            let mut effective = value.as_mapping().cloned().unwrap_or_default();
            if let Some(base) = sources.get(id).and_then(serde_yaml::Value::as_mapping) {
                for metadata in ["reference_column", "delivery", "extensions"] {
                    let key = serde_yaml::Value::from(metadata);
                    if !effective.contains_key(&key)
                        && let Some(inherited) = base.get(&key)
                    {
                        effective.insert(key, inherited.clone());
                    }
                }
            }
            sources.insert(id.clone(), serde_yaml::Value::Mapping(effective));
        }
    }
    Ok(serde_yaml::Value::Mapping(sources))
}

/// Print one-level local or paginated Drive source inventory.
///
/// # Parameters
/// - `project`: project directory.
/// - `group`: group ID whose local delivery root is browsed.
/// - `source_id`: source key in the selected instance.
fn list(project: Option<&str>, group: Option<&str>, source_id: &str) -> Result<(), String> {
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
            let entries = thot_delivery::confined::browse(
                &resolved.root,
                &resolved.group,
                source_root,
                None,
                100_000,
            )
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
    project: Option<&str>,
    group: Option<&str>,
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

#[cfg(test)]
mod tests {
    use super::{guess_all_with_installation, normalize, parse_csv_row, parse_roster_csv};
    use std::fs;
    use thot_core::on_demand::Installation;
    use thot_delivery::matching::extension_allowed;

    /// Parses the test roster with localized headers and uses the student ID as identity.
    #[test]
    fn parses_catalan_roster_and_normalizes_student_id() {
        let csv = "Nom,Cognoms,student_id,Adreça electrònica\nJunjie,Chen Pan,junjiechenfp26,junjiechenfp26@ibf.cat\n";
        let roster = parse_roster_csv(csv).unwrap();
        assert_eq!(roster.len(), 1);
        assert_eq!(roster[0].id, "junjiechenfp26");
        assert_eq!(roster[0].name, "Junjie Chen Pan");
        assert_eq!(normalize("Junjie Chen Pan"), "junjiechenpan");
        assert_eq!(normalize("Adreça electrònica"), "adrecaelectronica");
    }

    /// CSV explicit references override ambiguous names and invalid references stay reviewable.
    #[test]
    fn csv_references_resolve_inventory_and_invalid_values_remain_unassigned() {
        use thot_delivery::matching::{IntakeFile, assignment_rows, match_files};

        let roster = parse_roster_csv(
            "student_id,name,submission_ref\ns01,Alex,folder/alex.ova\ns02,Alex,folder/missing.ova\n",
        )
        .unwrap();
        let sources: serde_yaml::Value = serde_yaml::from_str(
            "inbox: {kind: local, delivery: ova, reference_column: submission_ref}",
        )
        .unwrap();
        let deliveries: serde_yaml::Mapping = serde_yaml::from_str("ova: {kind: file}").unwrap();
        let mut files = vec![IntakeFile {
            source: "inbox".into(),
            locator: "file:folder/alex.ova".into(),
            name: "Alex.ova".into(),
            reference_error: None,
        }];
        let unresolved = IntakeFile {
            source: "inbox".into(),
            locator: "folder/missing.ova".into(),
            name: "explicit-reference-s02.txt".into(),
            reference_error: Some("explicit CSV reference was not found in inventory".into()),
        };
        files.push(unresolved);
        let matches = match_files(&files, &sources, &deliveries, &roster, None);
        assert_eq!(*matches[0].student.as_ref().unwrap(), "s01");
        assert_eq!(
            matches[1].student.as_ref().unwrap_err(),
            "explicit CSV reference was not found in inventory"
        );
        let rows = assignment_rows(&matches);
        assert_eq!(rows[0]["student_id"], "s01");
        assert_eq!(rows[1]["student_id"], "");
    }

    /// Preparation inventory preserves CSV properties, resolves nested local references and writes review rows.
    #[test]
    fn prepared_instance_keeps_properties_and_reports_missing_explicit_local_reference() {
        let root =
            std::env::temp_dir().join(format!("thot-instance-flow-{}", uuid::Uuid::new_v4()));
        let instance_dir = root.join("instances/IABD2026");
        let system_dir = root.join("test-system");
        fs::create_dir_all(instance_dir.join("deliveries/nested")).unwrap();
        fs::create_dir_all(root.join("definition")).unwrap();
        fs::create_dir_all(system_dir.join("platforms")).unwrap();
        fs::write(
            root.join("project.yaml"),
            "schema_version: thot.project/v1\nproject_id: fixture\nname: Fixture\n",
        )
        .unwrap();
        fs::write(
            root.join("sources.yaml"),
            "schema_version: thot.sources/v1\nsources:\n  local: {kind: local, path: deliveries/ignored}\n",
        )
        .unwrap();
        fs::write(
            root.join("definition/assessment.yaml"),
            include_str!("../../../examples/bash-hello-world/definition/assessment.yaml"),
        )
        .unwrap();
        fs::write(
            system_dir.join("defaults.yaml"),
            "schema_version: thot.defaults/v1\nsettings: {default_profile: alpine}\n",
        )
        .unwrap();
        fs::write(
            system_dir.join("platforms/alpine.yaml"),
            include_str!("../../../deploy/platforms/alpine.yaml"),
        )
        .unwrap();
        fs::write(instance_dir.join("students.csv"), "student_id,name,submission_path,api_ip\ns01,Alex,nested/s01.sh,https://api.example.test\ns02,Sam,nested/missing.sh,https://api2.example.test\n").unwrap();
        fs::write(instance_dir.join("deliveries/nested/s01.sh"), "#!/bin/sh\n").unwrap();
        fs::write(instance_dir.join("sources.yaml"), "schema_version: thot.sources/v1\nsources:\n  local: {kind: local, delivery: script, reference_column: submission_path}\n").unwrap();
        let students = thot_core::on_demand::roster::parse_roster_csv(
            &fs::read_to_string(instance_dir.join("students.csv")).unwrap(),
        )
        .unwrap();
        let mut instance = serde_yaml::Mapping::new();
        instance.insert("schema_version".into(), "thot.instance/v2".into());
        instance.insert("instance_id".into(), "IABD2026".into());
        instance.insert("students".into(), serde_yaml::Value::Sequence(students));
        fs::write(
            instance_dir.join("instance.yaml"),
            serde_yaml::to_string(&instance).unwrap(),
        )
        .unwrap();

        let installation = Installation {
            system: system_dir,
            user: None,
            catalog: root.join("catalog"),
            native: root.join("native"),
        };
        guess_all_with_installation(
            Some(root.to_str().unwrap()),
            Some("IABD2026"),
            None,
            None,
            &installation,
        )
        .unwrap();
        let prepared: serde_yaml::Value =
            serde_yaml::from_slice(&fs::read(instance_dir.join("instance.yaml")).unwrap()).unwrap();
        assert_eq!(
            prepared["students"][0]["properties"]["api_ip"],
            "https://api.example.test"
        );
        assert!(prepared["sources"]["local"]["reference_column"].is_null());
        assert_eq!(prepared["assignments"][0]["student_id"], "s01");
        assert_eq!(
            prepared["assignments"][0]["resources"]["script"]["locator"],
            "file:nested/s01.sh"
        );
        assert_eq!(prepared["assignments"][1]["student_id"], "");
        fs::write(
            instance_dir.join("deliveries/nested/missing.sh"),
            "#!/bin/sh\n",
        )
        .unwrap();
        guess_all_with_installation(
            Some(root.to_str().unwrap()),
            Some("IABD2026"),
            None,
            None,
            &installation,
        )
        .unwrap();
        let refreshed: serde_yaml::Value =
            serde_yaml::from_slice(&fs::read(instance_dir.join("instance.yaml")).unwrap()).unwrap();
        assert!(
            refreshed["assignments"]
                .as_sequence()
                .unwrap()
                .iter()
                .any(|row| row["student_id"] == "s02")
        );
        let _ = fs::remove_dir_all(root);
    }

    /// Parses standard CSV quoting, including commas and escaped quotation marks.
    #[test]
    fn parses_quoted_csv_cells() {
        assert_eq!(
            parse_csv_row("\"A, B\",\"She said \"\"hi\"\"\"").unwrap(),
            vec!["A, B", "She said \"hi\""]
        );
    }

    /// Inventories nested local deliveries and applies the configured extension filter.
    #[test]
    fn local_source_inventory_is_recursive_and_filtered() {
        let root =
            std::env::temp_dir().join(format!("thot-delivery-source-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::write(root.join("nested/junjie.ova"), b"ova").unwrap();
        fs::write(root.join("report.pdf"), b"report").unwrap();
        let source: serde_yaml::Value = serde_yaml::from_str("extensions: [.ova]").unwrap();
        let files = thot_delivery::inventory::local_files(&root).unwrap();
        let matching = files
            .into_iter()
            .filter(|(_, name)| extension_allowed(name, &source))
            .collect::<Vec<_>>();
        assert_eq!(
            matching,
            [("nested/junjie.ova".into(), "junjie.ova".into())]
        );
        fs::remove_dir_all(root).unwrap();
    }
}
