//! Translate persisted Thot expedients into the fields used by the report renderers.
//! Author: Codex; created and last edited 2026-12-15.

use std::{collections::BTreeMap, path::Path};

use serde_json::{Value, json};

use crate::{
    grades::StudentArtifact,
    saved::{Run, Student, array, read_stream},
};

impl Run {
    /// Build the grade report rows for this run, using frozen rules and committed scores.
    pub(crate) fn grade_reports(&self) -> Vec<Value> {
        let plan = self.grading_plan();
        self.students.iter().map(|student| {
            let checks = self.check_results(student);
            let tests = self.test_results(student);
            let marks = scored_rows(&plan["marks"], &student.evaluation["marks"]);
            let mut rubric_inputs = checks.clone();
            rubric_inputs.extend(marks);
            let mut rubrics = scored_rows(&plan["rubrics"], &student.evaluation["rubrics"]);
            attach_inputs(&mut rubrics, "checks", "check_results", &rubric_inputs);

            let mut grades = scored_rows(&plan["evaluation"], &student.evaluation["grades"]);
            attach_inputs(&mut grades, "rubrics", "rubric_results", &rubrics);
            let (_, finished_at) = student.timestamps();
            json!({
                "student": {"name": student.name, "external_id": student.student_id, "email": student.email},
                "expedient_id": student.student_id,
                "project_id": self.plan["project_id"],
                "activity_name": self.assessment["name"].as_str().or(self.plan["assessment_name"].as_str()).or(self.plan["project_name"].as_str()),
                "delivery_filename": student.delivery_names(),
                "finished_at": finished_at,
                "test_results": tests,
                "checks": checks,
                "rubrics": rubrics,
                "evaluation": {"results": grades},
                "grading_plan": plan,
            })
        }).collect()
    }

    /// Build a test row per committed or running workflow node for `student`.
    pub(crate) fn test_results(&self, student: &Student) -> Vec<Value> {
        self.columns("tests").into_iter().filter_map(|id| {
            let attempt = student.latest(&id);
            let running = self.status.active() && student.nodes.get(&id).is_some_and(|node|
                node.started_at.is_some() && attempt.is_none_or(|attempt| node.attempt > attempt.number)
            );
            let node = self.node(&id);
            if attempt.is_none() && !running {
                // Other students without a result are shown with an empty cell.
                return student.added_later.then(|| json!({
                    "test_id": id,
                    "test_description": node["description"].as_str().or(node["name"].as_str()),
                    "test_reference": node["operation"],
                    "status": "not_run",
                }));
            }
            Some(json!({
                "test_id": id,
                "test_description": node["description"].as_str().or(node["name"].as_str()),
                "test_reference": node["operation"],
                "status": if running { "running" } else { attempt.unwrap().status() },
                "exit_code": attempt.filter(|_| !running).and_then(|attempt| attempt.exit_code),
                "attempt": attempt.filter(|_| !running).map(|attempt| attempt.number),
                "runner_exit_code": attempt.filter(|_| !running).and_then(|attempt| attempt.runner_exit_code),
                "runner_signal": attempt.filter(|_| !running).and_then(|attempt| attempt.runner_signal),
                "signal": attempt.filter(|_| !running).and_then(|attempt| attempt.signal),
                "reason_code": attempt
                    .filter(|_| !running)
                    .and_then(|attempt| attempt.reason_code())
                    .and_then(|code| serde_json::to_value(code).ok()),
                "process_diagnostic": attempt.filter(|_| !running).and_then(|attempt| attempt.process_diagnostic.as_deref()),
                "output_cut": attempt.filter(|_| !running).map(|attempt| attempt.output_cut()).unwrap_or_default(),
                "duration_ms": attempt.filter(|_| !running).map(|attempt| attempt.duration_ms()),
            }))
        }).collect()
    }

    /// Project check values for `student`, retaining pending and infrastructure states.
    pub(crate) fn check_results(&self, student: &Student) -> Vec<Value> {
        self.columns("checks")
            .into_iter()
            .map(|id| {
                let rule = &self.assessment["checks"][&id];
                let stored = &student.evaluation["checks"][&id];
                let value = stored["value"].as_f64().and_then(|n| match n {
                    0.0 => Some(0),
                    1.0 => Some(1),
                    _ => None,
                });
                json!({
                    "name": id,
                    "description": rule_label(rule, &id),
                    "result": value,
                    "err": infrastructure_error(stored),
                    "reason_code": stored["evidence"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|evidence| evidence["reason_code"] == "student_input_unavailable")
                        .map(|evidence| evidence["reason_code"].clone()),
                })
            })
            .collect()
    }

    /// Copy the frozen rule metadata used by the professor and student PDF calculation guides.
    fn grading_plan(&self) -> Value {
        let tests = array(&self.plan["nodes"])
            .iter()
            .map(|node| {
                json!({
                    "name": node["id"],
                    "description": node["description"].as_str().or(node["name"].as_str()),
                    "test": node["operation"],
                })
            })
            .collect::<Vec<_>>();
        let checks = self
            .columns("checks")
            .into_iter()
            .map(|id| {
                let rule = &self.rules["checks"][&id];
                let authored = &self.assessment["checks"][&id];
                let (operation, parameters) = rule["predicate"]
                    .as_object()
                    .and_then(|predicate| predicate.iter().next())
                    .map_or(("exit_code", &Value::Null), |(operation, params)| {
                        (operation.as_str(), params)
                    });
                json!({
                    "name": id,
                    "description": rule_label(authored, &id),
                            "tests": rule["tests"],
                    "check": operation,
                    "parameters": parameters,
                })
            })
            .collect::<Vec<_>>();
        let marks = self
            .columns("marks")
            .into_iter()
            .map(|id| {
                let rule = &self.rules["marks"][&id];
                json!({
                    "name": id,
                    "description": rule_label(&self.assessment["marks"][&id], &id),
                    "calculation": rule["calculation"],
                    "tests": rule["tests"],
                    "values": rule["values"],
                    "formula": rule["formula"],
                })
            })
            .collect::<Vec<_>>();
        let rubrics = self
            .columns("rubrics")
            .into_iter()
            .map(|id| {
                let rule = &self.rules["rubrics"][&id];
                let criteria = array(&rule["criteria"]);
                json!({
                    "name": id,
                    "description": rule_label(&self.assessment["rubrics"][&id], &id),
                    "calculation": rule["calculation"],
                    "checks": criteria.iter().map(|item| &item["input"]).collect::<Vec<_>>(),
                    "weights": criteria.iter().map(|item| &item["weight"]).collect::<Vec<_>>(),
                    "scale": rule["scale"],
                })
            })
            .collect::<Vec<_>>();
        let grades = self
            .columns("grades")
            .into_iter()
            .map(|id| {
                let rule = &self.rules["grades"][&id];
                let rubric_scales = array(&rule["rubrics"]).iter()
                .map(|rubric| &self.rules["rubrics"][rubric.as_str().unwrap_or_default()]["scale"])
                .collect::<Vec<_>>();
                json!({
                    "name": id,
                    "description": rule_label(&self.assessment["grades"][&id], &id),
                    "calculation": rule["calculation"],
                    "rubrics": rule["rubrics"],
                    "rubric_scales": rubric_scales,
                    "weights": rule["weights"],
                    "scale": rule["scale"],
                })
            })
            .collect::<Vec<_>>();
        json!({"tests": tests, "checks": checks, "marks": marks, "rubrics": rubrics, "evaluation": grades})
    }

    /// Add verified stdout, stderr, and artifacts for one student PDF `report`.
    ///
    /// Evidence is loaded only while producing the corresponding PDF.
    pub(crate) fn student_evidence(&self, report: &mut Value) -> Vec<StudentArtifact> {
        let id = report["expedient_id"].as_str().unwrap_or_default();
        let Ok(index) = self
            .students
            .binary_search_by(|student| student.student_id.as_str().cmp(id))
        else {
            return Vec::new();
        };
        let student = &self.students[index];
        let mut artifacts = Vec::new();
        if let Some(tests) = report["test_results"].as_array_mut() {
            for test in tests {
                if test["status"] == "running" {
                    continue;
                }
                let test_id = test["test_id"].as_str().unwrap_or_default().to_owned();
                let Some(attempt) = student.latest(&test_id) else {
                    continue;
                };
                for (field, stream) in [("stdout", &attempt.stdout), ("stderr", &attempt.stderr)] {
                    match read_stream(&self.path, &student.student_id, &test_id, stream) {
                        Ok(data) => test[field] = json!(String::from_utf8_lossy(&data)),
                        Err(error) => {
                            eprintln!("Warning: could not read {test_id} {field}: {error}")
                        }
                    }
                }
                for artifact in &attempt.artifacts {
                    match read_stream(&self.path, &student.student_id, &test_id, &artifact.stream) {
                        Ok(bytes) => {
                            let relative_path = if thot_core::on_demand::validate_local_path(
                                &artifact.source_path,
                                "artifact source path",
                            )
                            .is_ok()
                            {
                                artifact.source_path.as_str()
                            } else {
                                Path::new(&artifact.stream.path)
                                    .file_name()
                                    .and_then(|name| name.to_str())
                                    .unwrap_or("artifact")
                            };
                            let name = Path::new(relative_path)
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("artifact");
                            artifacts.push(StudentArtifact {
                                test_id: test_id.clone(),
                                path: format!("{test_id}/{relative_path}"),
                                relative_path: relative_path.to_owned(),
                                file_name: name.to_owned(),
                                bytes,
                            });
                        }
                        Err(error) => {
                            eprintln!("Warning: could not read {test_id} artifact: {error}")
                        }
                    }
                }
            }
        }
        artifacts
    }
}

impl Student {
    /// Return the first recorded start and last recorded finish for this student.
    pub(crate) fn timestamps(&self) -> (Option<String>, Option<String>) {
        let attempts = self.tests.values().flatten();
        let start = attempts
            .clone()
            .map(|a| a.started_at)
            .chain(self.nodes.values().filter_map(|node| node.started_at))
            .min();
        let finish = attempts.map(|a| a.finished_at).max();
        (
            start.map(|t| t.to_rfc3339()),
            finish.map(|t| t.to_rfc3339()),
        )
    }
}

/// Combine the optional label and description from `rule`, whose stable identifier is `id`.
fn rule_label(rule: &Value, id: &str) -> Option<String> {
    let name = rule["name"].as_str().filter(|name| *name != id);
    let description = rule["description"].as_str();
    match (name, description) {
        (Some(name), Some(description)) => Some(format!("{name} — {description}")),
        (Some(text), None) | (None, Some(text)) => Some(text.to_owned()),
        (None, None) => None,
    }
}

/// Return the recorded infrastructure diagnostic for `result`, when available.
pub(crate) fn infrastructure_error(result: &Value) -> Option<&str> {
    // A resolved result was judged, whatever the outcome of its tests.
    if result["state"] == "resolved" {
        return None;
    }
    if array(&result["evidence"])
        .iter()
        .any(|evidence| evidence["reason_code"] == "student_input_unavailable")
    {
        let reason = array(&result["reasons"])
            .iter()
            .filter_map(Value::as_str)
            .next();
        if let Some(reason) = reason {
            return Some(reason);
        }
    }
    array(&result["evidence"])
        .iter()
        .any(|entry| match entry["outcome"].as_str() {
            Some(
                "platform_error"
                | "infrastructure_error"
                | "interrupted"
                | "cancelled"
                | "inaccessible"
                | "invalid_input",
            ) => true,
            Some("timed_out") => entry["reason_code"] != "test_timeout",
            _ => false,
        })
        .then(|| {
            array(&result["reasons"])
                .first()
                .and_then(Value::as_str)
                .unwrap_or("test evidence is unavailable")
        })
}

/// Decorate saved numeric `results` with their frozen `definitions` in the same order.
fn scored_rows(definitions: &Value, results: &Value) -> Vec<Value> {
    array(definitions)
        .iter()
        .map(|definition| {
            let result = &results[definition["name"].as_str().unwrap_or_default()];
            let mut row = definition.clone();
            row["result"] = result["value"].clone();
            row["err"] = json!(infrastructure_error(result));
            row
        })
        .collect()
}

/// Attach resolved values from `inputs` to each of the `rows` that references them.
///
/// The references are stored under `field`, and the renderer reads the
/// resulting values under `output`.
fn attach_inputs(rows: &mut [Value], field: &str, output: &str, inputs: &[Value]) {
    let named: BTreeMap<_, _> = inputs
        .iter()
        .filter_map(|row| row["name"].as_str().map(|name| (name, row)))
        .collect();
    for row in rows {
        row[output] = json!(array(&row[field]).iter().filter_map(Value::as_str)
            .filter_map(|name| named.get(name))
            .map(|input| json!({"name": input["name"], "result": input["result"], "calculation": input["calculation"], "err": input["err"]}))
            .collect::<Vec<_>>());
    }
}
