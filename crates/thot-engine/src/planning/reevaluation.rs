//! Decide whether the current project can still judge the saved results of a run.
//!
//! Saved results stay valid while the tests that produced them, and what those tests
//! received, are the same. Every other difference is accepted and recorded.

use std::{collections::BTreeSet, fmt};

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use thot_core::{on_demand::Result, run_files::ReasonCode};

use crate::{
    recovery::latest_attempt,
    sandbox_repository::on_demand::{Attempt, Expedient},
};

/// What to do about tests or submissions that the run does not have.
const COMPLETE: &str = "use thot run retry";

/// Differences between the project of a run and the current project.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ChangeReport {
    /// The saved results are still valid with these changes.
    pub accepted: Vec<PlanChange>,
    /// The saved results do not answer the current project.
    pub blocking: Vec<PlanChange>,
}

/// One difference. It never contains the old or the new value, which can be personal data.
#[derive(Debug, Serialize, Deserialize)]
pub struct PlanChange {
    /// Changed field, for example `students.ana.email`.
    pub location: String,
    pub reason: String,
    /// What the professor can do about a blocking change.
    #[serde(skip)]
    advice: Option<String>,
}

impl fmt::Display for PlanChange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.location, self.reason)?;
        match &self.advice {
            Some(advice) => write!(formatter, "; {advice}"),
            None => Ok(()),
        }
    }
}

impl ChangeReport {
    fn accept(&mut self, location: impl Into<String>, reason: impl Into<String>) {
        self.accepted.push(PlanChange {
            location: location.into(),
            reason: reason.into(),
            advice: None,
        });
    }

    fn block(
        &mut self,
        location: impl Into<String>,
        reason: impl Into<String>,
        advice: impl Into<String>,
    ) {
        self.blocking.push(PlanChange {
            location: location.into(),
            reason: reason.into(),
            advice: Some(advice.into()),
        });
    }

    /// Fail with every blocking change, so that the professor sees all of them at once.
    pub(crate) fn require_compatible(&self) -> Result<()> {
        if self.blocking.is_empty() {
            return Ok(());
        }
        let mut message = "the saved results cannot be graded with the current project:".to_owned();
        for change in &self.blocking {
            message.push_str(&format!("\n  {change}"));
        }
        message.push_str("\nThe run was not changed.");
        Err(message)
    }
}

/// Describe how to obtain the result of a test again.
fn repeat(test: &str) -> String {
    format!("use thot run retry --test {test}")
}

/// List the tests whose saved results were obtained with an earlier version of the project.
///
/// A retry continues with them. New tests and submissions are not listed, because it
/// executes them.
///
/// # Parameters
/// - `frozen`: plan saved with the run.
/// - `current`: plan of the retry.
/// - `evidence`: saved results of the run.
pub(crate) fn changed_tests(
    frozen: &JsonValue,
    current: &JsonValue,
    evidence: &[Expedient],
) -> Result<Vec<String>> {
    let mut report = ChangeReport::default();
    // Without any result, a test cannot have an old one.
    let with_results: Vec<&JsonValue> = items(&current["nodes"])
        .iter()
        .filter(|test| {
            evidence.iter().any(|student| {
                test["id"]
                    .as_str()
                    .and_then(|test| latest_attempt(student, test))
                    .is_some_and(|result| !crate::retry::no_result(result))
            })
        })
        .collect();
    let with_results = serde_json::json!({"nodes": with_results});
    compare_tests(frozen, &with_results, evidence, &mut report)?;
    for new in items(&current["students"]) {
        let id = identity(new, "student_id")?;
        let old = items(&frozen["students"])
            .iter()
            .find(|old| old["student_id"] == id);
        let results = evidence.iter().find(|student| student.student_id == id);
        if let Some(old) = old {
            compare_properties(id, frozen, (old, new), results, &mut report);
        }
    }
    Ok(report
        .blocking
        .iter()
        .filter(|change| change.advice.as_deref() != Some(COMPLETE))
        .map(PlanChange::to_string)
        .collect())
}

/// Compare the plan of a run with the plan compiled from the current project.
///
/// # Parameters
/// - `frozen`: plan saved with the run.
/// - `current`: plan compiled now, with the students of the current roster.
/// - `evidence`: saved results of the run.
pub(crate) fn reevaluation_changes(
    frozen: &JsonValue,
    current: &JsonValue,
    evidence: &[Expedient],
) -> Result<ChangeReport> {
    let frozen = frozen.get("plan").unwrap_or(frozen);
    let current = current.get("plan").unwrap_or(current);
    let mut report = ChangeReport::default();
    for (field, name) in [("project_id", "project"), ("group", "instance")] {
        if frozen[field] != current[field] {
            report.block(
                field,
                format!("the run belongs to another {name}"),
                "start a new run",
            );
        }
    }
    compare_tests(frozen, current, evidence, &mut report)?;
    compare_students(frozen, current, evidence, &mut report)?;
    Ok(report)
}

/// Find tests of the current project that the run does not have.
///
/// This works before the project is compiled, which is not possible when a new test uses an
/// operation that the run did not save.
///
/// # Parameters
/// - `frozen`: plan saved with the run.
/// - `tests`: tests written in the current assessment.
pub(super) fn tests_without_results(frozen: &JsonValue, tests: &serde_yaml::Value) -> ChangeReport {
    let mut report = ChangeReport::default();
    for test in tests.as_sequence().into_iter().flatten() {
        let (Some(id), Some(operation)) = (test["id"].as_str(), test["test"].as_str()) else {
            continue;
        };
        match items(&frozen["nodes"]).iter().find(|node| node["id"] == id) {
            None => report.new_test(id),
            Some(node) if node["operation"] != operation => report.changed_test(id, "operation"),
            Some(_) => {}
        }
    }
    report
}

impl ChangeReport {
    fn new_test(&mut self, id: &str) {
        self.block(
            format!("tests.{id}"),
            "the test is new and has no saved results",
            COMPLETE,
        );
    }

    fn changed_test(&mut self, id: &str, field: &str) {
        self.block(
            format!("tests.{id}.{field}"),
            "the saved results were obtained with another value",
            repeat(id),
        );
    }
}

fn compare_tests(
    frozen: &JsonValue,
    current: &JsonValue,
    evidence: &[Expedient],
    report: &mut ChangeReport,
) -> Result<()> {
    let old_tests = items(&frozen["nodes"]);
    let new_tests = items(&current["nodes"]);
    for new in new_tests {
        let id = identity(new, "id")?;
        let Some(old) = old_tests.iter().find(|test| test["id"] == id) else {
            report.new_test(id);
            continue;
        };
        for field in ["operation", "parameters", "flags", "requires"] {
            if old[field] != new[field] {
                report.changed_test(id, field);
            }
        }
        for field in [
            "name",
            "description",
            "stdout_grep",
            "stdout_jsonpath",
            "stderr_grep",
            "stderr_jsonpath",
        ] {
            if old[field] != new[field] {
                report.accept(
                    format!("tests.{id}.{field}"),
                    "it does not change the results; the run keeps the saved text",
                );
            }
        }
        compare_settings(id, old, new, evidence, report);
    }
    for old in old_tests {
        let id = identity(old, "id")?;
        if !new_tests.iter().any(|test| test["id"] == id) {
            report.accept(
                format!("tests.{id}"),
                "the test was removed; its saved results are kept",
            );
        }
    }
    Ok(())
}

/// Compare the limits of one test. A new limit matters only if a result reached the old one.
fn compare_settings(
    id: &str,
    old: &JsonValue,
    new: &JsonValue,
    evidence: &[Expedient],
    report: &mut ChangeReport,
) {
    let results: Vec<&Attempt> = evidence
        .iter()
        .filter_map(|student| latest_attempt(student, id))
        .collect();
    let empty = serde_json::Map::new();
    let old = old["settings"].as_object().unwrap_or(&empty);
    let new = new["settings"].as_object().unwrap_or(&empty);
    for field in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
        // Runs saved before these two limits existed do not have them.
        let shown = matches!(field.as_str(), "stdout_max_bytes" | "stderr_max_bytes");
        if old.get(field) == new.get(field) || shown && old.get(field).is_none() {
            continue;
        }
        let location = format!("tests.{id}.{field}");
        let limit = new.get(field).and_then(JsonValue::as_u64);
        let output = |stream: fn(&Attempt) -> &crate::sandbox_repository::on_demand::Stream| {
            if results.iter().any(|result| stream(result).truncated) {
                Err("the saved output of a student was cut at the old limit")
            } else if results
                .iter()
                .any(|result| limit.is_some_and(|limit| stream(result).bytes > limit))
            {
                Err("the saved output of a student is longer than the new limit")
            } else {
                Ok("no saved output reached the limit")
            }
        };
        let verdict = match field.as_str() {
            "timeout_seconds" if results.iter().any(|result| timed_out(result)) => {
                Err("the test used all its time for a student")
            }
            "timeout_seconds" => Ok("no saved result reached the limit"),
            "retries" => Ok("retries do not change saved results"),
            _ if shown => Ok("it does not change the results; the run keeps the saved text"),
            "stdout_bytes" => output(|result| &result.stdout),
            "stderr_bytes" => output(|result| &result.stderr),
            _ => Err("the saved results were obtained with another value"),
        };
        match verdict {
            Ok(reason) => report.accept(location, reason),
            Err(reason) => report.block(location, reason, repeat(id)),
        }
    }
}

/// Tell whether the test itself used all its time, not the infrastructure.
fn timed_out(result: &Attempt) -> bool {
    result.reason_code == Some(ReasonCode::TestTimeout)
}

fn compare_students(
    frozen: &JsonValue,
    current: &JsonValue,
    evidence: &[Expedient],
    report: &mut ChangeReport,
) -> Result<()> {
    let old_students = items(&frozen["students"]);
    let new_students = items(&current["students"]);
    for new in new_students {
        let id = identity(new, "student_id")?;
        let Some(old) = old_students.iter().find(|old| old["student_id"] == id) else {
            report.accept(
                format!("students.{id}"),
                "the student was added after the run and is listed without results",
            );
            continue;
        };
        for field in ["name", "email"] {
            if old[field] != new[field] {
                report.accept(
                    format!("students.{id}.{field}"),
                    "it does not change the results",
                );
            }
        }
        let results = evidence.iter().find(|student| student.student_id == id);
        compare_submissions(id, frozen, current, (old, new), results, report);
        compare_properties(id, frozen, (old, new), results, report);
    }
    for old in old_students {
        let id = identity(old, "student_id")?;
        if !new_students.iter().any(|new| new["student_id"] == id) {
            report.accept(
                format!("students.{id}"),
                "the student is no longer in the roster; the saved results are kept",
            );
        }
    }
    Ok(())
}

/// Compare the submissions of one student, for the deliveries that the run used.
fn compare_submissions(
    id: &str,
    frozen: &JsonValue,
    current: &JsonValue,
    (old, new): (&JsonValue, &JsonValue),
    results: Option<&Expedient>,
    report: &mut ChangeReport,
) {
    let was_run = results.is_some_and(|student| !student.tests.is_empty());
    for (delivery, definition) in frozen["deliveries"].as_object().into_iter().flatten() {
        let now = &current["deliveries"][delivery];
        if now.is_null() {
            continue;
        }
        let (old, new) = (&old["assignments"][delivery], &new["assignments"][delivery]);
        // The display name of a submission can change without changing the submission.
        if definition["kind"] == now["kind"]
            && ["source", "source_directory", "locator"]
                .iter()
                .all(|field| old[field] == new[field])
        {
            continue;
        }
        let location = format!("students.{id}.deliveries.{delivery}");
        if was_run {
            report.block(
                location,
                "the saved results belong to another submission",
                COMPLETE,
            );
        } else {
            report.accept(location, "no test was run for this student");
        }
    }
}

/// Compare the roster columns of one student. Only the values given to a test matter.
fn compare_properties(
    id: &str,
    frozen: &JsonValue,
    (old, new): (&JsonValue, &JsonValue),
    results: Option<&Expedient>,
    report: &mut ChangeReport,
) {
    let names = |student: &JsonValue| -> BTreeSet<String> {
        student["properties"]
            .as_object()
            .into_iter()
            .flat_map(|properties| properties.keys().cloned())
            .collect()
    };
    for property in names(old).union(&names(new)) {
        if old["properties"][property] == new["properties"][property] {
            continue;
        }
        let used = items(&frozen["nodes"]).iter().find(|test| {
            let receives = test["parameters"].as_object().is_some_and(|parameters| {
                parameters
                    .values()
                    .any(|value| value["student_property"] == property.as_str())
            });
            receives
                && results.is_some_and(|student| {
                    test["id"]
                        .as_str()
                        .is_some_and(|test| latest_attempt(student, test).is_some())
                })
        });
        let location = format!("students.{id}.properties.{property}");
        match used {
            Some(test) => report.block(
                location,
                format!(
                    "test {} received another value",
                    test["id"].as_str().unwrap_or_default()
                ),
                repeat(test["id"].as_str().unwrap_or_default()),
            ),
            None => report.accept(location, "no saved result used the old value"),
        }
    }
}

fn items(value: &JsonValue) -> &[JsonValue] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn identity<'a>(value: &'a JsonValue, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .ok_or_else(|| format!("plan entry has no {field}"))
}

#[cfg(test)]
mod tests;
