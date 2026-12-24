use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_yaml::{Mapping, Value};

/// Select the roster CSV for one instance, preferring its local copy.
///
/// The project-root fallback is opt-in and is intended only for an explicitly selected
/// legacy instance. Both candidate paths must be regular files; symlinks and other file
/// types are rejected before they are read.
pub fn resolve_roster_csv(
    root: &Path,
    instance_id: &str,
    allow_legacy_project_roster: bool,
) -> Result<Option<PathBuf>, String> {
    let instance = root.join("instances").join(instance_id);
    let local = instance.join("students.csv");
    if regular_roster(&local)? {
        return Ok(Some(local));
    }
    if allow_legacy_project_roster {
        let project = root.join("students.csv");
        if regular_roster(&project)? {
            return Ok(Some(project));
        }
    }
    Ok(None)
}

fn regular_roster(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(true),
        Ok(_) => Err(format!("{} must be a regular file", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Import a CSV roster, retaining every non-identity column as a student property.
pub fn parse_roster_csv(input: &str) -> Result<Vec<Value>, String> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let rows = parse_records(input)?;
    let header = rows.first().ok_or("students.csv is empty")?;
    if header.is_empty() || header.iter().any(|name| name.trim().is_empty()) {
        return Err("students.csv contains an empty header".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    if header.iter().any(|name| !seen.insert(name)) {
        return Err("students.csv contains duplicate headers".into());
    }
    let normalized = header
        .iter()
        .map(|name| normalize(name))
        .collect::<Vec<_>>();
    let find = |names: &[&str]| {
        let mut hits = normalized
            .iter()
            .enumerate()
            .filter(|(_, name)| names.contains(&name.as_str()));
        let first = hits.next().map(|(i, _)| i);
        if hits.next().is_some() {
            return Err(format!(
                "students.csv: ambiguous identity columns for {}",
                names[0]
            ));
        }
        Ok(first)
    };
    let id = find(&["studentid", "idstudent", "id", "niu", "username", "usuari"])?;
    let full = find(&["fullname", "nomcomplet", "name", "nombrecompleto"])?;
    let given = find(&["givenname", "firstname", "nom", "nombre"])?;
    let surname = find(&["surname", "lastname", "cognoms", "apellidos"])?;
    let email = find(&[
        "email",
        "emailaddress",
        "adrecaelectronica",
        "correu",
        "correoelectronico",
        "correuelectronic",
    ])?;
    let identity = [id, full, given, surname, email]
        .into_iter()
        .flatten()
        .collect::<std::collections::BTreeSet<_>>();
    let mut students = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    for (row_no, row) in rows.iter().enumerate().skip(1) {
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        if row.len() != header.len() {
            return Err(format!(
                "students.csv row {} has {} cells, expected {}",
                row_no + 1,
                row.len(),
                header.len()
            ));
        }
        let cell = |index: Option<usize>| {
            index
                .and_then(|i| row.get(i))
                .map(|s| s.trim())
                .unwrap_or("")
        };
        let email_value = cell(email);
        let student_id = cell(id).to_owned();
        let student_id = if student_id.is_empty() {
            email_value.to_owned()
        } else {
            student_id
        };
        if student_id.is_empty() {
            return Err(format!(
                "students.csv row {} needs student_id or email",
                row_no + 1
            ));
        }
        if !ids.insert(student_id.clone()) {
            return Err(format!(
                "students.csv contains duplicate student ID {student_id:?}"
            ));
        }
        let name = if full.is_some() {
            cell(full).to_owned()
        } else {
            [cell(given), cell(surname)]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut student = Mapping::new();
        student.insert(Value::from("student_id"), Value::from(student_id.as_str()));
        student.insert(
            Value::from("name"),
            Value::from(if !name.is_empty() {
                &name
            } else if email_value.is_empty() {
                &student_id
            } else {
                email_value
            }),
        );
        if !email_value.is_empty() {
            student.insert(Value::from("email"), Value::from(email_value));
        }
        let mut properties = Mapping::new();
        for (index, key) in header.iter().enumerate() {
            if !identity.contains(&index) {
                properties.insert(
                    Value::from(key.as_str()),
                    if row[index].trim().is_empty() {
                        Value::Null
                    } else {
                        Value::from(row[index].as_str())
                    },
                );
            }
        }
        if !properties.is_empty() {
            student.insert(Value::from("properties"), Value::Mapping(properties));
        }
        students.push(Value::Mapping(student));
    }
    if students.is_empty() {
        return Err("students.csv has no students".into());
    }
    Ok(students)
}
fn normalize(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            x => x,
        })
        .filter(|c| c.is_alphanumeric())
        .collect()
}
fn parse_records(input: &str) -> Result<Vec<Vec<String>>, String> {
    let delimiter = if input.lines().next().unwrap_or("").matches(';').count()
        > input.lines().next().unwrap_or("").matches(',').count()
    {
        ';'
    } else {
        ','
    };
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut chars = input.chars().peekable();
    let mut quoted = false;
    let mut closed = false;
    while let Some(c) = chars.next() {
        if closed && c != delimiter && !matches!(c, '\n' | '\r') {
            return Err(format!(
                "students.csv row {}: unexpected text after quote",
                rows.len() + 1
            ));
        }
        if c == delimiter || c == '\n' {
            closed = false
        }
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if cell.is_empty() || quoted => {
                closed = quoted;
                quoted = !quoted
            }
            '"' => {
                return Err(format!(
                    "students.csv row {}: unexpected quote",
                    rows.len() + 1
                ));
            }
            _ if c == delimiter && !quoted => {
                row.push(std::mem::take(&mut cell));
            }
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            _ => cell.push(c),
        }
    }
    if quoted {
        return Err("students.csv contains an unterminated quoted field".into());
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    for row in &mut rows {
        for cell in row {
            if cell.ends_with('\r') {
                cell.pop();
            }
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_nonempty_extra_headers_verbatim_and_preserves_blank_keys() {
        let rows = parse_roster_csv("\u{feff}Nom,Cognoms,Adreça electrònica,API.URL,Code\nAlex,Example,alex@example.org,https://api.example/prod,0012\nMaria,Example,maria@example.org,,").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["student_id"], "alex@example.org");
        assert_eq!(rows[0]["properties"]["API.URL"], "https://api.example/prod");
        assert_eq!(rows[0]["properties"]["Code"], "0012");
        assert_eq!(rows[1]["properties"].get("Code"), Some(&Value::Null));
    }
    #[test]
    fn rejects_duplicate_ids_headers_and_row_width() {
        assert!(parse_roster_csv("student_id,Code,Code\na,1,2").is_err());
        assert!(parse_roster_csv("student_id\na\na").is_err());
        assert!(parse_roster_csv("student_id,Code\na").is_err());
    }
}
