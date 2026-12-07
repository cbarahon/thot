use std::collections::HashMap;
use thot_core::sandbox_project::SandboxEvaluationItem;

/// Evaluate one authored grading check from its original test observations.
/// Malformed decoded output and missing execution evidence remain distinct in
/// `diagnostic`; callers should expose that diagnostic to instructors.
pub fn evaluate_sandbox_check(
    check: &thot_core::sandbox_project::SandboxCheck,
    observations: &[crate::sandbox_requirements::ObservationRecord],
    reviewed: Option<bool>,
) -> (SandboxTestAssessment, Option<String>) {
    if check.review.as_deref() == Some("instructor") {
        return match reviewed {
            Some(true) => (SandboxTestAssessment::Passed, None),
            Some(false) => (SandboxTestAssessment::Failed, None),
            None => (
                SandboxTestAssessment::Pending,
                Some("instructor review is pending".into()),
            ),
        };
    }
    if check.tests.is_empty() {
        return (
            SandboxTestAssessment::Pending,
            Some("check has no evidence tests".into()),
        );
    }
    let mut pending = false;
    for test_id in &check.tests {
        let Some(record) = observations.iter().find(|row| row.test_id == *test_id) else {
            pending = true;
            continue;
        };
        if matches!(
            record.observation["assessment"].as_str(),
            Some("failed" | "skipped" | "not_delivered")
        ) {
            return (
                SandboxTestAssessment::Failed,
                Some(format!("test `{test_id}` did not produce passing evidence")),
            );
        }
        if record.observation["pending"] == true
            || record.execution_status
                != Some(thot_core::sandbox_protocol::ExecutionStatus::Completed)
        {
            pending = true;
            continue;
        }
        let mut observation = record.observation.clone();
        if check.decode.as_deref() == Some("stdout") {
            let Some(stdout) = observation["stdout"].as_str() else {
                return (
                    SandboxTestAssessment::Failed,
                    Some(format!("test `{test_id}` has no stdout to decode")),
                );
            };
            let decoded = serde_json::from_str::<serde_json::Value>(stdout).or_else(|json_error| {
                serde_yaml::from_str::<serde_yaml::Value>(stdout)
                    .map_err(|yaml_error| format!("JSON: {json_error}; YAML: {yaml_error}"))
                    .and_then(|value| {
                        serde_json::to_value(value).map_err(|error| error.to_string())
                    })
            });
            match decoded {
                Ok(decoded) => observation["observation"] = decoded,
                Err(error) => {
                    return (
                        SandboxTestAssessment::Failed,
                        Some(format!(
                            "test `{test_id}` stdout is malformed JSON or YAML: {error}"
                        )),
                    );
                }
            }
        }
        if let Some(expression) = &check.predicate {
            let Ok(path) = expression.parse::<serde_json_path::JsonPath>() else {
                return (
                    SandboxTestAssessment::Failed,
                    Some("check JSONPath is invalid".into()),
                );
            };
            if path
                .query(&serde_json::Value::Array(vec![observation]))
                .all()
                .is_empty()
            {
                return (
                    SandboxTestAssessment::Failed,
                    Some(format!(
                        "test `{test_id}` evidence did not match the predicate"
                    )),
                );
            }
        } else if record.observation["assessment"] != "passed" {
            return (
                SandboxTestAssessment::Failed,
                Some(format!("test `{test_id}` did not pass")),
            );
        }
    }
    if pending {
        (
            SandboxTestAssessment::Pending,
            Some("required observation is missing or unavailable".into()),
        )
    } else {
        (SandboxTestAssessment::Passed, None)
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxTestAssessment {
    Passed,
    Failed,
    NotDelivered,
    Skipped,
    Pending,
}

/// A pending check outside the rubric cannot hold the base mark pending.
pub fn sandbox_rubric_has_pending_check(
    criteria: &[thot_core::sandbox_project::SandboxCriterion],
    assessments: &HashMap<String, SandboxTestAssessment>,
) -> bool {
    criteria
        .iter()
        .any(|criterion| assessments.get(&criterion.check) == Some(&SandboxTestAssessment::Pending))
}

/// Grades v3 items independently. Missing or infrastructure-pending evidence
/// keeps only the affected item pending; completed items retain their grade.
pub fn evaluate_sandbox_items(
    checks: &HashMap<String, Vec<String>>,
    assessments: &HashMap<String, SandboxTestAssessment>,
    items: &[SandboxEvaluationItem],
) -> Result<Vec<SandboxEvaluationItemResult>, String> {
    items
        .iter()
        .map(|item| {
            let mut pending = false;
            let mut criteria = Vec::with_capacity(item.criteria.len());
            for criterion in &item.criteria {
                let tests = checks.get(&criterion.check).ok_or_else(|| {
                    format!(
                        "evaluation references undefined check `{}`",
                        criterion.check
                    )
                })?;
                if tests.is_empty() {
                    return Err(format!("check `{}` references no tests", criterion.check));
                }
                let states = tests
                    .iter()
                    .map(|test_id| {
                        assessments.get(test_id).copied().ok_or_else(|| {
                            format!(
                                "check `{}` references unknown test `{test_id}`",
                                criterion.check
                            )
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let criterion_pending = states.contains(&SandboxTestAssessment::Pending);
                pending |= criterion_pending;
                let passed = states
                    .iter()
                    .all(|state| *state == SandboxTestAssessment::Passed);
                criteria.push(SandboxCriterionResult {
                    check: criterion.check.clone(),
                    earned_points: if passed { criterion.points } else { 0 },
                    maximum_points: criterion.points,
                    pending: criterion_pending,
                });
            }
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

/// Evaluates a completed task observation against one declared exact-output check.
pub fn evaluate_sandbox_test(
    exit_code: Option<i32>,
    timed_out: bool,
    expected_exit_code: i32,
    expected_stdout: Option<&str>,
    stdout: &str,
) -> bool {
    !timed_out
        && exit_code == Some(expected_exit_code)
        && expected_stdout.is_none_or(|expected| expected == stdout)
}

/// Applies a weighted rubric check over the test IDs explicitly named by the professor.
pub fn evaluate_sandbox_rubric(
    checks: &HashMap<String, Vec<String>>,
    test_passed: &HashMap<String, bool>,
    criteria: &[(String, u32)],
) -> Result<Vec<SandboxCriterionResult>, String> {
    criteria
        .iter()
        .map(|(check, maximum_points)| {
            let tests = checks
                .get(check)
                .ok_or_else(|| format!("rubric references undefined check `{check}`"))?;
            if tests.is_empty()
                || tests
                    .iter()
                    .any(|test_id| !test_passed.contains_key(test_id))
            {
                return Err(format!(
                    "check `{check}` references no tests or an unknown test ID"
                ));
            }
            let passed = tests
                .iter()
                .all(|test_id| test_passed.get(test_id).copied().unwrap_or(false));
            Ok(SandboxCriterionResult {
                check: check.clone(),
                earned_points: if passed { *maximum_points } else { 0 },
                maximum_points: *maximum_points,
                pending: false,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_stdout_check_decodes_json_and_yaml_and_distinguishes_malformed_output() {
        let check = thot_core::sandbox_project::SandboxCheck {
            tests: vec!["probe".into()],
            predicate: Some("$[?(@.observation.boot == 'ok')]".into()),
            decode: Some("stdout".into()),
            review: None,
        };
        let record = |stdout: &str| crate::sandbox_requirements::ObservationRecord {
            test_id: "probe".into(),
            repetition: 1,
            execution_status: Some(thot_core::sandbox_protocol::ExecutionStatus::Completed),
            observation: serde_json::json!({"pending":false,"assessment":"passed","stdout":stdout}),
        };
        assert_eq!(
            evaluate_sandbox_check(&check, &[record(r#"{"boot":"ok"}"#)], None).0,
            SandboxTestAssessment::Passed
        );
        assert_eq!(
            evaluate_sandbox_check(&check, &[record("boot: ok\n")], None).0,
            SandboxTestAssessment::Passed
        );
        let (assessment, diagnostic) = evaluate_sandbox_check(&check, &[record("[unclosed")], None);
        assert_eq!(assessment, SandboxTestAssessment::Failed);
        assert!(diagnostic.unwrap().contains("malformed JSON or YAML"));
        let (assessment, diagnostic) = evaluate_sandbox_check(&check, &[], None);
        assert_eq!(assessment, SandboxTestAssessment::Pending);
        assert!(diagnostic.unwrap().contains("missing or unavailable"));
    }

    #[test]
    fn instructor_review_is_pending_until_a_verdict_is_supplied() {
        let check = thot_core::sandbox_project::SandboxCheck {
            tests: vec![],
            predicate: None,
            decode: None,
            review: Some("instructor".into()),
        };
        assert_eq!(
            evaluate_sandbox_check(&check, &[], None).0,
            SandboxTestAssessment::Pending
        );
        assert_eq!(
            evaluate_sandbox_check(&check, &[], Some(true)).0,
            SandboxTestAssessment::Passed
        );
        assert_eq!(
            evaluate_sandbox_check(&check, &[], Some(false)).0,
            SandboxTestAssessment::Failed
        );
    }

    #[test]
    fn optional_third_capture_does_not_change_base_boot_checks() {
        use crate::sandbox_requirements::ObservationRecord;
        use thot_core::sandbox_protocol::ExecutionStatus;
        let record = |id: &str, assessment: &str| ObservationRecord {
            test_id: id.into(),
            repetition: 1,
            execution_status: Some(ExecutionStatus::Completed),
            observation: serde_json::json!({"pending":false,"assessment":assessment}),
        };
        let observations = vec![
            record("capture-first", "passed"),
            record("capture-second", "passed"),
            record("capture-third", "failed"),
        ];
        let base_check = thot_core::sandbox_project::SandboxCheck {
            tests: vec!["capture-first".into(), "capture-second".into()],
            predicate: None,
            decode: None,
            review: None,
        };
        let challenge_check = thot_core::sandbox_project::SandboxCheck {
            tests: vec!["capture-third".into()],
            predicate: None,
            decode: None,
            review: None,
        };
        assert_eq!(
            evaluate_sandbox_check(&base_check, &observations, None).0,
            SandboxTestAssessment::Passed
        );
        assert_eq!(
            evaluate_sandbox_check(&challenge_check, &observations, None).0,
            SandboxTestAssessment::Failed
        );
        let base_criteria = vec![thot_core::sandbox_project::SandboxCriterion {
            check: "arch_boot".into(),
            points: 2,
        }];
        let check_states = HashMap::from([
            ("arch_boot".into(), SandboxTestAssessment::Passed),
            ("alpine_challenge".into(), SandboxTestAssessment::Pending),
        ]);
        assert!(!sandbox_rubric_has_pending_check(
            &base_criteria,
            &check_states
        ));
    }

    #[test]
    fn exact_test_check_requires_exit_and_stdout() {
        assert!(evaluate_sandbox_test(
            Some(0),
            false,
            0,
            Some("42\n"),
            "42\n"
        ));
        assert!(!evaluate_sandbox_test(
            Some(0),
            false,
            0,
            Some("42\n"),
            "425\n"
        ));
        assert!(!evaluate_sandbox_test(Some(0), true, 0, None, ""));
        assert!(!evaluate_sandbox_test(None, false, 0, None, ""));
    }

    #[test]
    fn weighted_rubric_uses_each_referenced_test() {
        let checks = HashMap::from([
            ("syntax_check".into(), vec!["syntax".into()]),
            ("functional_check".into(), vec!["sum-result".into()]),
        ]);
        let passed = HashMap::from([("syntax".into(), true), ("sum-result".into(), false)]);
        let results = evaluate_sandbox_rubric(
            &checks,
            &passed,
            &[("syntax_check".into(), 2), ("functional_check".into(), 8)],
        )
        .unwrap();
        assert_eq!(results[0].earned_points, 2);
        assert_eq!(results[1].earned_points, 0);
    }

    #[test]
    fn v3_items_are_independent_when_one_has_infrastructure_pending_evidence() {
        let checks = HashMap::from([
            ("layout".into(), vec!["partitions".into()]),
            ("boot".into(), vec!["boot-windows".into()]),
        ]);
        let assessments = HashMap::from([
            ("partitions".into(), SandboxTestAssessment::Passed),
            ("boot-windows".into(), SandboxTestAssessment::Pending),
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
        let results = evaluate_sandbox_items(&checks, &assessments, &items).unwrap();
        assert_eq!(results[0].grade, Some(10));
        assert_eq!(results[0].status, SandboxItemStatus::Complete);
        assert_eq!(results[1].grade, None);
        assert_eq!(results[1].status, SandboxItemStatus::Pending);
        assert!(results[1].criteria[0].pending);

        let mut assessments = assessments;
        assessments.insert("boot-windows".into(), SandboxTestAssessment::NotDelivered);
        let results = evaluate_sandbox_items(&checks, &assessments, &items).unwrap();
        assert_eq!(results[0].grade, Some(10));
        assert_eq!(results[1].grade, Some(0));
        assert_eq!(results[1].status, SandboxItemStatus::Complete);
    }
}
