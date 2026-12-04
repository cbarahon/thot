use serde_json::Value;
use std::collections::HashMap;
use thot_core::sandbox_project::{
    Requirement, SandboxCheck, SandboxCriterion, SandboxEvaluationItem,
};

#[derive(Debug, Clone, PartialEq)]
pub struct ObservationRecord {
    pub test_id: String,
    pub repetition: u32,
    pub execution_status: Option<thot_core::sandbox_protocol::ExecutionStatus>,
    pub observation: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    Ready,
    Unsatisfied { test_id: String, reason: String },
    UpstreamUnavailable { test_id: String, cause: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchDecision {
    Run,
    Skip { test_id: String, reason: String },
    Pending { test_id: String, cause: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    Passed,
    Failed,
    Pending { cause: String },
}

/// Evaluate configured checks directly from execution evidence. A check can
/// use its own JSONPath over the same observation; no test assessment is read.
pub fn evaluate_check(check: &SandboxCheck, records: &[ObservationRecord]) -> CheckOutcome {
    let mut pending = None;
    for test_id in &check.tests {
        let matching = records
            .iter()
            .filter(|record| record.test_id == *test_id)
            .collect::<Vec<_>>();
        if matching.is_empty() {
            pending.get_or_insert_with(|| format!("test `{test_id}` has no saved observation"));
            continue;
        }
        for record in matching {
            if record.observation["pending"] == true {
                pending.get_or_insert_with(|| {
                    record.observation["reason"]
                        .as_str()
                        .unwrap_or("upstream observation is pending")
                        .to_owned()
                });
                continue;
            }
            match record.execution_status {
                Some(thot_core::sandbox_protocol::ExecutionStatus::Completed) => {}
                Some(
                    thot_core::sandbox_protocol::ExecutionStatus::TimedOut
                    | thot_core::sandbox_protocol::ExecutionStatus::ResourceExceeded
                    | thot_core::sandbox_protocol::ExecutionStatus::PlatformError
                    | thot_core::sandbox_protocol::ExecutionStatus::Cancelled
                    | thot_core::sandbox_protocol::ExecutionStatus::Interrupted
                    | thot_core::sandbox_protocol::ExecutionStatus::Unsupported,
                )
                | None
                    if record.observation["status"] != "skipped" =>
                {
                    pending.get_or_insert_with(|| {
                        record.observation["diagnostics"]
                            .as_str()
                            .unwrap_or("execution evidence is unavailable")
                            .to_owned()
                    });
                    continue;
                }
                _ => return CheckOutcome::Failed,
            }
            let satisfied = if let Some(predicate) = &check.predicate {
                serde_json_path::JsonPath::parse(predicate).is_ok_and(|path| {
                    !path
                        .query(&Value::Array(vec![record.observation.clone()]))
                        .all()
                        .is_empty()
                })
            } else {
                record.observation["exit_code"] == 0
            };
            if !satisfied {
                return CheckOutcome::Failed;
            }
        }
    }
    pending.map_or(CheckOutcome::Passed, |cause| CheckOutcome::Pending {
        cause,
    })
}

pub fn grade_checks(
    outcomes: &HashMap<String, CheckOutcome>,
    criteria: &[SandboxCriterion],
) -> Result<Vec<SandboxCriterionResult>, String> {
    criteria
        .iter()
        .map(|criterion| {
            let outcome = outcomes.get(&criterion.check).ok_or_else(|| {
                format!(
                    "evaluation references undefined check `{}`",
                    criterion.check
                )
            })?;
            Ok(SandboxCriterionResult {
                check: criterion.check.clone(),
                earned_points: if *outcome == CheckOutcome::Passed {
                    criterion.points
                } else {
                    0
                },
                maximum_points: criterion.points,
                pending: matches!(outcome, CheckOutcome::Pending { .. }),
            })
        })
        .collect()
}

/// Evaluate each prerequisite repetition against its persisted observation.
/// Academic assessments are intentionally ignored when deciding whether work can run.
pub fn evaluate_requirement(req: &Requirement, records: &[ObservationRecord]) -> Gate {
    let (test_id, predicate) = match req {
        Requirement::Test(test_id) => (test_id.as_str(), None),
        Requirement::Predicate { test, json_path } => (test.as_str(), Some(json_path.as_str())),
    };
    let matching = records
        .iter()
        .filter(|record| record.test_id == test_id)
        .collect::<Vec<_>>();
    if matching.is_empty() {
        return Gate::UpstreamUnavailable {
            test_id: test_id.into(),
            cause: "no execution record is available".into(),
        };
    }
    for record in matching {
        if matches!(
            record.execution_status,
            Some(
                thot_core::sandbox_protocol::ExecutionStatus::TimedOut
                    | thot_core::sandbox_protocol::ExecutionStatus::ResourceExceeded
                    | thot_core::sandbox_protocol::ExecutionStatus::PlatformError
                    | thot_core::sandbox_protocol::ExecutionStatus::Cancelled
                    | thot_core::sandbox_protocol::ExecutionStatus::Interrupted
                    | thot_core::sandbox_protocol::ExecutionStatus::Unsupported
            )
        ) || record.observation["pending"] == true
        {
            return Gate::UpstreamUnavailable {
                test_id: test_id.into(),
                cause: record.observation["reason"]
                    .as_str()
                    .or_else(|| record.observation["diagnostics"].as_str())
                    .unwrap_or("prerequisite execution is unavailable")
                    .into(),
            };
        }
        if record.execution_status != Some(thot_core::sandbox_protocol::ExecutionStatus::Completed)
        {
            return Gate::Unsatisfied {
                test_id: test_id.into(),
                reason: format!(
                    "prerequisite repetition {} has no completed observation",
                    record.repetition
                ),
            };
        }
        let satisfied = if let Some(expression) = predicate {
            serde_json_path::JsonPath::parse(expression).is_ok_and(|path| {
                !path
                    .query(&Value::Array(vec![record.observation.clone()]))
                    .all()
                    .is_empty()
            })
        } else {
            record.execution_status == Some(thot_core::sandbox_protocol::ExecutionStatus::Completed)
                && record.observation["exit_code"] == 0
        };
        if !satisfied {
            return Gate::Unsatisfied {
                test_id: test_id.into(),
                reason: format!(
                    "prerequisite repetition {} did not satisfy its requirement",
                    record.repetition
                ),
            };
        }
    }
    Gate::Ready
}

pub fn decide_launch(
    requirements: &[Requirement],
    records: &[ObservationRecord],
) -> LaunchDecision {
    for requirement in requirements {
        match evaluate_requirement(requirement, records) {
            Gate::Ready => {}
            Gate::Unsatisfied { test_id, reason } => {
                return LaunchDecision::Skip { test_id, reason };
            }
            Gate::UpstreamUnavailable { test_id, cause } => {
                return LaunchDecision::Pending { test_id, cause };
            }
        }
    }
    LaunchDecision::Run
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxCriterionResult {
    pub check: String,
    pub earned_points: u32,
    pub maximum_points: u32,
    pub pending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxItemStatus {
    Complete,
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxEvaluationItemResult {
    pub id: String,
    pub title: String,
    pub grade: Option<u32>,
    pub scale: u32,
    pub status: SandboxItemStatus,
    pub criteria: Vec<SandboxCriterionResult>,
}

pub fn evaluate_items_from_checks(
    outcomes: &HashMap<String, CheckOutcome>,
    items: &[SandboxEvaluationItem],
) -> Result<Vec<SandboxEvaluationItemResult>, String> {
    items
        .iter()
        .map(|item| {
            let criteria = grade_checks(outcomes, &item.criteria)?;
            let pending = criteria.iter().any(|criterion| criterion.pending);
            let grade = (!pending).then(|| criteria.iter().map(|row| row.earned_points).sum());
            Ok(SandboxEvaluationItemResult {
                id: item.id.clone(),
                title: item.title.clone(),
                grade,
                scale: item.scale,
                status: if pending {
                    SandboxItemStatus::Pending
                } else {
                    SandboxItemStatus::Complete
                },
                criteria,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_checks_can_reach_different_outcomes_from_one_observation() {
        let record = ObservationRecord {
            test_id: "recover".into(),
            repetition: 1,
            execution_status: Some(thot_core::sandbox_protocol::ExecutionStatus::Completed),
            observation: serde_json::json!({"status":"completed","exit_code":2,"stdout":"recovered"}),
        };
        let default_check = SandboxCheck {
            tests: vec!["recover".into()],
            predicate: None,
        };
        let recovery_check = SandboxCheck {
            tests: vec!["recover".into()],
            predicate: Some(r#"$[?(@.exit_code == 2 && search(@.stdout, "recover"))]"#.into()),
        };
        assert_eq!(
            evaluate_check(&default_check, std::slice::from_ref(&record)),
            CheckOutcome::Failed
        );
        assert_eq!(
            evaluate_check(&recovery_check, &[record]),
            CheckOutcome::Passed
        );
    }

    #[test]
    fn unavailable_observation_keeps_its_check_pending_with_the_cause() {
        let record = ObservationRecord {
            test_id: "boot".into(),
            repetition: 1,
            execution_status: Some(thot_core::sandbox_protocol::ExecutionStatus::PlatformError),
            observation: serde_json::json!({"status":"platform_error","diagnostics":"guest agent disconnected"}),
        };
        let check = SandboxCheck {
            tests: vec!["boot".into()],
            predicate: None,
        };
        assert_eq!(
            evaluate_check(&check, &[record]),
            CheckOutcome::Pending {
                cause: "guest agent disconnected".into()
            }
        );
    }

    #[test]
    fn infrastructure_unavailability_keeps_only_its_item_pending() {
        let outcomes = HashMap::from([
            ("layout".into(), CheckOutcome::Passed),
            (
                "boot".into(),
                CheckOutcome::Pending {
                    cause: "guest agent disconnected".into(),
                },
            ),
        ]);
        let items = vec![
            SandboxEvaluationItem {
                id: "layout".into(),
                title: "Disk layout".into(),
                calculation: "weighted_sum".into(),
                scale: 10,
                criteria: vec![thot_core::sandbox_project::SandboxCriterion {
                    check: "layout".into(),
                    points: 10,
                }],
            },
            SandboxEvaluationItem {
                id: "runtime".into(),
                title: "Boot".into(),
                calculation: "weighted_sum".into(),
                scale: 10,
                criteria: vec![thot_core::sandbox_project::SandboxCriterion {
                    check: "boot".into(),
                    points: 10,
                }],
            },
        ];
        let results = evaluate_items_from_checks(&outcomes, &items).unwrap();
        assert_eq!(results[0].grade, Some(10));
        assert_eq!(results[0].status, SandboxItemStatus::Complete);
        assert_eq!(results[1].grade, None);
        assert_eq!(results[1].status, SandboxItemStatus::Pending);
        assert!(results[1].criteria[0].pending);
    }
}
