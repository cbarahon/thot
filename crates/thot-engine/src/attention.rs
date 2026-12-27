//! Find the students whose results are incomplete because of the infrastructure.
use std::{collections::BTreeMap, path::Path};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thot_core::run_files::{ReasonCode, legacy_reason_code};

use crate::{grading::reports_infrastructure, recovery, sandbox_repository::on_demand::Expedient};

type Result<T> = std::result::Result<T, String>;

/// Students of a completed run who need the professor's attention.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attention {
    /// Number of different students in `items`.
    pub students: usize,
    pub items: Vec<AttentionItem>,
}

/// One test without a usable result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionItem {
    pub student_id: String,
    pub test: String,
    pub reason_code: ReasonCode,
}

impl Attention {
    /// Group the items of all students.
    fn new(items: Vec<AttentionItem>) -> Self {
        let mut attention = Self { students: 0, items };
        attention.students = attention.student_ids().len();
        attention
    }

    /// Return each student once, in the order of `items`.
    pub fn student_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = Vec::new();
        for item in &self.items {
            if !ids.contains(&item.student_id.as_str()) {
                ids.push(&item.student_id);
            }
        }
        ids
    }
}

impl std::fmt::Display for Attention {
    /// Write one line, such as `1 student needs attention: ana`.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.students {
            0 => write!(formatter, "No student needs attention"),
            count => write!(
                formatter,
                "{count} {}: {}",
                if count == 1 {
                    "student needs attention"
                } else {
                    "students need attention"
                },
                self.student_ids().join(", ")
            ),
        }
    }
}

/// List the tests of one student whose result is missing or pending.
///
/// Only the last attempt of each test counts. A failed check, a test that used all its time,
/// a missing submission and a test blocked by an earlier one do not count: the earlier test
/// is listed when it is at fault.
///
/// # Parameters
/// - `plan`: frozen plan containing the ordered `nodes`.
/// - `student`: saved results of the student.
pub(crate) fn needs_attention(plan: &Value, student: &Expedient) -> Vec<AttentionItem> {
    plan["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| node["id"].as_str())
        .filter_map(|test| {
            let reason_code = match recovery::latest_attempt(student, test) {
                None => ReasonCode::InfrastructureFailure,
                Some(attempt) => {
                    let reason = attempt.reason_code.or_else(|| {
                        legacy_reason_code(&attempt.outcome, attempt.process_diagnostic.as_deref())
                    });
                    if !reports_infrastructure(attempt)
                        || attempt.outcome == "invalid_input"
                            && reason == Some(ReasonCode::StudentInputUnavailable)
                    {
                        return None;
                    }
                    reason
                        .filter(|reason| {
                            !matches!(
                                reason,
                                ReasonCode::TestFailure | ReasonCode::ExternalStatusReview
                            )
                        })
                        .unwrap_or(ReasonCode::InfrastructureFailure)
                }
            };
            Some(AttentionItem {
                student_id: student.student_id.clone(),
                test: test.to_owned(),
                reason_code,
            })
        })
        .collect()
}

/// Calculate attention from the saved results of a run, in roster order.
///
/// # Parameters
/// - `run`: run directory containing the frozen plan and the student results.
pub(crate) fn run_attention(run: &Path) -> Result<Attention> {
    let frozen = recovery::frozen(run)?;
    let plan = &frozen["plan"];
    let students: BTreeMap<_, _> = recovery::history(run)?.students;
    let mut items = Vec::new();
    for student in plan["students"]
        .as_array()
        .ok_or("frozen students missing")?
    {
        let id = student["student_id"].as_str().ok_or("student ID missing")?;
        let record = students
            .get(id)
            .ok_or_else(|| format!("saved results of student {id} are missing"))?;
        items.extend(needs_attention(plan, record));
    }
    Ok(Attention::new(items))
}

#[cfg(test)]
mod tests;
