//! Purpose: Discover, inspect, retrieve, and match v1 project delivery sources from the Thot CLI.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-14.

use std::{
    collections::BTreeMap,
    fs,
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
        [command, rest @ ..] if command == "guess" => guess_command(rest),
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
fn guess_command(args: &[String]) -> Result<(), String> {
    let mut project = None;
    let mut group = None;
    let mut source = None;
    let mut student = None;
    let mut positional = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let value = args[index].as_str();
        if matches!(value, "--project" | "--group" | "--source" | "--student") {
            let argument = args
                .get(index + 1)
                .ok_or_else(|| format!("{value} requires a value"))?;
            let slot = match value {
                "--project" => &mut project,
                "--group" => &mut group,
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
        return guess_all(project, group, source, student);
    }
    if project.is_some() || group.is_some() || source.is_some() || student.is_some() {
        return Err("use context flags or positional context arguments, not both".into());
    }
    match positional.as_slice() {
        [project] => guess_all(Some(project), None, None, None),
        [project, group] => guess_all(Some(project), Some(group), None, None),
        [project, group, source] => guess_all(Some(project), Some(group), Some(source), None),
        [project, group, source, student] => {
            guess_all(Some(project), Some(group), Some(source), Some(student))
        }
        _ => Err("usage: thot deliveries guess [--project PATH] [--group ID] [--source ID] [--student ID]".into()),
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
) -> Result<(), String> {
    let resolved = thot_core::on_demand::resolve(
        Path::new(project.unwrap_or(".")),
        project.is_some(),
        group,
        &Installation::installed(),
    )
    .map_err(|error| error.to_string())?;
    let source_path = resolved.root.join("sources.yaml");
    let configured = if source_path.is_file() {
        let value: serde_yaml::Value = serde_yaml::from_slice(
            &fs::read(&source_path)
                .map_err(|error| format!("{}: {error}", source_path.display()))?,
        )
        .map_err(|error| format!("{}: {error}", source_path.display()))?;
        value["sources"].clone()
    } else {
        resolved.instance.value["sources"].clone()
    };
    let sources = configured.as_mapping().ok_or_else(|| {
        "no delivery sources found; configure sources in sources.yaml or the group instance"
            .to_owned()
    })?;
    let mut auth = thot_delivery::drive::HostAuth::load(true).map_err(|error| error.reason)?;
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
    let mut files = Vec::<(String, String, String)>::new();
    for selected in &selected_sources {
        let source = &configured[selected];
        match source["kind"].as_str() {
            Some("gdrive" | "drive") => {
                let folder = thot_delivery::drive::parse_folder_url(
                    source["folder_url"]
                        .as_str()
                        .ok_or_else(|| format!("source {selected:?} is missing folder_url"))?,
                )
                .map_err(|error| error.reason)?;
                let source_files = thot_delivery::drive::list(&folder, &mut auth)
                    .map_err(|error| format!("source {selected:?}: {}", error.reason))?;
                files.extend(source_files.into_iter().filter_map(|file| {
                    extension_allowed(&file.name, source)
                        .then(|| (selected.clone(), file.provider_id, file.name))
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
                let local_files = local_delivery_files(&root)?;
                files.extend(local_files.into_iter().filter_map(|(locator, name)| {
                    extension_allowed(&name, source).then(|| (selected.clone(), locator, name))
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
    let mut roster = roster(&roster_path, &resolved.instance.value["students"])?;
    if let Some(student_id) = student_id {
        roster.retain(|student| student.id == student_id);
        if roster.is_empty() {
            return Err(format!("student {student_id:?} is absent from the roster"));
        }
    }
    if roster.is_empty() {
        return Err(
            "the roster is empty; provide students.csv with a student identifier and name".into(),
        );
    }
    let mut assignments = BTreeMap::<String, Vec<(String, String)>>::new();
    let mut unresolved = Vec::new();
    for (source_id, locator, filename) in &files {
        let ranked = roster
            .iter()
            .map(|student| {
                let haystack = normalize(filename);
                let score = [
                    student.id.as_str(),
                    student.name.as_str(),
                    student.email.as_deref().unwrap_or(""),
                ]
                .into_iter()
                .filter(|needle| !needle.is_empty() && haystack.contains(&normalize(needle)))
                .map(|needle| {
                    if needle == student.id {
                        100
                    } else if Some(needle) == student.email.as_deref() {
                        80
                    } else {
                        60
                    }
                })
                .max()
                .unwrap_or(0);
                (score, student.id.as_str())
            })
            .filter(|(score, _)| *score > 0)
            .collect::<Vec<_>>();
        let best = ranked.iter().map(|(score, _)| *score).max().unwrap_or(0);
        let winners = ranked
            .iter()
            .filter(|(score, _)| *score == best)
            .map(|(_, id)| *id)
            .collect::<std::collections::BTreeSet<_>>();
        if winners.len() == 1 {
            assignments
                .entry(winners.iter().next().unwrap().to_string())
                .or_default()
                .push((source_id.clone(), locator.clone()));
        } else if student_id.is_none() {
            unresolved.push(filename.clone());
        }
    }
    let deliveries = resolved.assessment.value["deliveries"]
        .as_mapping()
        .ok_or("assessment has no deliveries map")?;
    let delivery_entries = deliveries.iter().collect::<Vec<_>>();
    let [delivery_entry] = delivery_entries.as_slice() else {
        return Err("bulk guessing needs exactly one logical delivery; configure a narrower source or assign multiple deliveries explicitly".into());
    };
    let delivery_id = delivery_entry.0.as_str().ok_or("delivery ID is invalid")?;
    let path = resolved
        .root
        .join("instances")
        .join(&resolved.group)
        .join("instance.yaml");
    let mut instance = resolved.instance.value;
    instance["students"] = roster_value(&roster)?;
    let mut instance_sources = configured.clone();
    if let Some(mapping) = instance_sources.as_mapping_mut() {
        for (_, configured_source) in mapping {
            if let Some(configured_source) = configured_source.as_mapping_mut() {
                configured_source.remove(serde_yaml::Value::from("extensions"));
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
    let mut assignment_values = Vec::new();
    for student in &roster {
        if let Some(ids) = assignments.get(&student.id) {
            if ids.len() != 1 {
                unresolved.extend(ids.iter().filter_map(|(_, id)| {
                    files
                        .iter()
                        .find(|(_, file_id, _)| file_id == id)
                        .map(|(_, _, name)| name.clone())
                }));
                continue;
            }
            let (source, locator, name) = files
                .iter()
                .find(|(source, file_id, _)| source == &ids[0].0 && file_id == &ids[0].1)
                .expect("matched Drive file remains available");
            let locator = if configured[source]["kind"] == "local" {
                format!("file:{locator}")
            } else {
                format!("gdrive:{locator}")
            };
            assignment_values.push(serde_json::json!({"student_id":student.id,"resources":{delivery_id:{"source":source,"locator":locator,"name":name}}}));
        }
    }
    let matched_students = assignment_values.len();
    if let Some(student_id) = student_id.filter(|_| matched_students != 1) {
        return Err(format!(
            "expected one matching delivery for student {:?}, found {}; inspect source extensions and resolve duplicate or missing filenames before retrying",
            student_id, matched_students
        ));
    }
    instance["assignments"] =
        serde_yaml::to_value(&assignment_values).map_err(|error| error.to_string())?;
    let backup = path.with_file_name(format!(
        "instance.bak_{}",
        chrono::Utc::now().format("%Y%m%d_%H%M%S")
    ));
    if path.exists() {
        fs::copy(&path, &backup)
            .map_err(|error| format!("could not back up {}: {error}", path.display()))?;
    }
    let yaml = serde_yaml::to_string(&instance).map_err(|error| error.to_string())?;
    fs::write(&path, yaml)
        .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    println!(
        "matched {} deliverable(s) to {} student(s); wrote {}{}",
        matched_students,
        matched_students,
        path.display(),
        if backup.exists() {
            format!(" (backup: {})", backup.display())
        } else {
            String::new()
        }
    );
    if !unresolved.is_empty() {
        eprintln!(
            "{} file(s) need manual matching: {}",
            unresolved.len(),
            unresolved.join(", ")
        );
    }
    Ok(())
}

/// Determine whether a listed delivery filename matches the source's optional extension filter.
///
/// # Parameters
/// - `filename`: basename supplied by the source inventory.
/// - `source`: source mapping containing an optional `extensions` sequence.
fn extension_allowed(filename: &str, source: &serde_yaml::Value) -> bool {
    let Some(extensions) = source["extensions"].as_sequence() else {
        return true;
    };
    let extension = Path::new(filename)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    extensions
        .iter()
        .filter_map(serde_yaml::Value::as_str)
        .any(|expected| {
            expected
                .trim_start_matches('.')
                .eq_ignore_ascii_case(extension)
        })
}

/// Recursively inventory regular files beneath a local delivery source without following symlinks.
///
/// # Parameters
/// - `root`: configured source directory whose relative paths become `file:` locators.
fn local_delivery_files(root: &Path) -> Result<Vec<(String, String)>, String> {
    let metadata =
        fs::symlink_metadata(root).map_err(|error| format!("{}: {error}", root.display()))?;
    if !metadata.file_type().is_dir() {
        return Err(format!(
            "local delivery source {} is not a directory",
            root.display()
        ));
    }
    let mut pending = vec![root.to_path_buf()];
    let mut files = Vec::new();
    while let Some(directory) = pending.pop() {
        let mut entries = fs::read_dir(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?
            .map(|entry| entry.map_err(|error| error.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries.into_iter().rev() {
            let file_type = entry.file_type().map_err(|error| error.to_string())?;
            if file_type.is_symlink() {
                return Err(format!(
                    "local delivery source contains a symlink: {}",
                    entry.path().display()
                ));
            }
            if file_type.is_dir() {
                pending.push(entry.path());
            } else if file_type.is_file() {
                let path = entry.path();
                let locator = path
                    .strip_prefix(root)
                    .map_err(|error| error.to_string())?
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/");
                let name = path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .ok_or("local delivery filename is not valid UTF-8")?
                    .to_owned();
                files.push((locator, name));
            }
        }
    }
    files.sort();
    Ok(files)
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
            Ok(RosterStudent {
                id,
                name,
                email: (!email.is_empty()).then(|| email.to_owned()),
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
struct RosterStudent {
    id: String,
    name: String,
    email: Option<String>,
}

/// Convert selected roster identities into the standard compact instance roster representation.
///
/// # Parameters
/// - `roster`: roster identities selected for this group instance.
fn roster_value(roster: &[RosterStudent]) -> Result<serde_yaml::Value, String> {
    let rows = roster
        .iter()
        .map(|student| {
            let mut row = serde_yaml::Mapping::new();
            row.insert(
                serde_yaml::Value::from("student_id"),
                serde_yaml::Value::from(student.id.as_str()),
            );
            row.insert(
                serde_yaml::Value::from("name"),
                serde_yaml::Value::from(student.name.as_str()),
            );
            if let Some(email) = &student.email {
                row.insert(
                    serde_yaml::Value::from("email"),
                    serde_yaml::Value::from(email.as_str()),
                );
            }
            serde_yaml::Value::Mapping(row)
        })
        .collect::<Vec<_>>();
    serde_yaml::to_value(rows).map_err(|error| error.to_string())
}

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
    let catalogue = resolved.root.join("sources.yaml");
    let sources = if catalogue.is_file() {
        let document: serde_yaml::Value =
            serde_yaml::from_slice(&fs::read(&catalogue).map_err(|error| error.to_string())?)
                .map_err(|error| format!("{}: {error}", catalogue.display()))?;
        document["sources"].clone()
    } else {
        resolved.instance.value["sources"].clone()
    };
    let value = sources[source_id].clone();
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
    use super::{
        extension_allowed, local_delivery_files, normalize, parse_csv_row, parse_roster_csv,
    };
    use std::fs;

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
        let files = local_delivery_files(&root).unwrap();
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
