//! Joins roster fields and reviewed assignment values into one student object.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use thiserror::Error;
use thot_core::StudentInput;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudentContext {
    pub student_id: String,
    pub properties: Map<String, Value>,
    pub origins: BTreeMap<String, PropertyOrigin>,
}

#[derive(Debug, Clone)]
pub struct AssignmentProperty {
    pub value: Value,
    pub location: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum PropertyOrigin {
    Roster { row: Option<u64> },
    Assignment { location: String },
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StudentContextError {
    #[error("student has no external ID or email")]
    MissingIdentity,
    #[error("assignment property {key:?} conflicts with the roster value")]
    ConflictingProperty { key: String },
    #[error("assignment row {0} has a resources field that is not a mapping")]
    InvalidAssignmentRow(usize),
    #[error("assignment property {0:?} is reserved for student identity")]
    ReservedProperty(String),
}

/// Build the queryable student object from canonical roster fields and values
/// supplied by the reviewed assignment file. Assignment conflicts are explicit.
pub fn join_student(
    roster: &StudentInput,
    assignment_properties: &Map<String, Value>,
) -> Result<StudentContext, StudentContextError> {
    let assignments = assignment_properties
        .iter()
        .map(|(key, value)| {
            (
                key.clone(),
                AssignmentProperty {
                    value: value.clone(),
                    location: "assignments".into(),
                },
            )
        })
        .collect();
    join_student_with_properties(roster, &assignments)
}

/// Join the same student context from reviewed assignment rows. Individual and
/// group rows are supported, and assignment locations are retained as origins.
pub fn join_student_from_assignment_rows(
    roster: &StudentInput,
    rows: &[Value],
) -> Result<StudentContext, StudentContextError> {
    join_student_from_assignment_rows_with_delivery(roster, rows, None)
}

/// Add the legacy one-file assignment as the conventional `deliverable` value
/// when the reviewed resource rows do not already declare it.
pub fn join_student_from_assignment_rows_with_delivery(
    roster: &StudentInput,
    rows: &[Value],
    legacy_filename: Option<&str>,
) -> Result<StudentContext, StudentContextError> {
    let identity = roster
        .external_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(roster.email.as_str());
    let mut assignments = BTreeMap::<String, AssignmentProperty>::new();
    let mut has_deliverable = false;
    for (index, row) in rows.iter().enumerate() {
        let matches = ["student_external_id", "student_id"]
            .iter()
            .any(|key| row.get(key).and_then(Value::as_str) == Some(identity))
            || ["student_external_ids", "student_ids"].iter().any(|key| {
                row.get(key)
                    .and_then(Value::as_array)
                    .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(identity)))
            });
        if !matches {
            continue;
        }
        let Some(resources) = row.get("resources") else {
            continue;
        };
        let Some(resources) = resources.as_object() else {
            return Err(StudentContextError::InvalidAssignmentRow(index + 1));
        };
        has_deliverable |= resources.contains_key("deliverable");
        for (key, value) in resources {
            if assignments
                .insert(
                    key.clone(),
                    AssignmentProperty {
                        value: value.clone(),
                        location: format!("assignments row {} resources.{key}", index + 1),
                    },
                )
                .is_some()
            {
                return Err(StudentContextError::ConflictingProperty { key: key.clone() });
            }
        }
    }
    if !has_deliverable && let Some(filename) = legacy_filename {
        assignments.insert(
            "deliverable".into(),
            AssignmentProperty {
                value: serde_json::json!({
                    "name": filename,
                    "locator": format!("file:{filename}")
                }),
                location: "legacy delivery assignment".into(),
            },
        );
    }
    join_student_with_properties(roster, &assignments)
}

fn join_student_with_properties(
    roster: &StudentInput,
    assignment_properties: &BTreeMap<String, AssignmentProperty>,
) -> Result<StudentContext, StudentContextError> {
    let student_id = roster
        .external_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            let email = roster.email.trim();
            (!email.is_empty()).then_some(email)
        })
        .ok_or(StudentContextError::MissingIdentity)?
        .to_owned();

    let mut properties = Map::new();
    let mut origins = BTreeMap::new();
    let mut insert_roster = |key: &str, value: &str| {
        if !value.is_empty() {
            properties.insert(key.to_owned(), Value::String(value.to_owned()));
            origins.insert(
                key.to_owned(),
                PropertyOrigin::Roster {
                    row: roster.source_row,
                },
            );
        }
    };
    insert_roster("student_id", &student_id);
    insert_roster("name", &roster.name);
    insert_roster("email", &roster.email);
    if let Some(value) = roster.surname.as_deref() {
        insert_roster("surname", value);
    }
    if let Some(value) = roster.external_id.as_deref() {
        insert_roster("external_id", value);
    }
    if let Some(value) = roster.group_name.as_deref() {
        insert_roster("group", value);
    }
    if let Some(value) = roster.center.as_deref() {
        insert_roster("center", value);
    }
    if let Some(value) = roster.birth_date.as_deref() {
        insert_roster("birth_date", value);
    }
    for (key, value) in &roster.properties {
        if is_reserved(key) {
            return Err(StudentContextError::ReservedProperty(key.clone()));
        }
        properties.insert(key.clone(), Value::String(value.clone()));
        origins.insert(
            key.clone(),
            PropertyOrigin::Roster {
                row: roster.source_row,
            },
        );
    }
    for (key, assignment) in assignment_properties {
        let value = &assignment.value;
        if is_reserved(key) {
            return Err(StudentContextError::ReservedProperty(key.clone()));
        }
        if properties
            .get(key)
            .is_some_and(|existing| existing != value)
        {
            return Err(StudentContextError::ConflictingProperty { key: key.clone() });
        }
        properties.insert(key.clone(), value.clone());
        origins.insert(
            key.clone(),
            PropertyOrigin::Assignment {
                location: assignment.location.clone(),
            },
        );
    }
    Ok(StudentContext {
        student_id,
        properties,
        origins,
    })
}

fn is_reserved(key: &str) -> bool {
    matches!(
        key,
        "student_id"
            | "name"
            | "surname"
            | "email"
            | "external_id"
            | "group"
            | "center"
            | "birth_date"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roster() -> StudentInput {
        StudentInput {
            source_row: Some(2),
            name: "Ada Example".into(),
            surname: None,
            email: "ada@example.org".into(),
            external_id: Some("00123".into()),
            group_name: None,
            center: None,
            birth_date: None,
            properties: BTreeMap::from([("website_url".into(), "https://example.org".into())]),
        }
    }

    #[test]
    fn joins_properties_and_records_their_sources() {
        let assignments = Map::from_iter([("ova".into(), Value::String("file:lab.ova".into()))]);
        let context = join_student(&roster(), &assignments).unwrap();
        assert_eq!(context.student_id, "00123");
        assert_eq!(context.properties["website_url"], "https://example.org");
        assert_eq!(context.properties["ova"], "file:lab.ova");
        assert_eq!(
            context.origins["website_url"],
            PropertyOrigin::Roster { row: Some(2) }
        );
        assert_eq!(
            context.origins["ova"],
            PropertyOrigin::Assignment {
                location: "assignments".into()
            }
        );
    }

    #[test]
    fn rejects_assignment_overwriting_roster_property() {
        let assignments = Map::from_iter([(
            "website_url".into(),
            Value::String("https://other.example".into()),
        )]);
        assert_eq!(
            join_student(&roster(), &assignments).unwrap_err(),
            StudentContextError::ConflictingProperty {
                key: "website_url".into()
            }
        );
    }

    #[test]
    fn rejects_identity_field_in_assignment_properties() {
        let assignments =
            Map::from_iter([("email".into(), Value::String("other@example.org".into()))]);
        assert_eq!(
            join_student(&roster(), &assignments).unwrap_err(),
            StudentContextError::ReservedProperty("email".into())
        );
    }
}
