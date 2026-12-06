//! Purpose: Guesses, stores, and reports student-to-delivery assignments.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
    str::FromStr,
};
use thiserror::Error;

use crate::{
    delivery_run_service::register_delivery,
    project_context::{self, ProjectContext, ProjectContextError},
    students::import_project_students,
    vm_activity,
};

const MINIMUM_MATCH_SCORE: f64 = 0.56;
const AMBIGUOUS_MATCH_MARGIN: f64 = 0.04;

/// A delivery confidently matched to a roster identity during assignment guessing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyDeliveryMatch {
    pub student_id: String,
    pub filename: String,
    /// Stable, provider-qualified locator (for example `file:report.pdf` or `gdrive:ID`).
    pub locator: String,
    /// Optional stable inventory identity retained to disambiguate equal names.
    pub stable_id: Option<String>,
}

/// Add extension-based resource suggestions to a reviewable assignments document.
/// Existing rows and manually named resources are retained. Populated extension
/// properties become lists for every student when any student has multiple files
/// of that type.
pub fn guess_properties(
    matches: &[PropertyDeliveryMatch],
    reviewed: &Value,
) -> Result<Value, String> {
    let rows = reviewed
        .get("assignments")
        .and_then(Value::as_array)
        .ok_or("assignments document must contain an assignments array")?;
    let mut output = rows.clone();
    let mut row_by_student = HashMap::<String, usize>::new();
    let mut list_properties = HashSet::new();
    for (index, row) in output.iter().enumerate() {
        let Some(object) = row.as_object() else {
            return Err(format!("assignment row {} must be an object", index + 1));
        };
        let identities = object
            .get("student_id")
            .and_then(Value::as_str)
            .map(|id| vec![id])
            .or_else(|| {
                object
                    .get("student_external_id")
                    .and_then(Value::as_str)
                    .map(|id| vec![id])
            })
            .or_else(|| {
                object
                    .get("student_ids")
                    .and_then(Value::as_array)
                    .map(|ids| ids.iter().filter_map(Value::as_str).collect())
            })
            .or_else(|| {
                object
                    .get("student_external_ids")
                    .and_then(Value::as_array)
                    .map(|ids| ids.iter().filter_map(Value::as_str).collect())
            })
            .ok_or_else(|| format!("assignment row {} has no student identity", index + 1))?;
        for id in identities {
            if row_by_student.insert(id.to_owned(), index).is_some() {
                return Err(format!(
                    "student {id:?} appears in multiple reviewed assignment rows"
                ));
            }
        }
        if let Some(value) = object.get("resources") {
            let resources = value.as_object().ok_or_else(|| {
                format!(
                    "resources in assignment row {} must be a mapping",
                    index + 1
                )
            })?;
            for key in resources.keys() {
                validate_resource_property(key)?;
            }
            list_properties.extend(
                resources
                    .iter()
                    .filter_map(|(key, value)| value.is_array().then_some(key.clone())),
            );
        }
    }

    let mut grouped = BTreeMap::<(String, String), Vec<(String, String, Option<String>)>>::new();
    for item in matches {
        if item.student_id.trim().is_empty() || item.filename.is_empty() || item.locator.is_empty()
        {
            return Err("matched assignments need a student ID, filename and locator".into());
        }
        let property = Path::new(&item.filename)
            .extension()
            .and_then(|extension| extension.to_str())
            .filter(|extension| !extension.is_empty())
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| "file".into());
        let key = (item.student_id.clone(), property);
        let values = grouped.entry(key).or_default();
        let duplicate =
            values.iter().any(
                |(_, locator, stable_id)| match (&item.stable_id, stable_id) {
                    (Some(new_id), Some(old_id)) => new_id == old_id,
                    _ => locator == &item.locator,
                },
            );
        if !duplicate {
            values.push((
                item.filename.clone(),
                item.locator.clone(),
                item.stable_id.clone(),
            ));
        }
    }
    for values in grouped.values_mut() {
        values.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then(left.1.cmp(&right.1))
                .then(left.2.cmp(&right.2))
        });
    }
    for ((_, property), values) in &grouped {
        if values.len() > 1 {
            list_properties.insert(property.clone());
        }
    }

    let mut additions = BTreeMap::<String, BTreeMap<String, Vec<Value>>>::new();
    for ((student_id, property), values) in grouped {
        let values = values
            .into_iter()
            .map(|(name, locator, stable_id)| {
                let mut value = serde_json::json!({"name": name, "locator": locator});
                if let Some(stable_id) = stable_id {
                    value["stable_id"] = Value::String(stable_id);
                }
                value
            })
            .collect::<Vec<_>>();
        if let Some(index) = row_by_student.get(&student_id).copied() {
            let is_individual = output[index]
                .get("student_id")
                .or_else(|| output[index].get("student_external_id"))
                .and_then(Value::as_str)
                == Some(student_id.as_str());
            if !is_individual {
                continue;
            }
            let Some(row) = output[index].as_object_mut() else {
                unreachable!("reviewed assignment rows were checked above")
            };
            let resources = row
                .entry("resources")
                .or_insert_with(|| Value::Object(Default::default()));
            let Some(resources) = resources.as_object_mut() else {
                return Err(format!(
                    "resources for student {student_id:?} must be a mapping"
                ));
            };
            if let Some(existing) = resources.get_mut(&property) {
                if list_properties.contains(&property) && !existing.is_array() {
                    *existing = Value::Array(vec![existing.clone()]);
                }
                continue;
            }
            resources.insert(
                property.clone(),
                if list_properties.contains(&property) {
                    Value::Array(values)
                } else {
                    values.into_iter().next().unwrap_or(Value::Null)
                },
            );
            continue;
        }
        additions
            .entry(student_id)
            .or_default()
            .insert(property, values);
    }

    let mut students = additions.into_iter().collect::<Vec<_>>();
    students.sort_by(|left, right| left.0.cmp(&right.0));
    for (student_id, resources) in students {
        let mut properties = serde_json::Map::new();
        for (key, mut values) in resources {
            let value = if list_properties.contains(&key) {
                Value::Array(std::mem::take(&mut values))
            } else {
                values.into_iter().next().unwrap_or(Value::Null)
            };
            properties.insert(key, value);
        }
        output.push(serde_json::json!({"student_id": student_id, "resources": properties}));
    }
    for row in &mut output {
        let Some(resources) = row.get_mut("resources").and_then(Value::as_object_mut) else {
            continue;
        };
        for property in &list_properties {
            if let Some(value) = resources.get_mut(property)
                && !value.is_array()
            {
                *value = Value::Array(vec![value.clone()]);
            }
        }
    }
    let mut result = reviewed.clone();
    result["assignments"] = Value::Array(output);
    Ok(result)
}

fn validate_resource_property(key: &str) -> Result<(), String> {
    if key.trim().is_empty()
        || key.len() > 128
        || key.chars().any(char::is_control)
        || matches!(
            key,
            "student_id"
                | "external_id"
                | "name"
                | "surname"
                | "email"
                | "group"
                | "center"
                | "birth_date"
        )
    {
        return Err(format!(
            "resource property name {key:?} is invalid or reserved"
        ));
    }
    Ok(())
}

#[derive(Debug, Error)]
pub enum AssignmentError {
    #[error("invalid assignment data: {0}")]
    Invalid(String),
    #[error("assignment storage error: {0}")]
    Storage(#[from] sqlx::Error),
    #[error(transparent)]
    Project(#[from] ProjectContextError),
}

#[derive(Debug, Deserialize)]
pub struct ImportAssignmentsRequest {
    #[serde(default)]
    pub project_path: Option<String>,
    #[serde(default)]
    pub assignments: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct AssignmentFile {
    assignments: Vec<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StudentAssignment {
    pub student_id: i64,
    pub student_name: String,
    pub student_surname: Option<String>,
    pub student_email: String,
    pub student_external_id: Option<String>,
    pub delivery_id: Option<String>,
    pub delivery_filename: Option<String>,
    pub assignment_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_score: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeliveryAssignmentSummary {
    pub delivery_id: String,
    pub filename: String,
    pub assignment_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct AssignmentsResponse {
    pub project_id: String,
    pub project_name: String,
    pub project_path: String,
    pub assignments: Vec<StudentAssignment>,
    pub unassigned_deliverables: Vec<DeliveryAssignmentSummary>,
    /// Named, extension-based proposal saved alongside legacy assignment rows.
    #[serde(default)]
    pub resource_assignments: Vec<Value>,
    /// Human-readable review diagnostics from the latest guess operation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guess_warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AssignmentRecordError {
    /// One-based index in the submitted assignments array. Missing project rows have no index.
    pub record_index: Option<usize>,
    pub student_external_id: Option<String>,
    pub error: String,
    pub correction: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AssignmentImportResponse {
    #[serde(flatten)]
    pub assignments: AssignmentsResponse,
    pub imported_records: usize,
    pub errors: Vec<AssignmentRecordError>,
}

#[derive(Clone)]
pub struct AssignmentService {
    pool: SqlitePool,
}

impl AssignmentService {
    pub async fn connect(database_url: &str) -> Result<Self, AssignmentError> {
        if let Some(path) = database_url.strip_prefix("sqlite:") {
            let path = path.split('?').next().unwrap_or(path);
            if path != ":memory:" {
                if let Some(parent) = Path::new(path).parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).map_err(|error| {
                            AssignmentError::Invalid(format!(
                                "cannot create assignment database directory: {error}"
                            ))
                        })?;
                    }
                }
            }
        }
        let options = SqliteConnectOptions::from_str(database_url)
            .map_err(|error| AssignmentError::Invalid(error.to_string()))?
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await?;
        project_context::ensure_schema(&pool).await?;
        Ok(Self { pool })
    }

    /// Recomputes and stores the best non-ambiguous filename match for each student.
    pub async fn guess(
        &self,
        requested_project_path: Option<&str>,
    ) -> Result<AssignmentsResponse, AssignmentError> {
        let project = project_context::resolve(&self.pool, requested_project_path).await?;
        self.refresh_project_inventory(&project).await?;
        let previous_assignments = read_guess_assignment_document(&project);
        let students = sqlx::query_as::<_, StudentMatchRow>(
            "SELECT s.id, ps.name, ps.surname, ps.email, ps.external_id FROM students s JOIN project_students ps ON ps.student_id=s.id WHERE ps.project_id=? ORDER BY s.id",
        )
        .bind(&project.project_id)
        .fetch_all(&self.pool)
        .await?;
        let deliveries = sqlx::query_as::<_, DeliveryRow>(
            "SELECT d.delivery_id, d.original_filename FROM project_deliveries pd JOIN vm_activity_deliveries d ON d.delivery_id=pd.delivery_id WHERE pd.project_id=? ORDER BY d.original_filename, d.delivery_id",
        )
        .bind(&project.project_id)
        .fetch_all(&self.pool)
        .await?;

        let mut suggestions = Vec::new();
        let legacy_ova_deliveries = deliveries
            .iter()
            .filter(|delivery| {
                Path::new(&delivery.original_filename)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("ova"))
            })
            .collect::<Vec<_>>();
        for student in &students {
            if let Some((index, score)) = best_filename_match(
                &student,
                legacy_ova_deliveries
                    .iter()
                    .map(|delivery| delivery.original_filename.as_str()),
            ) {
                suggestions.push((
                    student.id,
                    legacy_ova_deliveries[index].delivery_id.clone(),
                    score,
                ));
            }
        }

        let mut transaction = self.pool.begin().await?;
        sqlx::query("DELETE FROM project_assignments WHERE project_id=?")
            .bind(&project.project_id)
            .execute(&mut *transaction)
            .await?;
        for (student_id, delivery_id, score) in suggestions {
            sqlx::query(
                "INSERT INTO project_assignments(project_id, student_id, delivery_id, match_score) VALUES(?, ?, ?, ?)",
            )
            .bind(&project.project_id)
            .bind(student_id)
            .bind(delivery_id)
            .bind(score)
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;
        self.persist_project_assignment_file(&project).await?;
        let mut property_matches = Vec::new();
        let mut guess_warnings = Vec::new();
        for delivery in &deliveries {
            let mut candidates = students
                .iter()
                .map(|student| {
                    (
                        student,
                        score_student_filename(student, &delivery.original_filename),
                    )
                })
                .filter(|(_, score)| *score >= MINIMUM_MATCH_SCORE)
                .collect::<Vec<_>>();
            candidates.sort_by(|left, right| right.1.total_cmp(&left.1));
            let Some((student, score)) = candidates.first().copied() else {
                continue;
            };
            if candidates
                .get(1)
                .is_some_and(|(_, next)| score - next < AMBIGUOUS_MATCH_MARGIN)
            {
                guess_warnings.push(format!(
                    "delivery {:?} has an ambiguous student match and was not assigned",
                    delivery.original_filename
                ));
                continue;
            }
            let student_id = student
                .external_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
                .unwrap_or(&student.email);
            property_matches.push(PropertyDeliveryMatch {
                student_id: student_id.to_owned(),
                filename: delivery.original_filename.clone(),
                locator: format!("file:{}", delivery.original_filename),
                stable_id: Some(delivery.delivery_id.clone()),
            });
        }
        let base = read_guess_assignment_document(&project);
        let previous_resources = resource_assignment_rows(&previous_assignments);
        let reviewed = merge_resource_assignments(&base, &previous_resources)?;
        let proposed =
            guess_properties(&property_matches, &reviewed).map_err(AssignmentError::Invalid)?;
        self.persist_resource_document(&project, &proposed).await?;
        let mut response = self.inventory_response(project).await?;
        response.resource_assignments = resource_assignment_rows(&proposed);
        response.guess_warnings = guess_warnings;
        Ok(response)
    }

    /// Returns one row per student and the deliveries not assigned to anyone.
    pub async fn get(
        &self,
        requested_project_path: Option<&str>,
    ) -> Result<AssignmentsResponse, AssignmentError> {
        let project = project_context::resolve(&self.pool, requested_project_path).await?;
        self.refresh_project_inventory(&project).await?;
        self.inventory_response(project).await
    }

    async fn inventory_response(
        &self,
        project: ProjectContext,
    ) -> Result<AssignmentsResponse, AssignmentError> {
        let rows = sqlx::query_as::<_, AssignmentViewRow>(
            r#"SELECT s.id, ps.name, ps.surname, ps.email, ps.external_id,
                      a.delivery_id, d.original_filename,
                      COALESCE((SELECT COUNT(*) FROM project_assignments counts
                                WHERE counts.project_id = ps.project_id
                                  AND counts.delivery_id = a.delivery_id), 0) AS assignment_count,
                      a.match_score
               FROM students s
               JOIN project_students ps ON ps.student_id = s.id
               LEFT JOIN project_assignments a ON a.student_id = s.id AND a.project_id=ps.project_id
                    AND EXISTS (
                        SELECT 1 FROM project_deliveries pd
                        WHERE pd.delivery_id=a.delivery_id AND pd.project_id=ps.project_id
                    )
               LEFT JOIN vm_activity_deliveries d ON d.delivery_id = a.delivery_id
               WHERE ps.project_id=?
               ORDER BY s.id"#,
        )
        .bind(&project.project_id)
        .fetch_all(&self.pool)
        .await?;
        let assignments = rows
            .into_iter()
            .map(|row| StudentAssignment {
                student_id: row.id,
                student_name: row.name,
                student_surname: row.surname,
                student_email: row.email,
                student_external_id: row.external_id,
                delivery_id: row.delivery_id,
                delivery_filename: row.original_filename,
                assignment_count: row.assignment_count.max(0) as usize,
                match_score: row.match_score,
            })
            .collect();
        let unassigned_deliverables = sqlx::query_as::<_, UnassignedDeliveryRow>(
            r#"SELECT d.delivery_id, d.original_filename,
                      (SELECT COUNT(*) FROM project_assignments a
                       WHERE a.project_id=? AND a.delivery_id = d.delivery_id) AS assignment_count
               FROM project_deliveries pd
               JOIN vm_activity_deliveries d ON d.delivery_id=pd.delivery_id
               WHERE pd.project_id=?
               AND NOT EXISTS (
                   SELECT 1 FROM project_assignments a WHERE a.project_id=? AND a.delivery_id = d.delivery_id
               )
               GROUP BY d.delivery_id, d.original_filename
               ORDER BY d.original_filename, d.delivery_id"#,
        )
        .bind(&project.project_id)
        .bind(&project.project_id)
        .bind(&project.project_id)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|row| DeliveryAssignmentSummary {
            delivery_id: row.delivery_id,
            filename: row.original_filename,
            assignment_count: row.assignment_count.max(0) as usize,
        })
        .collect();
        Ok(AssignmentsResponse {
            project_id: project.project_id.clone(),
            project_name: project.project_name.clone(),
            project_path: project.project_path.clone(),
            assignments,
            unassigned_deliverables,
            resource_assignments: resource_assignment_rows(
                &self.read_resource_document(&project).await?,
            ),
            guess_warnings: Vec::new(),
        })
    }

    /// Replaces this project's saved assignments using external IDs and delivery filenames.
    pub async fn import(
        &self,
        request: ImportAssignmentsRequest,
    ) -> Result<AssignmentImportResponse, AssignmentError> {
        let project = project_context::resolve(&self.pool, request.project_path.as_deref()).await?;
        self.refresh_project_inventory(&project).await?;
        validate_imported_resources(&self.pool, &project.project_id, &request.assignments).await?;
        let expanded_assignments = expand_assignment_groups(&request.assignments)?;
        let resolved =
            resolve_project_assignments(&self.pool, &project.project_id, &expanded_assignments)
                .await?;
        persist_project_assignments(&self.pool, &project.project_id, &resolved.rows).await?;
        self.persist_project_assignment_file(&project).await?;
        let current = if Path::new(&project.project_path).is_dir() {
            read_assignment_document_from_project(&project).map_err(AssignmentError::Invalid)?
        } else {
            serde_json::json!({"schema_version":"thot.dev/v2","assignments":[]})
        };
        let merged_resource_document = merge_resource_assignments(&current, &request.assignments)?;
        self.persist_resource_document(&project, &merged_resource_document)
            .await?;
        let mut assignments = self.inventory_response(project).await?;
        assignments.resource_assignments = resource_assignment_rows(&merged_resource_document);
        Ok(AssignmentImportResponse {
            assignments,
            imported_records: resolved.imported_records,
            errors: resolved.errors,
        })
    }

    async fn read_resource_document(
        &self,
        project: &ProjectContext,
    ) -> Result<Value, AssignmentError> {
        if Path::new(&project.project_path).is_dir() {
            return read_assignment_document_from_project(project)
                .map_err(AssignmentError::Invalid);
        }
        let saved = sqlx::query_scalar::<_, String>(
            "SELECT assignments_json FROM project_assignment_resources WHERE project_id=?",
        )
        .bind(&project.project_id)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(saved) = saved {
            return serde_json::from_str(&saved).map_err(|error| {
                AssignmentError::Invalid(format!("saved resource assignments are invalid: {error}"))
            });
        }
        read_assignment_document_from_project(project).map_err(AssignmentError::Invalid)
    }

    async fn persist_resource_document(
        &self,
        project: &ProjectContext,
        document: &Value,
    ) -> Result<(), AssignmentError> {
        let serialized = serde_json::to_string(document)
            .map_err(|error| AssignmentError::Invalid(error.to_string()))?;
        sqlx::query("INSERT INTO project_assignment_resources(project_id, assignments_json, updated_at) VALUES(?, ?, CURRENT_TIMESTAMP) ON CONFLICT(project_id) DO UPDATE SET assignments_json=excluded.assignments_json, updated_at=CURRENT_TIMESTAMP")
            .bind(&project.project_id)
            .bind(serialized)
            .execute(&self.pool)
            .await?;
        persist_assignment_document_to_project(project, document)
    }

    async fn persist_project_assignment_file(
        &self,
        project: &ProjectContext,
    ) -> Result<(), AssignmentError> {
        let root = Path::new(&project.project_path);
        if !root.is_dir() {
            return Ok(());
        }
        let yaml_path = root.join("assignments.yaml");
        let json_path = root.join("assignments.json");
        let yaml_exists = regular_file_exists(&yaml_path).map_err(AssignmentError::Invalid)?;
        let json_exists = regular_file_exists(&json_path).map_err(AssignmentError::Invalid)?;
        if yaml_exists && json_exists {
            return Err(AssignmentError::Invalid(
                "project contains both assignments.yaml and assignments.json".into(),
            ));
        }
        let rows = sqlx::query_as::<_, (String, Option<String>, Option<String>)>(
            "SELECT ps.external_id, a.delivery_id, d.original_filename FROM project_students ps LEFT JOIN project_assignments a ON a.project_id=ps.project_id AND a.student_id=ps.student_id LEFT JOIN vm_activity_deliveries d ON d.delivery_id=a.delivery_id WHERE ps.project_id=? ORDER BY ps.external_id",
        ).bind(&project.project_id).fetch_all(&self.pool).await?;
        let assignments = rows.into_iter().map(|(student_external_id, submission_id, delivery_filename)| serde_json::json!({"student_external_id":student_external_id,"submission_id":submission_id,"delivery_filename":delivery_filename})).collect::<Vec<_>>();
        let value = serde_json::json!({"assignments": assignments});
        let path = if json_exists { json_path } else { yaml_path };
        let bytes = if path.extension().and_then(|extension| extension.to_str()) == Some("json") {
            serde_json::to_vec_pretty(&value)
                .map_err(|error| AssignmentError::Invalid(error.to_string()))?
        } else {
            serde_yaml::to_string(&value)
                .map_err(|error| AssignmentError::Invalid(error.to_string()))?
                .into_bytes()
        };
        let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
        fs::write(&temporary, bytes).map_err(|error| {
            AssignmentError::Invalid(format!("cannot write project assignment file: {error}"))
        })?;
        fs::rename(&temporary, &path).map_err(|error| {
            AssignmentError::Invalid(format!("cannot replace project assignment file: {error}"))
        })?;
        Ok(())
    }

    async fn refresh_project_inventory(
        &self,
        project: &ProjectContext,
    ) -> Result<(), AssignmentError> {
        let staging = std::env::temp_dir().join(format!(
            "thot-assignment-index-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let result = self.refresh_project_inventory_at(project, &staging).await;
        let _ = std::fs::remove_dir_all(&staging);
        result
    }

    async fn refresh_project_inventory_at(
        &self,
        project: &ProjectContext,
        staging: &Path,
    ) -> Result<(), AssignmentError> {
        let snapshot = vm_activity::load_project(Path::new(&project.project_path), staging)
            .await
            .map_err(AssignmentError::Invalid)?;
        if let Some((students, malformed)) =
            crate::student_csv::load_project_students(&snapshot.extracted_root)
                .map_err(AssignmentError::Invalid)?
        {
            let (_, _, rejected) =
                import_project_students(&self.pool, &project.project_id, students).await?;
            if !malformed.is_empty() || !rejected.is_empty() {
                tracing::warn!(project_id = %project.project_id, malformed_rows = malformed.len(), rejected_rows = rejected.len(), "some project roster rows were not imported");
            }
        }
        let source = crate::delivery_source::DeliverySource::new(
            &snapshot.configuration,
            &snapshot.archive_parent,
            None,
            u64::MAX,
        )
        .map_err(AssignmentError::Invalid)?;
        let deliveries = source
            .inventory_all()
            .await
            .map_err(AssignmentError::Invalid)?;
        let mut inventory = Vec::with_capacity(deliveries.len());
        for delivery in deliveries {
            let delivery_id = register_delivery(&self.pool, &delivery.input).await?;
            inventory.push((delivery_id, delivery.input.filename));
        }
        replace_project_deliveries(&self.pool, &project.project_id, &inventory).await?;
        Ok(())
    }
}

fn read_assignment_document_from_project(project: &ProjectContext) -> Result<Value, String> {
    let root = Path::new(&project.project_path);
    let assignments = if root.is_dir() {
        load_project_assignments_file(root)?.unwrap_or_default()
    } else {
        let staging = std::env::temp_dir().join(format!(
            "thot-assignment-read-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let assignments = crate::project_archive::extract_project_archive(root, &staging)
            .and_then(|extracted| load_project_assignments_file(&extracted))
            .map(|assignments| assignments.unwrap_or_default());
        let _ = fs::remove_dir_all(staging);
        assignments?
    };
    Ok(serde_json::json!({"schema_version":"thot.dev/v2","assignments":assignments}))
}

/// Guessing starts from the roster and delivery inventory, so an absent or
/// malformed assignment file is equivalent to an empty review document.
fn read_guess_assignment_document(project: &ProjectContext) -> Value {
    read_assignment_document_from_project(project)
        .unwrap_or_else(|_| serde_json::json!({"schema_version":"thot.dev/v2","assignments":[]}))
}

fn persist_assignment_document_to_project(
    project: &ProjectContext,
    document: &Value,
) -> Result<(), AssignmentError> {
    let root = Path::new(&project.project_path);
    if !root.is_dir() {
        return Ok(());
    }
    let yaml_path = root.join("assignments.yaml");
    let json_path = root.join("assignments.json");
    let yaml_exists = regular_file_exists(&yaml_path).map_err(AssignmentError::Invalid)?;
    let json_exists = regular_file_exists(&json_path).map_err(AssignmentError::Invalid)?;
    if yaml_exists && json_exists {
        return Err(AssignmentError::Invalid(
            "project contains both assignments.yaml and assignments.json".into(),
        ));
    }
    let path = if json_exists { json_path } else { yaml_path };
    let bytes = if path.extension().and_then(|extension| extension.to_str()) == Some("json") {
        serde_json::to_vec_pretty(document)
            .map_err(|error| AssignmentError::Invalid(error.to_string()))?
    } else {
        serde_yaml::to_string(document)
            .map_err(|error| AssignmentError::Invalid(error.to_string()))?
            .into_bytes()
    };
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&temporary, bytes).map_err(|error| {
        AssignmentError::Invalid(format!("cannot write project assignment file: {error}"))
    })?;
    fs::rename(&temporary, &path).map_err(|error| {
        AssignmentError::Invalid(format!("cannot replace project assignment file: {error}"))
    })?;
    Ok(())
}

fn resource_assignment_rows(document: &Value) -> Vec<Value> {
    document
        .get("assignments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row.get("resources").is_some())
        .cloned()
        .collect()
}

fn merge_resource_assignments(
    document: &Value,
    imported: &[Value],
) -> Result<Value, AssignmentError> {
    let rows = document
        .get("assignments")
        .and_then(Value::as_array)
        .ok_or_else(|| AssignmentError::Invalid("assignments must be an array".into()))?;
    let mut merged_rows = rows.clone();
    for (record_index, source) in imported.iter().enumerate() {
        let Some(raw_resources) = source.get("resources") else {
            continue;
        };
        let resources = raw_resources.as_object().ok_or_else(|| {
            AssignmentError::Invalid(format!(
                "resources in assignment record {} must be a mapping",
                record_index + 1
            ))
        })?;
        let group = source.get("student_external_ids").and_then(Value::as_array);
        let identity = source
            .get("student_external_id")
            .or_else(|| source.get("student_id"))
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty());
        if identity.is_none() && group.is_none_or(Vec::is_empty) {
            return Err(AssignmentError::Invalid(format!(
                "assignment record {} with resources needs student_external_id or student_external_ids",
                record_index + 1
            )));
        }
        if let Some(group) = group {
            let group_ids = group
                .iter()
                .filter_map(Value::as_str)
                .collect::<HashSet<_>>();
            if group_ids.len() != group.len() || group_ids.iter().any(|id| id.trim().is_empty()) {
                return Err(AssignmentError::Invalid(format!(
                    "student_external_ids in assignment record {} must contain unique nonempty strings",
                    record_index + 1
                )));
            }
            merged_rows.retain(|row| {
                row.get("student_external_id")
                    .and_then(Value::as_str)
                    .is_none_or(|id| !group_ids.contains(id))
            });
        }
        let row = merged_rows.iter_mut().find(|row| {
            if let Some(identity) = identity {
                row.get("student_external_id")
                    .or_else(|| row.get("student_id"))
                    .and_then(Value::as_str)
                    == Some(identity)
            } else {
                row.get("student_external_ids") == Some(&Value::Array(group.unwrap().clone()))
            }
        });
        let row = match row {
            Some(row) => row,
            None => {
                let new_row = if let Some(identity) = identity {
                    serde_json::json!({"student_external_id": identity})
                } else {
                    source.clone()
                };
                merged_rows.push(new_row);
                merged_rows.last_mut().expect("row was just appended")
            }
        };
        let row = row
            .as_object_mut()
            .ok_or_else(|| AssignmentError::Invalid("assignment rows must be objects".into()))?;
        let target = row
            .entry("resources")
            .or_insert_with(|| Value::Object(Default::default()))
            .as_object_mut()
            .ok_or_else(|| AssignmentError::Invalid("resources must be a mapping".into()))?;
        for (key, value) in resources {
            validate_resource_property(key).map_err(AssignmentError::Invalid)?;
            if !valid_resource_value(value) {
                return Err(AssignmentError::Invalid(format!(
                    "resource {key:?} in assignment record {} is invalid",
                    record_index + 1
                )));
            }
            target.insert(key.clone(), value.clone());
        }
    }
    let mut result = document.clone();
    result["assignments"] = Value::Array(merged_rows);
    Ok(result)
}

fn expand_assignment_groups(assignments: &[Value]) -> Result<Vec<Value>, AssignmentError> {
    let mut expanded = Vec::new();
    for (index, assignment) in assignments.iter().enumerate() {
        let Some(members) = assignment.get("student_external_ids") else {
            expanded.push(assignment.clone());
            continue;
        };
        let members = members
            .as_array()
            .filter(|members| !members.is_empty())
            .ok_or_else(|| {
                AssignmentError::Invalid(format!(
                    "student_external_ids in assignment record {} must be a nonempty array",
                    index + 1
                ))
            })?;
        for member in members {
            let member = member.as_str().filter(|member| !member.trim().is_empty()).ok_or_else(|| {
                AssignmentError::Invalid(format!(
                    "student_external_ids in assignment record {} must contain nonempty strings",
                    index + 1
                ))
            })?;
            let mut row = assignment.as_object().cloned().ok_or_else(|| {
                AssignmentError::Invalid(format!(
                    "assignment record {} must be an object",
                    index + 1
                ))
            })?;
            row.remove("student_external_ids");
            row.insert(
                "student_external_id".into(),
                Value::String(member.to_owned()),
            );
            expanded.push(Value::Object(row));
        }
    }
    Ok(expanded)
}

fn valid_resource_value(value: &Value) -> bool {
    match value {
        Value::String(value) => !value.trim().is_empty(),
        Value::Array(values) => !values.is_empty() && values.iter().all(valid_resource_value),
        Value::Object(object) => object
            .get("locator")
            .or_else(|| object.get("name"))
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty()),
        _ => false,
    }
}

async fn validate_imported_resources(
    pool: &SqlitePool,
    project_id: &str,
    assignments: &[Value],
) -> Result<(), AssignmentError> {
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT d.delivery_id, d.original_filename FROM project_deliveries pd JOIN vm_activity_deliveries d ON d.delivery_id=pd.delivery_id WHERE pd.project_id=?",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let by_id = rows
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect::<HashMap<_, _>>();
    let mut by_name = HashMap::<&str, Vec<&str>>::new();
    for (id, name) in &rows {
        by_name.entry(name).or_default().push(id);
    }
    for (record_index, assignment) in assignments.iter().enumerate() {
        let Some(resources) = assignment.get("resources") else {
            continue;
        };
        let resources = resources.as_object().ok_or_else(|| {
            AssignmentError::Invalid(format!(
                "resources in assignment record {} must be a mapping",
                record_index + 1
            ))
        })?;
        for (key, value) in resources {
            validate_resource_property(key).map_err(AssignmentError::Invalid)?;
            if !valid_resource_value(value) {
                return Err(AssignmentError::Invalid(format!(
                    "resource {key:?} in assignment record {} is invalid",
                    record_index + 1
                )));
            }
            validate_resource_selector(value, &by_id, &by_name).map_err(|error| {
                AssignmentError::Invalid(format!(
                    "resource {key:?} in assignment record {}: {error}",
                    record_index + 1
                ))
            })?;
        }
    }
    Ok(())
}

fn validate_resource_selector(
    value: &Value,
    by_id: &HashMap<&str, &str>,
    by_name: &HashMap<&str, Vec<&str>>,
) -> Result<(), String> {
    if let Some(values) = value.as_array() {
        for value in values {
            validate_resource_selector(value, by_id, by_name)?;
        }
        return Ok(());
    }
    if let Some(value) = value.as_str() {
        let filename = value.strip_prefix("file:").unwrap_or(value);
        let Some(ids) = by_name.get(filename) else {
            return Err(format!(
                "file selector {filename:?} is absent from the delivery inventory"
            ));
        };
        if ids.len() != 1 {
            return Err(format!(
                "file selector {filename:?} is ambiguous; use an inventory item with stable_id"
            ));
        }
        return Ok(());
    }
    let object = value
        .as_object()
        .ok_or("selector must be a filename string, selector object, or list")?;
    let name = object.get("name").and_then(Value::as_str);
    if let Some(stable_id) = object.get("stable_id").and_then(Value::as_str) {
        let Some(indexed_name) = by_id.get(stable_id) else {
            return Err(format!(
                "stable_id {stable_id:?} is absent from the delivery inventory"
            ));
        };
        if name.is_some_and(|name| name != *indexed_name) {
            return Err(format!(
                "stable_id {stable_id:?} does not match the supplied name"
            ));
        }
        if object
            .get("locator")
            .and_then(Value::as_str)
            .is_some_and(|locator| !locator.starts_with("file:"))
        {
            return Err("daemon inventory selectors must use the indexed file locator".into());
        }
        return Ok(());
    }
    let locator = object
        .get("locator")
        .and_then(Value::as_str)
        .ok_or("selector object needs a locator or stable_id")?;
    let filename = locator.strip_prefix("file:").unwrap_or(locator);
    if name.is_some_and(|name| name != filename) {
        return Err("resource name and file locator do not match".into());
    }
    let Some(ids) = by_name.get(filename) else {
        return Err(format!(
            "file selector {filename:?} is absent from the delivery inventory"
        ));
    };
    if ids.len() != 1 {
        return Err(format!(
            "file selector {filename:?} is ambiguous; use an inventory item with stable_id"
        ));
    }
    Ok(())
}

/// Read the optional project-root assignment file, rejecting ambiguous dual formats.
pub(crate) fn load_project_assignments_file(
    project_root: &Path,
) -> Result<Option<Vec<Value>>, String> {
    let yaml_path = project_root.join("assignments.yaml");
    let json_path = project_root.join("assignments.json");
    let yaml_exists = regular_file_exists(&yaml_path)?;
    let json_exists = regular_file_exists(&json_path)?;
    if yaml_exists && json_exists {
        return Err("project contains both assignments.yaml and assignments.json".into());
    }
    let path = if yaml_exists {
        yaml_path
    } else if json_exists {
        json_path
    } else {
        return Ok(None);
    };
    let bytes = fs::read(&path).map_err(|error| {
        format!(
            "cannot read project assignment file {}: {error}",
            path.display()
        )
    })?;
    let file: AssignmentFile = if path.extension().and_then(|value| value.to_str()) == Some("json")
    {
        serde_json::from_slice(&bytes).map_err(|error| {
            format!(
                "invalid project assignment file {}: {error}",
                path.display()
            )
        })?
    } else {
        serde_yaml::from_slice(&bytes).map_err(|error| {
            format!(
                "invalid project assignment file {}: {error}",
                path.display()
            )
        })?
    };
    Ok(Some(file.assignments))
}

fn regular_file_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => Err(format!(
            "project assignment file {} must be a regular non-symlink file",
            path.display()
        )),
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!(
            "cannot inspect project assignment file {}: {error}",
            path.display()
        )),
    }
}

/// Atomically replace project assignments after resolving identities against current project data.
pub(crate) async fn replace_project_assignments(
    pool: &SqlitePool,
    project_id: &str,
    assignments: &[Value],
) -> Result<(), AssignmentError> {
    let expanded = expand_assignment_groups(assignments)?;
    let resolved = resolve_project_assignments(pool, project_id, &expanded).await?;
    if !resolved.errors.is_empty() {
        let details = resolved
            .errors
            .iter()
            .map(|error| {
                let record = error
                    .record_index
                    .map(|index| format!("record {index}: "))
                    .unwrap_or_default();
                format!("{record}{}; correction: {}", error.error, error.correction)
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Err(AssignmentError::Invalid(format!(
            "assignment file has {} error(s): {details}",
            resolved.errors.len()
        )));
    }
    persist_project_assignments(pool, project_id, &resolved.rows).await
}

struct ResolvedAssignmentImport {
    rows: Vec<(i64, Option<String>)>,
    imported_records: usize,
    errors: Vec<AssignmentRecordError>,
}

async fn resolve_project_assignments(
    pool: &SqlitePool,
    project_id: &str,
    assignments: &[Value],
) -> Result<ResolvedAssignmentImport, AssignmentError> {
    let student_rows = sqlx::query_as::<_, (i64, String)>(
        "SELECT student_id, external_id FROM project_students WHERE project_id=?",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let mut student_ids_by_external_id = HashMap::<String, Vec<i64>>::new();
    for (student_id, external_id) in &student_rows {
        student_ids_by_external_id
            .entry(external_id.trim().to_owned())
            .or_default()
            .push(*student_id);
    }

    let delivery_rows = sqlx::query_as::<_, (String, String)>(
        "SELECT d.delivery_id, d.original_filename FROM project_deliveries pd JOIN vm_activity_deliveries d ON d.delivery_id=pd.delivery_id WHERE pd.project_id=?",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let mut delivery_ids_by_filename = HashMap::<String, Vec<String>>::new();
    let mut project_submission_ids = HashSet::<String>::new();
    for (delivery_id, filename) in delivery_rows {
        project_submission_ids.insert(delivery_id.clone());
        delivery_ids_by_filename
            .entry(filename)
            .or_default()
            .push(delivery_id);
    }

    let mut seen_students = HashSet::new();
    let mut resolved = Vec::with_capacity(assignments.len());
    let mut errors = Vec::new();
    for (index, assignment) in assignments.iter().enumerate() {
        let Some(object) = assignment.as_object() else {
            errors.push(AssignmentRecordError {
                record_index: Some(index + 1),
                student_external_id: None,
                error: "assignment record must be an object".into(),
                correction:
                    "use a mapping with `student_external_id` and `delivery_filename` fields."
                        .into(),
            });
            continue;
        };
        let external_id = match object.get("student_external_id") {
            Some(Value::String(value)) if !value.trim().is_empty() => value.trim(),
            Some(Value::String(_)) | None | Some(Value::Null) => {
                errors.push(AssignmentRecordError {
                    record_index: Some(index + 1),
                    student_external_id: None,
                    error: "student_external_id is missing or empty".into(),
                    correction: "set it to the student's external ID shown by `thot get students`."
                        .into(),
                });
                continue;
            }
            Some(_) => {
                errors.push(AssignmentRecordError {
                    record_index: Some(index + 1),
                    student_external_id: None,
                    error: "student_external_id must be a string".into(),
                    correction: "quote the student's external ID as a string, as shown by `thot get students`.".into(),
                });
                continue;
            }
        };
        let Some(student_ids) = student_ids_by_external_id.get(external_id) else {
            errors.push(AssignmentRecordError {
                record_index: Some(index + 1),
                student_external_id: Some(external_id.to_owned()),
                error: format!(
                    "student_external_id {external_id:?} does not exist in this project"
                ),
                correction: "copy the exact external ID from `thot get students` for this project."
                    .into(),
            });
            continue;
        };
        if student_ids.len() != 1 {
            errors.push(AssignmentRecordError {
                record_index: Some(index + 1),
                student_external_id: Some(external_id.to_owned()),
                error: format!("student_external_id {external_id:?} is not unique in this project"),
                correction:
                    "make external IDs unique in the project student roster, then import again."
                        .into(),
            });
            continue;
        }
        let student_id = student_ids[0];
        if !seen_students.insert(student_id) {
            errors.push(AssignmentRecordError {
                record_index: Some(index + 1),
                student_external_id: Some(external_id.to_owned()),
                error: format!("student_external_id {external_id:?} appears more than once"),
                correction: "keep exactly one assignment row for each student external ID.".into(),
            });
            continue;
        }

        let delivery_id = match object.get("submission_id") {
            Some(Value::String(submission_id)) if !submission_id.trim().is_empty() => {
                if project_submission_ids.contains(submission_id) {
                    Some(submission_id.clone())
                } else {
                    errors.push(AssignmentRecordError {
                        record_index: Some(index + 1),
                        student_external_id: Some(external_id.to_owned()),
                        error: format!(
                            "submission_id {submission_id:?} does not exist in this project"
                        ),
                        correction:
                            "use a stable submission ID from this project's delivery inventory."
                                .into(),
                    });
                    continue;
                }
            }
            Some(Value::String(_))
            | Some(Value::Bool(_))
            | Some(Value::Number(_))
            | Some(Value::Array(_))
            | Some(Value::Object(_)) => {
                errors.push(AssignmentRecordError {
                    record_index: Some(index + 1),
                    student_external_id: Some(external_id.to_owned()),
                    error: "submission_id must be a non-empty string".into(),
                    correction:
                        "use a stable submission ID from this project's delivery inventory.".into(),
                });
                continue;
            }
            None | Some(Value::Null) => {
                let delivery_filename = match object.get("delivery_filename") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(filename)) => Some(filename.as_str()),
                    Some(_) => {
                        errors.push(AssignmentRecordError {
                            record_index: Some(index + 1), student_external_id: Some(external_id.to_owned()),
                            error: "delivery_filename must be a string or null".into(),
                            correction: "use an exact filename from `thot assignments get`, or set it to null.".into(),
                        });
                        continue;
                    }
                };
                match delivery_filename {
                    None => None,
                    Some(filename) if filename.trim().is_empty() => {
                        errors.push(AssignmentRecordError {
                            record_index: Some(index + 1), student_external_id: Some(external_id.to_owned()),
                            error: "delivery_filename is empty".into(),
                            correction: "use an exact filename from `thot assignments get`, or set it to null.".into(),
                        });
                        continue;
                    }
                    Some(filename) => {
                        let Some(delivery_ids) = delivery_ids_by_filename.get(filename) else {
                            errors.push(AssignmentRecordError {
                                record_index: Some(index + 1), student_external_id: Some(external_id.to_owned()),
                                error: format!("delivery_filename {filename:?} does not exist in this project"),
                                correction: "copy an exact delivery filename from `thot assignments get`, or use null.".into(),
                            });
                            continue;
                        };
                        if delivery_ids.len() != 1 {
                            errors.push(AssignmentRecordError {
                                record_index: Some(index + 1), student_external_id: Some(external_id.to_owned()),
                                error: format!("delivery_filename {filename:?} is not unique in this project"),
                                correction: "use a unique delivery filename or stable submission_id.".into(),
                            });
                            continue;
                        }
                        Some(delivery_ids[0].clone())
                    }
                }
            }
        };
        resolved.push((student_id, delivery_id));
    }

    let imported_records = resolved.len();
    Ok(ResolvedAssignmentImport {
        rows: resolved,
        imported_records,
        errors,
    })
}

async fn persist_project_assignments(
    pool: &SqlitePool,
    project_id: &str,
    assignments: &[(i64, Option<String>)],
) -> Result<(), AssignmentError> {
    let mut transaction = pool.begin().await?;
    sqlx::query("DELETE FROM project_assignments WHERE project_id=?")
        .bind(project_id)
        .execute(&mut *transaction)
        .await?;
    for (student_id, delivery_id) in assignments {
        if let Some(delivery_id) = delivery_id {
            sqlx::query(
                "INSERT INTO project_assignments(project_id, student_id, delivery_id, match_score) VALUES(?, ?, ?, NULL)",
            )
            .bind(project_id)
            .bind(student_id)
            .bind(delivery_id)
            .execute(&mut *transaction)
            .await?;
        }
    }
    transaction.commit().await?;
    Ok(())
}

pub(crate) async fn replace_project_deliveries(
    pool: &SqlitePool,
    project_id: &str,
    deliveries: &[(String, String)],
) -> Result<(), sqlx::Error> {
    let current = deliveries
        .iter()
        .map(|(delivery_id, _)| delivery_id.clone())
        .collect::<HashSet<_>>();
    let previous = sqlx::query_scalar::<_, String>(
        "SELECT delivery_id FROM project_deliveries WHERE project_id=?",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    let mut transaction = pool.begin().await?;
    for delivery_id in previous {
        if !current.contains(&delivery_id) {
            sqlx::query("DELETE FROM project_assignments WHERE project_id=? AND delivery_id=?")
                .bind(project_id)
                .bind(&delivery_id)
                .execute(&mut *transaction)
                .await?;
            sqlx::query("DELETE FROM project_deliveries WHERE project_id=? AND delivery_id=?")
                .bind(project_id)
                .bind(delivery_id)
                .execute(&mut *transaction)
                .await?;
        }
    }
    for (delivery_id, _) in deliveries {
        sqlx::query(
            "INSERT OR IGNORE INTO project_deliveries(project_id, delivery_id) VALUES(?, ?)",
        )
        .bind(project_id)
        .bind(delivery_id)
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;
    Ok(())
}

#[derive(Debug, sqlx::FromRow)]
struct StudentMatchRow {
    id: i64,
    name: String,
    surname: Option<String>,
    email: String,
    external_id: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct DeliveryRow {
    delivery_id: String,
    original_filename: String,
}

#[derive(Debug, sqlx::FromRow)]
struct AssignmentViewRow {
    id: i64,
    name: String,
    surname: Option<String>,
    email: String,
    external_id: Option<String>,
    delivery_id: Option<String>,
    original_filename: Option<String>,
    assignment_count: i64,
    match_score: Option<f64>,
}

#[derive(Debug, sqlx::FromRow)]
struct UnassignedDeliveryRow {
    delivery_id: String,
    original_filename: String,
    assignment_count: i64,
}

/// Suggest a unique filename match for a project roster entry.
pub fn guess_filename<'a>(
    external_id: &str,
    name: &str,
    surname: Option<&str>,
    email: &str,
    filenames: impl IntoIterator<Item = &'a str>,
) -> Option<(usize, f64)> {
    let student = StudentMatchRow {
        id: 0,
        name: name.into(),
        surname: surname.map(str::to_owned),
        email: email.into(),
        external_id: Some(external_id.into()),
    };
    best_filename_match(&student, filenames)
}

fn best_filename_match<'a>(
    student: &StudentMatchRow,
    filenames: impl IntoIterator<Item = &'a str>,
) -> Option<(usize, f64)> {
    let mut scores = filenames
        .into_iter()
        .enumerate()
        .map(|(index, filename)| (index, score_student_filename(student, filename)))
        .filter(|(_, score)| *score >= MINIMUM_MATCH_SCORE)
        .collect::<Vec<_>>();
    scores.sort_by(|left, right| right.1.total_cmp(&left.1));
    let best = *scores.first()?;
    if scores
        .get(1)
        .is_some_and(|second| best.1 - second.1 < AMBIGUOUS_MATCH_MARGIN)
    {
        return None;
    }
    Some(best)
}

fn score_student_filename(student: &StudentMatchRow, filename: &str) -> f64 {
    let filename_tokens = filename_tokens(filename);
    if filename_tokens.is_empty() {
        return 0.0;
    }
    let mut candidate_sets = Vec::new();
    let mut full_name = tokens(&format!(
        "{} {}",
        student.name,
        student.surname.as_deref().unwrap_or_default()
    ));
    full_name.dedup();
    if !full_name.is_empty() {
        candidate_sets.push(full_name);
    }
    let given_name = tokens(&student.name);
    if !given_name.is_empty() {
        candidate_sets.push(given_name);
    }
    if let Some(surname) = student.surname.as_deref() {
        let surname = tokens(surname);
        if !surname.is_empty() {
            candidate_sets.push(surname);
        }
    }
    if let Some((username, _)) = student.email.split_once('@') {
        let username = tokens(username);
        if !username.is_empty() {
            candidate_sets.push(username);
        }
    }
    let email = tokens(&student.email);
    if !email.is_empty() {
        candidate_sets.push(email);
    }
    if let Some(external_id) = student.external_id.as_deref() {
        let external_id = tokens(external_id);
        if !external_id.is_empty() {
            candidate_sets.push(external_id);
        }
    }
    let numeric_id = student.id.to_string();
    if numeric_id.len() >= 3 {
        candidate_sets.push(vec![numeric_id]);
    }
    let mut scores = candidate_sets
        .iter()
        .map(|candidate| token_set_similarity(candidate, &filename_tokens))
        .filter(|score| *score > 0.0)
        .collect::<Vec<_>>();
    scores.sort_by(f64::total_cmp);
    let best = scores.last().copied().unwrap_or(0.0);
    let second = scores.iter().rev().nth(1).copied().unwrap_or(0.0);
    // A second pass rewards filenames that independently resemble more than one student field.
    (0.85 * best + 0.15 * second).min(1.0)
}

fn filename_tokens(filename: &str) -> Vec<String> {
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(filename);
    tokens(stem)
}

fn tokens(value: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut token = String::new();
    for character in value.chars().flat_map(char::to_lowercase) {
        if character.is_alphanumeric() {
            token.push(character);
        } else if !token.is_empty() {
            result.push(std::mem::take(&mut token));
        }
    }
    if !token.is_empty() {
        result.push(token);
    }
    result
}

#[cfg(test)]
mod property_guess_tests {
    use super::*;
    use std::io::Write;

    fn matched(student_id: &str, filename: &str, locator: &str) -> PropertyDeliveryMatch {
        PropertyDeliveryMatch {
            student_id: student_id.into(),
            filename: filename.into(),
            locator: locator.into(),
            stable_id: None,
        }
    }

    #[test]
    fn guesses_extension_properties_and_lists_singletons_when_any_student_has_many() {
        let reviewed = serde_json::json!({"schema_version":"thot.dev/v2","assignments":[]});
        let result = guess_properties(
            &[
                matched("s1", "zeta.pdf", "file:zeta.pdf"),
                matched("s1", "appendix.pdf", "file:appendix.pdf"),
                matched("s2", "report.PDF", "gdrive:drive-id"),
                matched("s2", "README", "file:README"),
            ],
            &reviewed,
        )
        .unwrap();
        let rows = result["assignments"].as_array().unwrap();
        let first = rows.iter().find(|row| row["student_id"] == "s1").unwrap();
        let second = rows.iter().find(|row| row["student_id"] == "s2").unwrap();
        assert_eq!(first["resources"]["pdf"].as_array().unwrap().len(), 2);
        assert_eq!(first["resources"]["pdf"][0]["name"], "appendix.pdf");
        assert_eq!(second["resources"]["pdf"].as_array().unwrap().len(), 1);
        assert_eq!(second["resources"]["pdf"][0]["locator"], "gdrive:drive-id");
        assert_eq!(second["resources"]["file"]["name"], "README");
    }

    #[test]
    fn duplicate_display_names_keep_distinct_stable_selectors() {
        let reviewed = serde_json::json!({"assignments":[]});
        let mut first = matched("s1", "report.pdf", "file:report.pdf");
        first.stable_id = Some("delivery-a".into());
        let mut second = matched("s1", "report.pdf", "file:report.pdf");
        second.stable_id = Some("delivery-b".into());
        let result = guess_properties(&[first, second], &reviewed).unwrap();
        let values = result["assignments"][0]["resources"]["pdf"]
            .as_array()
            .unwrap();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0]["stable_id"], "delivery-a");
        assert_eq!(values[1]["stable_id"], "delivery-b");
    }

    #[test]
    fn preserves_manual_names_group_rows_and_reviewed_list_order() {
        let reviewed = serde_json::json!({"assignments":[
            {"student_ids":["s1", "s2"], "resources":{"report":"manual.pdf"}},
            {"student_id":"s3", "resources":{"pdf":[{"name":"second.pdf","locator":"file:second.pdf"},{"name":"first.pdf","locator":"file:first.pdf"}]}}
        ]});
        let result = guess_properties(
            &[
                matched("s1", "guess.pdf", "file:guess.pdf"),
                matched("s3", "new.pdf", "file:new.pdf"),
                matched("s4", "new.pdf", "file:new.pdf"),
            ],
            &reviewed,
        )
        .unwrap();
        let rows = result["assignments"].as_array().unwrap();
        assert_eq!(rows[0]["resources"]["report"], "manual.pdf");
        assert_eq!(rows[1]["resources"]["pdf"][0]["name"], "second.pdf");
        assert_eq!(rows[1]["resources"]["pdf"][1]["name"], "first.pdf");
        let row_s4 = rows.iter().find(|row| row["student_id"] == "s4").unwrap();
        assert_eq!(row_s4["resources"]["pdf"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn assignment_import_merges_named_resources_without_reordering_them() {
        let current = serde_json::json!({"assignments":[
            {"student_external_id":"s1","resources":{"pdf":[{"name":"second.pdf","locator":"file:second.pdf"}]}}
        ]});
        let imported = [serde_json::json!({
            "student_external_id":"s1",
            "resources":{"report":{"name":"final.pdf","locator":"file:final.pdf"}}
        })];
        let merged = merge_resource_assignments(&current, &imported).unwrap();
        assert_eq!(
            merged["assignments"][0]["resources"]["pdf"][0]["name"],
            "second.pdf"
        );
        assert_eq!(
            merged["assignments"][0]["resources"]["report"]["name"],
            "final.pdf"
        );
    }

    #[test]
    fn resource_import_preserves_group_assignment_rows() {
        let current = serde_json::json!({"assignments":[
            {"student_external_id":"s1","submission_id":null,"delivery_filename":null},
            {"student_external_id":"s2","submission_id":null,"delivery_filename":null}
        ]});
        let imported = [serde_json::json!({
            "student_external_ids":["s1", "s2"],
            "resources":{"pdf":[{"name":"report.pdf","locator":"file:report.pdf"}]}
        })];
        let merged = merge_resource_assignments(&current, &imported).unwrap();
        assert_eq!(merged["assignments"].as_array().unwrap().len(), 1);
        assert_eq!(merged["assignments"][0]["student_external_ids"][1], "s2");
        assert_eq!(
            merged["assignments"][0]["resources"]["pdf"][0]["name"],
            "report.pdf"
        );
    }

    #[tokio::test]
    async fn daemon_assignment_guess_import_and_get_round_trip_resources() {
        let root = std::env::temp_dir().join(format!(
            "thot-assignment-properties-{}",
            uuid::Uuid::new_v4()
        ));
        let project = root.join("project");
        let delivery = project.join("delivery");
        std::fs::create_dir_all(&delivery).unwrap();
        std::fs::write(
            project.join("configuration.yaml"),
            "activity_name: Assignment fixture\ndelivery_folder: ./delivery\nconcurrency: 1\ntimeout: 30\ntests:\n  - name: import\n    test: VirtualBox/import_ova\n",
        )
        .unwrap();
        std::fs::write(
            project.join("students.csv"),
            "name,email,id\nAda Example,ada@example.org,ada\nBea Example,bea@example.org,bea\n",
        )
        .unwrap();
        std::fs::write(delivery.join("Ada-Example-appendix.pdf"), b"appendix").unwrap();
        std::fs::write(delivery.join("Ada-Example-report.pdf"), b"report").unwrap();
        std::fs::write(delivery.join("group-report.pdf"), b"group").unwrap();
        std::fs::write(delivery.join("Ada-Example.ova"), b"ova").unwrap();

        let database_url = format!("sqlite:{}", root.join("thot.sqlite3").display());
        let _students = crate::SqliteStudentRepository::connect(&database_url)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE vm_activity_deliveries (delivery_id TEXT PRIMARY KEY, collection_ref TEXT NOT NULL, source_ref TEXT NOT NULL, content_sha256 TEXT NOT NULL, original_filename TEXT NOT NULL, byte_size INTEGER NOT NULL, UNIQUE(collection_ref, source_ref, content_sha256))")
            .execute(_students.pool())
            .await
            .unwrap();
        let service = AssignmentService::connect(&database_url).await.unwrap();
        let guessed = service
            .guess(Some(project.to_str().unwrap()))
            .await
            .unwrap();
        let ada = guessed
            .resource_assignments
            .iter()
            .find(|row| row["student_external_id"] == "ada")
            .unwrap_or_else(|| panic!("expected Ada resources in {guessed:?}"));
        assert_eq!(ada["resources"]["pdf"].as_array().unwrap().len(), 2);
        assert_eq!(
            guessed.assignments[0].delivery_filename.as_deref(),
            Some("Ada-Example.ova")
        );

        let imported = service
            .import(ImportAssignmentsRequest {
                project_path: Some(project.to_string_lossy().into_owned()),
                assignments: vec![serde_json::json!({
                    "student_external_ids":["ada", "bea"],
                    "resources":{"report":[
                        {"name":"group-report.pdf", "locator":"file:group-report.pdf"},
                        {"name":"Ada-Example-report.pdf", "locator":"file:Ada-Example-report.pdf"}
                    ]}
                })],
            })
            .await
            .unwrap();
        assert_eq!(imported.assignments.resource_assignments.len(), 1);
        assert_eq!(
            imported.assignments.resource_assignments[0]["student_external_ids"][1],
            "bea"
        );
        let listed = service.get(Some(project.to_str().unwrap())).await.unwrap();
        assert_eq!(listed.resource_assignments.len(), 1);
        assert_eq!(
            listed.resource_assignments[0]["resources"]["report"]
                .as_array()
                .unwrap()
                .len(),
            2
        );

        let archive_delivery = root.join("delivery");
        std::fs::create_dir_all(&archive_delivery).unwrap();
        for filename in [
            "Ada-Example-appendix.pdf",
            "Ada-Example-report.pdf",
            "group-report.pdf",
            "Ada-Example.ova",
        ] {
            std::fs::copy(delivery.join(filename), archive_delivery.join(filename)).unwrap();
        }
        let archive_path = root.join("archive-project.thot.zip");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&archive_path).unwrap());
        for filename in ["configuration.yaml", "students.csv", "assignments.yaml"] {
            writer
                .start_file(filename, zip::write::FileOptions::default())
                .unwrap();
            writer
                .write_all(&std::fs::read(project.join(filename)).unwrap())
                .unwrap();
        }
        writer.finish().unwrap();

        let archive_context = archive_path.to_string_lossy().into_owned();
        let archived = service.get(Some(&archive_context)).await.unwrap();
        assert_eq!(archived.resource_assignments.len(), 1);
        assert_eq!(
            archived.resource_assignments[0]["student_external_ids"][0],
            "ada"
        );
        let archived_import = service
            .import(ImportAssignmentsRequest {
                project_path: Some(archive_context.clone()),
                assignments: vec![serde_json::json!({
                    "student_external_id":"ada",
                    "resources":{"report":{"name":"Ada-Example-report.pdf","locator":"file:Ada-Example-report.pdf"}}
                })],
            })
            .await
            .unwrap();
        assert_eq!(archived_import.assignments.resource_assignments.len(), 1);
        let archived_after_import = service.get(Some(&archive_context)).await.unwrap();
        assert_eq!(
            archived_after_import.resource_assignments[0]["resources"]["report"]["name"],
            "Ada-Example-report.pdf"
        );

        std::fs::remove_dir_all(root).unwrap();
    }
}

fn token_set_similarity(candidate: &[String], filename: &[String]) -> f64 {
    let eligible = candidate
        .iter()
        .filter(|token| token.chars().count() >= 3)
        .collect::<Vec<_>>();
    if eligible.is_empty() {
        return 0.0;
    }
    let matched = eligible
        .iter()
        .filter(|token| {
            filename
                .iter()
                .any(|filename_token| token_similarity(token, filename_token) >= 0.68)
        })
        .count();
    let coverage = matched as f64 / eligible.len() as f64;
    let precision = matched as f64 / filename.len().max(1) as f64;
    0.7 * coverage + 0.3 * precision
}

fn token_similarity(left: &str, right: &str) -> f64 {
    if left == right {
        return 1.0;
    }
    let shorter = if left.chars().count() <= right.chars().count() {
        left
    } else {
        right
    };
    let longer = if shorter == left { right } else { left };
    if shorter.chars().count() >= 4 && longer.contains(shorter) {
        return 0.9;
    }
    let distance = levenshtein(left, right);
    1.0 - distance as f64 / left.chars().count().max(right.chars().count()) as f64
}

fn levenshtein(left: &str, right: &str) -> usize {
    let right = right.chars().collect::<Vec<_>>();
    let mut previous = (0..=right.len()).collect::<Vec<_>>();
    for (left_index, left_char) in left.chars().enumerate() {
        let mut current = Vec::with_capacity(right.len() + 1);
        current.push(left_index + 1);
        for (right_index, right_char) in right.iter().enumerate() {
            let substitution_cost = usize::from(left_char != *right_char);
            current.push(
                (previous[right_index + 1] + 1)
                    .min(current[right_index] + 1)
                    .min(previous[right_index] + substitution_cost),
            );
        }
        previous = current;
    }
    previous[right.len()]
}
