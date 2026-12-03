//! Purpose: Parses project students.csv files and maps localized headers to student fields.
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
};
use thot_core::StudentInput;

#[derive(Debug, Clone)]
pub struct RosterImport {
    pub headers: Vec<String>,
    pub students: Vec<StudentInput>,
    pub malformed: Vec<(u64, String)>,
}

pub fn parse_students_csv(
    contents: &str,
) -> Result<(Vec<StudentInput>, Vec<(u64, String)>), String> {
    let roster = parse_roster_csv(contents)?;
    Ok((roster.students, roster.malformed))
}

/// Preserve unknown roster columns as canonical, string-valued properties.
pub fn parse_roster_csv(contents: &str) -> Result<RosterImport, String> {
    let mut records = parse_csv(contents);
    if records.is_empty() {
        return Err("students.csv is empty".into());
    }
    let headers = records
        .remove(0)
        .map_err(|error| format!("students.csv header is invalid: {error}"))?;
    let mut indexes = HashMap::new();
    let mut seen = HashSet::new();
    let mut canonical_headers = Vec::with_capacity(headers.len());
    for (index, header) in headers.iter().enumerate() {
        let canonical = if let Some(field) = field_kind(header) {
            field.to_owned()
        } else {
            normalize_property_key(header)
                .ok_or_else(|| format!("students.csv header at column {} is empty", index + 1))?
        };
        if !seen.insert(canonical.clone()) {
            return Err(format!(
                "students.csv contains duplicate normalized header {canonical:?} at column {}",
                index + 1
            ));
        }
        indexes.insert(canonical.clone(), index);
        canonical_headers.push(canonical);
    }
    let name_index = *indexes
        .get("name")
        .ok_or("students.csv must have a name/Nom/Nombre column")?;
    let email_index = *indexes
        .get("email")
        .ok_or("students.csv must have an email/Email/Mail column")?;
    let mut students = Vec::new();
    let mut malformed = Vec::new();
    for (index, record) in records.into_iter().enumerate() {
        let row_number = index as u64 + 2;
        let record = match record {
            Ok(record) => record,
            Err(error) => {
                malformed.push((row_number, error));
                continue;
            }
        };
        if record.len() != headers.len() {
            malformed.push((
                row_number,
                format!(
                    "expected {} columns but found {}",
                    headers.len(),
                    record.len()
                ),
            ));
            continue;
        }
        let value = |kind: &str| {
            indexes
                .get(kind)
                .and_then(|index| record.get(*index))
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
        };
        let properties = canonical_headers
            .iter()
            .enumerate()
            .filter(|(_, key)| !is_standard_field(key))
            .filter_map(|(column, key)| {
                let raw = record.get(column)?;
                (!raw.is_empty()).then(|| (key.clone(), raw.clone()))
            })
            .collect::<BTreeMap<_, _>>();
        students.push(StudentInput {
            source_row: Some(row_number),
            name: record[name_index].trim().to_owned(),
            surname: value("surname"),
            email: record[email_index].trim().to_owned(),
            external_id: value("external_id"),
            group_name: value("group"),
            center: value("center"),
            birth_date: value("birth_date"),
            properties,
        });
    }
    Ok(RosterImport {
        headers: canonical_headers,
        students,
        malformed,
    })
}

fn is_standard_field(key: &str) -> bool {
    matches!(
        key,
        "name" | "surname" | "email" | "external_id" | "group" | "center" | "birth_date"
    )
}

fn normalize_property_key(header: &str) -> Option<String> {
    let mut key = String::new();
    let mut separator = false;
    for character in header.trim().to_lowercase().chars() {
        let character = match character {
            'à' | 'á' | 'â' | 'ä' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        };
        if character.is_ascii_alphanumeric() {
            if separator && !key.is_empty() {
                key.push('_');
            }
            key.push(character);
            separator = false;
        } else if character == '_' {
            if !key.is_empty() && !key.ends_with('_') {
                key.push('_');
            }
            separator = false;
        } else {
            separator = true;
        }
    }
    while key.ends_with('_') {
        key.pop();
    }
    (!key.is_empty()).then_some(key)
}

fn normalize_header(header: &str) -> String {
    header
        .trim()
        .to_lowercase()
        .chars()
        .map(|character| match character {
            'à' | 'á' | 'â' | 'ä' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            other => other,
        })
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

fn field_kind(header: &str) -> Option<&'static str> {
    match normalize_header(header).as_str() {
        "nom" | "nombre" | "name" | "studentname" | "first" | "firstname" | "givenname"
        | "nombrealumno" | "nombreestudiante" => Some("name"),
        "adrecaelectronica"
        | "direcciondecorreoelectronico"
        | "correoelectronico"
        | "correo"
        | "emailaddress"
        | "email"
        | "mail" => Some("email"),
        "cognom" | "cognoms" | "apellido" | "apellidos" | "surname" | "lastname" | "familyname" => {
            Some("surname")
        }
        "id" | "identificador" | "studentid" | "idalumno" | "idestudiante" | "username"
        | "userid" | "externalid" | "externalstudentid" | "studentnumber" => Some("external_id"),
        "grup" | "grupo" | "group" | "class" => Some("group"),
        "centre" | "centro" | "center" | "school" | "institute" => Some("center"),
        "datanaixement" | "fechanacimiento" | "birthdate" | "dateofbirth" | "dob" => {
            Some("birth_date")
        }
        _ => None,
    }
}

pub(crate) fn parse_csv(contents: &str) -> Vec<Result<Vec<String>, String>> {
    let characters = contents.chars().collect::<Vec<_>>();
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut after_quote = false;
    let mut error: Option<String> = None;
    let mut has_content = false;
    let mut index = 0;
    while index < characters.len() {
        let ch = characters[index];
        if quoted {
            if ch == '"' {
                if characters.get(index + 1) == Some(&'"') {
                    field.push('"');
                    index += 1;
                } else {
                    quoted = false;
                    after_quote = true;
                }
            } else {
                field.push(ch);
            }
        } else if after_quote {
            match ch {
                ',' => {
                    row.push(std::mem::take(&mut field));
                    after_quote = false;
                    has_content = true;
                }
                '\n' | '\r' => {
                    row.push(std::mem::take(&mut field));
                    push_row(&mut rows, &mut row, &mut error, has_content);
                    after_quote = false;
                    has_content = false;
                    if ch == '\r' && characters.get(index + 1) == Some(&'\n') {
                        index += 1;
                    }
                }
                ch if ch.is_whitespace() => {}
                _ => {
                    error.get_or_insert_with(|| "unexpected character after closing quote".into());
                }
            };
        } else {
            match ch {
                '"' if field.is_empty() => {
                    quoted = true;
                    has_content = true;
                }
                '"' => {
                    error.get_or_insert_with(|| "quote inside an unquoted field".into());
                }
                ',' => {
                    row.push(std::mem::take(&mut field));
                    has_content = true;
                }
                '\n' | '\r' => {
                    row.push(std::mem::take(&mut field));
                    push_row(&mut rows, &mut row, &mut error, has_content);
                    has_content = false;
                    if ch == '\r' && characters.get(index + 1) == Some(&'\n') {
                        index += 1;
                    }
                }
                _ => {
                    field.push(ch);
                    has_content = true;
                }
            }
        }
        index += 1;
    }
    if quoted {
        error.get_or_insert_with(|| "unterminated quoted field".into());
    }
    if !row.is_empty() || !field.is_empty() || has_content || after_quote || error.is_some() {
        row.push(field);
        push_row(&mut rows, &mut row, &mut error, true);
    }
    rows
}

fn push_row(
    rows: &mut Vec<Result<Vec<String>, String>>,
    row: &mut Vec<String>,
    error: &mut Option<String>,
    has_content: bool,
) {
    if has_content || row.iter().any(|field| !field.is_empty()) || error.is_some() {
        if let Some(error) = error.take() {
            rows.push(Err(error));
        } else {
            rows.push(Ok(std::mem::take(row)));
        }
    } else {
        row.clear();
        error.take();
    }
}

#[derive(Deserialize)]
struct StudentsFile {
    students: Vec<StudentInput>,
}

/// Loads exactly one supported roster source from the project snapshot.
pub(crate) fn load_project_students(
    project_root: &Path,
) -> Result<Option<(Vec<StudentInput>, Vec<(u64, String)>)>, String> {
    let csv_path = project_root.join("students.csv");
    let yaml_path = project_root.join("students.yaml");
    let regular = |path: &Path| -> Result<bool, String> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                Err(format!(
                    "project roster {} must be a regular non-symlink file",
                    path.display()
                ))
            }
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(format!(
                "cannot inspect project roster {}: {error}",
                path.display()
            )),
        }
    };
    let has_csv = regular(&csv_path)?;
    let has_yaml = regular(&yaml_path)?;
    if has_csv && has_yaml {
        return Err(
            "project contains both students.csv and students.yaml; keep exactly one roster source"
                .into(),
        );
    }
    if has_csv {
        let contents = fs::read_to_string(&csv_path)
            .map_err(|e| format!("cannot read project students.csv: {e}"))?;
        let (students, malformed) = parse_students_csv(&contents)?;
        return Ok(Some((students, malformed)));
    }
    if has_yaml {
        let contents =
            fs::read(&yaml_path).map_err(|e| format!("cannot read project students.yaml: {e}"))?;
        let file: StudentsFile = serde_yaml::from_slice(&contents)
            .map_err(|e| format!("invalid project students.yaml: {e}"))?;
        return Ok(Some((file.students, Vec::new())));
    }
    Ok(None)
}

/// Writes current project roster data in the selected source format.
pub(crate) fn persist_project_students(
    project_path: &Path,
    students: &[StudentInput],
) -> Result<(), String> {
    if !project_path.is_dir() {
        return Ok(());
    }
    let csv_path = project_path.join("students.csv");
    let yaml_path = project_path.join("students.yaml");
    let csv_exists = fs::symlink_metadata(&csv_path).is_ok();
    let yaml_exists = fs::symlink_metadata(&yaml_path).is_ok();
    if csv_exists && yaml_exists {
        return Err(
            "project contains both students.csv and students.yaml; keep exactly one roster source"
                .into(),
        );
    }
    let (path, bytes) = if csv_exists {
        let optional_headers = students
            .iter()
            .flat_map(|student| student.properties.keys().cloned())
            .collect::<std::collections::BTreeSet<_>>();
        let mut headers = vec![
            "name",
            "surname",
            "email",
            "external_id",
            "group",
            "center",
            "birth_date",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
        headers.extend(optional_headers.iter().cloned());
        let mut output = headers
            .iter()
            .map(|header| csv_quote(header))
            .collect::<Vec<_>>()
            .join(",");
        output.push('\n');
        for student in students {
            let mut fields = vec![
                student.name.as_str(),
                student.surname.as_deref().unwrap_or(""),
                student.email.as_str(),
                student.external_id.as_deref().unwrap_or(""),
                student.group_name.as_deref().unwrap_or(""),
                student.center.as_deref().unwrap_or(""),
                student.birth_date.as_deref().unwrap_or(""),
            ];
            fields.extend(optional_headers.iter().map(|key| {
                student
                    .properties
                    .get(key)
                    .map(String::as_str)
                    .unwrap_or("")
            }));
            output.push_str(
                &fields
                    .iter()
                    .map(|value| csv_quote(value))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            output.push('\n');
        }
        (csv_path, output.into_bytes())
    } else {
        let value = serde_json::json!({"students": students});
        (
            yaml_path,
            serde_yaml::to_string(&value)
                .map_err(|e| e.to_string())?
                .into_bytes(),
        )
    };
    if fs::symlink_metadata(&path)
        .is_ok_and(|metadata| metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(format!(
            "project roster {} must be a regular non-symlink file",
            path.display()
        ));
    }
    atomic_write(&path, &bytes).map_err(|e| format!("cannot persist project roster: {e}"))
}

fn csv_quote(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&temporary, bytes)?;
    fs::rename(temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roster_csv_preserves_optional_values_as_strings() {
        let parsed = parse_roster_csv(
            "Nom,Email,id,Website URL,Roster Code\nAda,ada@example.org,00123, https://example.org ,00042\n",
        )
        .unwrap();
        assert_eq!(
            parsed.headers,
            ["name", "email", "external_id", "website_url", "roster_code"]
        );
        assert_eq!(parsed.students[0].external_id.as_deref(), Some("00123"));
        assert_eq!(parsed.students[0].properties["roster_code"], "00042");
        assert_eq!(
            parsed.students[0].properties["website_url"],
            " https://example.org "
        );
    }

    #[test]
    fn roster_csv_rejects_duplicate_normalized_headers() {
        let error = parse_roster_csv("name,Nom,email\nAda,Ada,ada@example.org\n").unwrap_err();
        assert!(error.contains("duplicate normalized header \"name\""));
    }

    #[test]
    fn roster_csv_rejects_optional_header_collisions_after_normalization() {
        let error =
            parse_roster_csv("name,email,Website URL,website_url\nAda,ada@example.org,a,b\n")
                .unwrap_err();
        assert!(error.contains("duplicate normalized header \"website_url\""));
    }

    #[test]
    fn project_yaml_roster_loader_preserves_optional_properties() {
        let root = std::env::temp_dir().join(format!(
            "thot-yaml-roster-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("students.yaml"),
            "students:\n  - external_id: '00123'\n    name: Ada\n    email: ada@example.org\n    properties:\n      roster_code: '00042'\n",
        )
        .unwrap();

        let (students, malformed) = load_project_students(&root).unwrap().unwrap();
        assert!(malformed.is_empty());
        assert_eq!(students[0].external_id.as_deref(), Some("00123"));
        assert_eq!(students[0].properties["roster_code"], "00042");

        fs::remove_dir_all(root).unwrap();
    }
}
