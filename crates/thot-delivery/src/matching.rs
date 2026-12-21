//! Classify Thot intake files by delivery role and associate them with roster students.
//! Author: Codex; created and last edited 2026-12-15.

use std::{collections::BTreeMap, path::Path};

use serde_yaml::{Mapping, Value};

/// Identity fields used by filename matching. Extra roster properties are intentionally ignored.
#[derive(Debug, Clone)]
pub struct RosterStudent {
    pub id: String,
    pub name: String,
    pub email: Option<String>,
    /// CSV columns not consumed as identity fields, keyed by their exact header.
    pub properties: BTreeMap<String, String>,
}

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

pub fn extension_allowed(filename: &str, source: &Value) -> bool {
    let Some(extensions) = source["extensions"].as_sequence() else {
        return true;
    };
    let extension = Path::new(filename)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    extensions.iter().filter_map(Value::as_str).any(|expected| {
        expected
            .trim_start_matches('.')
            .eq_ignore_ascii_case(extension)
    })
}

/// One file discovered by a local or Drive inventory.
pub struct IntakeFile {
    pub source: String,
    pub locator: String,
    pub name: String,
    /// Review diagnostic for a CSV reference that did not resolve uniquely in inventory.
    pub reference_error: Option<String>,
}

/// One file's inferred role and either the matched student or a review diagnostic.
pub struct Match<'a> {
    pub file: &'a IntakeFile,
    pub role: Option<&'a str>,
    pub student: Result<&'a str, String>,
}

/// Classify and match all `files` using the declared `deliveries` and configured `sources`.
///
/// Match against the entire `roster` to detect ambiguity even when `student_filter`
/// limits which students receive assignments. Competing files for one student and
/// role all require review.
pub fn match_files<'a>(
    files: &'a [IntakeFile],
    sources: &'a Value,
    deliveries: &'a Mapping,
    roster: &'a [RosterStudent],
    student_filter: Option<&str>,
) -> Vec<Match<'a>> {
    let identities = roster
        .iter()
        .map(|student| {
            let email = student.email.as_deref().unwrap_or_default();
            let aliases = [
                (100, normalize(&student.id)),
                (90, normalize(email)),
                (60, normalize(&student.name)),
            ];
            (student.id.as_str(), aliases)
        })
        .collect::<Vec<_>>();
    let mut result = Vec::with_capacity(files.len());
    let mut competing = BTreeMap::<_, Vec<usize>>::new();
    for file in files {
        let source = &sources[&file.source];
        let stem = Path::new(&file.name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(&file.name);
        let role = delivery_role(&file.name, source, deliveries);
        let explicit = roster
            .iter()
            .filter(|student| {
                source["reference_column"]
                    .as_str()
                    .and_then(|column| student.properties.get(column))
                    .is_some_and(|reference| {
                        !reference.trim().is_empty() && reference_matches(reference, file)
                    })
            })
            .map(|student| student.id.as_str())
            .collect::<Vec<_>>();
        let student = if let Some(reason) = &file.reference_error {
            Err(reason.clone())
        } else if !extension_allowed(&file.name, source) {
            Err("extension is outside this source's automatic matching filter".into())
        } else if role.is_none() {
            Err("no logical delivery matches the filename extension".into())
        } else if explicit.len() > 1 {
            Err(format!(
                "explicit reference is shared by students: {}",
                explicit.join(", ")
            ))
        } else if let Some(id) = explicit.first() {
            if student_filter.is_some_and(|selected| selected != *id) {
                Err(format!(
                    "explicit reference matches {id}, outside the selected student scope"
                ))
            } else {
                Ok(*id)
            }
        } else if file.name.is_empty() || file.name.len() > 255 || file.name.contains(['/', '\0']) {
            Err("the provider filename cannot be used as an assigned display name".into())
        } else {
            let filename = normalize(stem);
            let parent = file
                .locator
                .strip_prefix("file:")
                .and_then(|path| Path::new(path).parent())
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .map(normalize);
            let mut winners = Vec::new();
            let mut best = 0;
            for (id, aliases) in &identities {
                if roster.iter().find(|r| r.id == *id).is_some_and(|r| {
                    sources
                        .as_mapping()
                        .into_iter()
                        .flatten()
                        .any(|(_, config)| {
                            config["reference_column"]
                                .as_str()
                                .and_then(|col| r.properties.get(col))
                                .is_some_and(|v| !v.trim().is_empty())
                                && delivery_role(&file.name, config, deliveries) == role
                        })
                }) {
                    continue;
                }
                let score = aliases
                    .iter()
                    .filter(|(_, alias)| {
                        !alias.is_empty()
                            && (filename == *alias
                                || parent.as_ref() == Some(alias)
                                || stem
                                    .strip_prefix(id)
                                    .is_some_and(|s| s.starts_with(['-', '_', ' ']))
                                    && *alias == normalize(id))
                    })
                    .map(|(score, _)| *score)
                    .max()
                    .unwrap_or(0);
                if score > best {
                    winners.clear();
                    best = score;
                }
                if score != 0 && score == best {
                    winners.push(*id);
                }
            }
            match winners.as_slice() {
                [] => Err("no student identity matched the filename".into()),
                [id] if student_filter.is_some_and(|selected| selected != *id) => {
                    Err(format!("matches {id}, outside the selected student scope"))
                }
                [id] => Ok(*id),
                _ => Err(format!("ambiguous student match: {}", winners.join(", "))),
            }
        };
        if let (Ok(id), Some(role)) = (&student, role) {
            competing.entry((*id, role)).or_default().push(result.len());
        }
        result.push(Match {
            file,
            role,
            student,
        });
    }
    for ((id, role), indexes) in competing {
        if indexes.len() > 1 {
            for index in indexes {
                result[index].student =
                    Err(format!("multiple {role:?} files match student {id:?}"));
            }
        }
    }
    result
}

/// Compare an explicit CSV reference with an inventory locator or unique provider ID.
pub fn reference_matches(reference: &str, file: &IntakeFile) -> bool {
    let reference = reference.trim();
    if reference == file.locator || reference == file.name {
        return true;
    }
    if let Some(id) = file.locator.strip_prefix("gdrive:")
        && (reference == id || drive_reference_id(reference).as_deref() == Some(id))
    {
        return true;
    }
    if let Some(path) = file.locator.strip_prefix("file:") {
        return reference == path;
    }
    false
}

fn drive_reference_id(reference: &str) -> Option<String> {
    let url = url::Url::parse(reference).ok()?;
    if url.scheme() != "https" || url.host_str() != Some("drive.google.com") {
        return None;
    }
    if let Some(id) = url
        .query_pairs()
        .find_map(|(key, value)| (key == "id" && !value.is_empty()).then(|| value.into_owned()))
    {
        return Some(id);
    }
    let segments = url.path_segments()?.collect::<Vec<_>>();
    let index = segments.iter().position(|segment| *segment == "d")?;
    (segments.get(index.wrapping_sub(1)) == Some(&"file"))
        .then(|| segments.get(index + 1).copied().map(str::to_owned))
        .flatten()
}

/// Infer a role from a source override, a matching extension, or the sole configured role.
///
/// `filename` is the provider's display name, `source` holds intake settings,
/// and `deliveries` lists the assessment's logical roles.
fn delivery_role<'a>(
    filename: &str,
    source: &'a Value,
    deliveries: &'a Mapping,
) -> Option<&'a str> {
    if let Some(role) = source["delivery"].as_str() {
        return Some(role);
    }
    let extension = Path::new(filename)
        .extension()
        .and_then(|value| value.to_str());
    deliveries
        .keys()
        .filter_map(Value::as_str)
        .find(|role| extension.is_some_and(|ext| ext.eq_ignore_ascii_case(role)))
        .or_else(|| {
            (deliveries.len() == 1)
                .then(|| deliveries.keys().next()?.as_str())
                .flatten()
        })
}

/// Write every file in `matches` once, grouping automatic assignments by student.
///
/// Unresolved files get individual rows with a blank student ID. An empty
/// resource key indicates that the professor must also choose the delivery role.
pub fn assignment_rows(matches: &[Match<'_>]) -> Value {
    let mut matched = BTreeMap::<&str, Mapping>::new();
    let mut pending = Vec::new();
    for item in matches {
        let role = Value::from(item.role.unwrap_or_default());
        let file = item.file;
        let binding = Value::Mapping(Mapping::from_iter([
            (Value::from("source"), Value::from(file.source.as_str())),
            (Value::from("locator"), Value::from(file.locator.as_str())),
            (Value::from("name"), Value::from(file.name.as_str())),
        ]));
        match item.student {
            Ok(id) => {
                matched.entry(id).or_default().insert(role, binding);
            }
            Err(ref reason) => {
                let mut row = assignment("", Mapping::from_iter([(role, binding)]));
                row["reason"] = Value::from(reason.as_str());
                pending.push(row)
            }
        }
    }
    Value::Sequence(
        matched
            .into_iter()
            .map(|(id, resources)| assignment(id, resources))
            .chain(pending)
            .collect(),
    )
}

/// Construct an instance assignment row for `student` and its `resources`.
fn assignment(student: &str, resources: Mapping) -> Value {
    Value::Mapping(Mapping::from_iter([
        (Value::from("student_id"), Value::from(student)),
        (Value::from("resources"), Value::Mapping(resources)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Preserve filtered, duplicate, and unclassified files while assigning both roles.
    #[test]
    fn keeps_every_file_and_groups_distinct_roles_per_student() {
        let roster = vec![
            RosterStudent {
                id: "s01".into(),
                name: "Alex Test".into(),
                email: Some("alex@example.test".into()),
                properties: BTreeMap::new(),
            },
            RosterStudent {
                id: "s02".into(),
                name: "Sam Other".into(),
                email: None,
                properties: BTreeMap::new(),
            },
            RosterStudent {
                id: "s03".into(),
                name: "Absent Student".into(),
                email: None,
                properties: BTreeMap::new(),
            },
        ];
        let sources = serde_yaml::from_str("inbox: {extensions: [.ova, .pdf]}\nother: {}").unwrap();
        let deliveries = serde_yaml::from_str("ova: {kind: file}\npdf: {kind: file}").unwrap();
        let files = [
            ("inbox", "s01.ova"),
            ("inbox", "Alex Test.PDF"),
            ("inbox", "s02-a.pdf"),
            ("inbox", "s02-b.pdf"),
            ("inbox", "s02.vdi"),
            ("other", "s02.txt"),
            ("inbox", "anonymous.ova"),
        ]
        .into_iter()
        .map(|(source, name)| IntakeFile {
            source: source.into(),
            locator: format!("file:{name}"),
            name: name.into(),
            reference_error: None,
        })
        .collect::<Vec<_>>();
        let matches = match_files(&files, &sources, &deliveries, &roster, None);
        let rows = assignment_rows(&matches);
        let rows = rows.as_sequence().unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0]["student_id"], "s01");
        assert_eq!(rows[0]["resources"]["pdf"]["name"], "Alex Test.PDF");
        assert_eq!(rows[0]["resources"]["ova"]["name"], "s01.ova");
        assert!(rows[1..].iter().all(|row| row["student_id"] == ""));
        assert_eq!(rows[4]["resources"][""]["name"], "s02.txt");
        assert!(
            matches[2]
                .student
                .as_ref()
                .unwrap_err()
                .contains("multiple")
        );
        assert!(matches[4].student.as_ref().unwrap_err().contains("filter"));
        assert!(
            matches[6]
                .student
                .as_ref()
                .unwrap_err()
                .contains("no student")
        );
    }

    /// Two students with the same normalized name stay ambiguous without an explicit reference.
    #[test]
    fn same_name_students_require_review() {
        let roster = vec![
            RosterStudent {
                id: "s01".into(),
                name: "Alex Example".into(),
                email: None,
                properties: BTreeMap::new(),
            },
            RosterStudent {
                id: "s02".into(),
                name: "Alex Example".into(),
                email: None,
                properties: BTreeMap::new(),
            },
        ];
        let sources = serde_yaml::from_str("inbox: {kind: local}").unwrap();
        let deliveries = serde_yaml::from_str("ova: {kind: file}").unwrap();
        let files = [IntakeFile {
            source: "inbox".into(),
            locator: "file:Alex Example.ova".into(),
            name: "Alex Example.ova".into(),
            reference_error: None,
        }];
        let matched = match_files(&files, &sources, &deliveries, &roster, None);
        assert!(
            matched[0]
                .student
                .as_ref()
                .unwrap_err()
                .contains("ambiguous student match")
        );
    }

    #[test]
    fn csv_drive_references_resolve_supported_file_urls() {
        let file = IntakeFile {
            source: "drive".into(),
            locator: "gdrive:FILE123".into(),
            name: "submission.ova".into(),
            reference_error: None,
        };
        assert!(reference_matches(
            "https://drive.google.com/file/d/FILE123/view?usp=sharing",
            &file
        ));
        assert!(reference_matches(
            "https://drive.google.com/open?id=FILE123",
            &file
        ));
        assert!(!reference_matches(
            "https://attacker.example/file/d/FILE123/view",
            &file
        ));
    }
}
