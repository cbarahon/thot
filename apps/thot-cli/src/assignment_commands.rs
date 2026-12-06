//! Purpose: Parses assignment CLI commands, reads YAML/JSON imports, and renders responses.
use crate::{
    Settings, api_client::ApiClient, current_project_path, output::print_yaml, with_project_query,
};
use reqwest::Method;
use serde_json::{Value, json};
use std::{fs, path::Path};

pub async fn handle(
    args: &[String],
    settings: &Settings,
) -> Result<(), Box<dyn std::error::Error>> {
    let (action, input_path, json_output) = parse_args(args)?;
    let client = ApiClient::new(settings)?;
    let project_path = current_project_path()?;
    let response = match action {
        "guess" => {
            client
                .request(
                    Method::POST,
                    "/api/v1/assignments/guess",
                    Some(json!({"project_path": project_path})),
                )
                .await?
        }
        "get" => {
            let endpoint = with_project_query("/api/v1/assignments/get", project_path.as_deref());
            client.request(Method::GET, &endpoint, None).await?
        }
        "import" => {
            let path = input_path.ok_or("usage: thot assignments import FILE [--json]")?;
            let mut value = read_input(Path::new(&path))?;
            if let Some(project_path) = project_path {
                value["project_path"] = json!(project_path);
            }
            client
                .request(Method::POST, "/api/v1/assignments/import", Some(value))
                .await?
        }
        _ => return Err("usage: thot assignments guess|get|import FILE [--json]".into()),
    };
    if json_output {
        println!("{}", serde_json::to_string_pretty(&response)?);
    } else {
        print_yaml(&response)?;
    }
    Ok(())
}

fn parse_args(args: &[String]) -> Result<(&str, Option<String>, bool), Box<dyn std::error::Error>> {
    let Some(action) = args.first().map(String::as_str) else {
        return Err("usage: thot assignments guess|get|import FILE [--json]".into());
    };
    let mut json_output = false;
    let mut positional = Vec::new();
    for argument in &args[1..] {
        if argument == "--json" {
            if json_output {
                return Err("--json may only be specified once".into());
            }
            json_output = true;
        } else {
            positional.push(argument.clone());
        }
    }
    let input_path = match (action, positional.as_slice()) {
        ("guess" | "get", []) => None,
        ("import", [path]) => Some(path.clone()),
        ("guess" | "get", _) => {
            return Err("usage: thot assignments guess|get [--json]".into());
        }
        ("import", _) => return Err("usage: thot assignments import FILE [--json]".into()),
        _ => return Err("usage: thot assignments guess|get|import FILE [--json]".into()),
    };
    Ok((action, input_path, json_output))
}

fn read_input(path: &Path) -> Result<Value, Box<dyn std::error::Error>> {
    let contents = fs::read_to_string(path)?;
    let value = match serde_json::from_str::<Value>(&contents) {
        Ok(value) => value,
        Err(json_error) => {
            let yaml =
                serde_yaml::from_str::<serde_yaml::Value>(&contents).map_err(|yaml_error| {
                    format!("invalid JSON ({json_error}) or YAML ({yaml_error})")
                })?;
            serde_json::to_value(yaml)?
        }
    };
    if !value.is_object() || !value.get("assignments").is_some_and(Value::is_array) {
        return Err("assignment input must be an object with an assignments array".into());
    }
    Ok(value)
}

pub fn handle_sandbox(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use thot_kvm_alpine::{read_roster_file, read_students_file, validate_assignments};
    let (action, input_path, json_output) = parse_args(args)?;
    let project = std::env::current_dir()?.canonicalize()?;
    let (config, _) = thot_kvm_alpine::settings::load(&project)?;
    let response = if action == "get" {
        serde_json::to_value(read_roster_file(&project, &config.assignments_file)?)?
    } else {
        let students = read_students_file(&project, &config.students_file)?;
        let inventory = crate::delivery_agent_commands::sandbox_agent(&project, &config)?.list()?;
        if let Some(input_path) = input_path {
            let input = read_input(Path::new(&input_path))?;
            let mut unassigned = 0;
            for platform in &config.sandbox_platforms {
                let roster = validate_assignments(
                    &students,
                    &serde_yaml::to_value(&input)?,
                    &platform.lifecycle.student_clone.name_prefix,
                    &inventory,
                )?;
                unassigned = roster
                    .iter()
                    .filter(|entry| entry.selections.is_empty())
                    .count();
            }
            let path = Path::new(&config.assignments_file);
            if path
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                return Err("assignments_file must be a safe project-relative path".into());
            }
            let parent = project
                .join(path.parent().ok_or("invalid assignments_file")?)
                .canonicalize()?;
            if !parent.starts_with(&project) {
                return Err("assignments_file escapes the project directory".into());
            }
            let destination = parent.join(path.file_name().ok_or("invalid assignments_file")?);
            let bytes = if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                serde_json::to_vec_pretty(&input)?
            } else {
                serde_yaml::to_string(&input)?.into_bytes()
            };
            let temporary = parent.join(format!(".thot-assignments-{}", uuid::Uuid::new_v4()));
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            let result = file
                .write_all(&bytes)
                .and_then(|()| fs::rename(&temporary, destination));
            if result.is_err() {
                let _ = fs::remove_file(&temporary);
            }
            result?;
            eprintln!("{unassigned} roster student(s) have no assigned deliveries.");
            input
        } else {
            let students = students["students"]
                .as_sequence()
                .ok_or("students file must contain a students list")?;
            let mut matches = vec![Vec::new(); students.len()];
            let mut ambiguous_files = Vec::new();
            let mut name_counts = std::collections::HashMap::new();
            for delivery in &inventory {
                *name_counts.entry(delivery.name.as_str()).or_insert(0usize) += 1;
            }
            for delivery in &inventory {
                let (recipient, ambiguous) = unique_recipient(&delivery.name, students);
                if ambiguous {
                    ambiguous_files.push(delivery.name.clone());
                }
                if let Some(index) = recipient {
                    matches[index].push(delivery);
                }
            }
            let mut property_matches = Vec::new();
            for (student, deliveries) in students.iter().zip(matches) {
                let id = student["student_id"]
                    .as_str()
                    .ok_or("each student must have a student_id")?;
                for delivery in deliveries {
                    if name_counts[delivery.name.as_str()] > 1 && delivery.provider_id.is_none() {
                        eprintln!(
                            "Duplicate filename candidate {:?} has no stable provider ID and cannot be selected automatically.",
                            delivery.name
                        );
                        continue;
                    }
                    let locator = match delivery.provider_id.as_deref() {
                        Some(provider_id) => format!("gdrive:{provider_id}"),
                        None => format!("file:{}", delivery.name),
                    };
                    property_matches.push(thot_engine::assignments::PropertyDeliveryMatch {
                        student_id: id.to_owned(),
                        filename: delivery.name.clone(),
                        locator,
                        stable_id: delivery.provider_id.clone(),
                    });
                }
            }
            if !ambiguous_files.is_empty() {
                eprintln!(
                    "Ambiguous student match; review manually: {}",
                    ambiguous_files.join(", ")
                );
            }
            let assignments_path = project.join(&config.assignments_file);
            let reviewed = assignments_path
                .is_file()
                .then(|| read_roster_file(&project, &config.assignments_file))
                .and_then(Result::ok)
                .and_then(|document| serde_json::to_value(document).ok())
                .filter(|document| document.get("assignments").is_some_and(Value::is_array))
                .unwrap_or_else(|| json!({"schema_version":"thot.dev/v2","assignments":[]}));
            thot_engine::assignments::guess_properties(&property_matches, &reviewed)?
        }
    };
    if json_output {
        println!("{}", serde_json::to_string_pretty(&response)?);
    } else {
        print_yaml(&response)?;
    }
    Ok(())
}

/// Guess ownership per file. Require a unique account ID or a given-name and
/// surname combination. A first name or fuzzy match alone cannot assign a file.
fn unique_recipient(filename: &str, students: &[serde_yaml::Value]) -> (Option<usize>, bool) {
    use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
    fn normalize(value: &str) -> String {
        value
            .nfd()
            .filter(|ch| !is_combining_mark(*ch))
            .flat_map(char::to_lowercase)
            .collect()
    }
    fn compact(value: &str) -> String {
        normalize(value)
            .chars()
            .filter(|ch| ch.is_alphanumeric())
            .collect()
    }

    let stem = Path::new(filename)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(filename);
    let normalized = normalize(stem);
    let filename_tokens = normalized
        .split(|ch: char| !ch.is_alphanumeric())
        .collect::<Vec<_>>();
    let joined = filename_tokens.concat();
    let mut best = None;
    let mut rank = 0;
    let mut ambiguous = false;
    for (index, student) in students.iter().enumerate() {
        let field = |key: &str| student[key].as_str().unwrap_or_default();
        let (email_user, _) = field("email").split_once('@').unwrap_or(("", ""));
        let account_match = [field("student_id"), email_user].into_iter().any(|value| {
            let id = compact(value);
            id.chars().count() >= 3 && (joined == id || filename_tokens.contains(&id.as_str()))
        });
        let name = field("name");
        let (first, remaining) = name.split_once(char::is_whitespace).unwrap_or((name, ""));
        let first = compact(first);
        let surname = field("surname")
            .split_whitespace()
            .next()
            .or_else(|| remaining.split_whitespace().next())
            .map(compact)
            .unwrap_or_default();
        let name_match = first.chars().count() >= 2
            && surname.chars().count() >= 3
            && (joined.contains(&format!("{first}{surname}"))
                || joined.contains(&format!("{surname}{first}")));
        let score = if account_match {
            2
        } else if name_match {
            1
        } else {
            0
        };
        if score > rank {
            rank = score;
            best = Some(index);
            ambiguous = false;
        } else if score == rank && score > 0 {
            best = None;
            ambiguous = true;
        }
    }
    (best, ambiguous)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipient_matching_reports_ties_but_not_unrelated_filenames() {
        let students = serde_yaml::from_str::<serde_yaml::Value>(
            "students:\n  - {student_id: s1, name: Ada Example, email: first@example.org}\n  - {student_id: s2, name: Ada Example, email: second@example.org}\n",
        )
        .unwrap();
        let students = students["students"].as_sequence().unwrap();

        assert_eq!(
            unique_recipient("unrelated-file.pdf", students),
            (None, false)
        );
        assert_eq!(unique_recipient("ada-example.pdf", students), (None, true));
    }
}
