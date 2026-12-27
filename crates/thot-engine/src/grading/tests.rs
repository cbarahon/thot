//! Purpose: Verify evaluation, scoring, and durable instructor review behavior.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-15.

use super::*;
use crate::{
    planning::tests::Fixture,
    sandbox_repository::on_demand::{AttemptCommit, RunWriter, State as RunState},
};
use chrono::Utc;

/// Verify an assessment may expose an automated grade alongside its final grade.
///
/// # Parameters
/// This test takes no parameters.
#[test]
fn planner_accepts_multiple_independent_grades() {
    let fixture = Fixture::new();
    let path = fixture.root.join("definition/assessment.yaml");
    let mut assessment: serde_yaml::Value =
        serde_yaml::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let final_grade = assessment["grades"]["final"].clone();
    assessment["grades"]["automated"] = final_grade;
    std::fs::write(&path, serde_yaml::to_string(&assessment).unwrap()).unwrap();

    fixture
        .compile()
        .expect("multiple named grades should compile");
}

/// Verify JSONPath truth checks distinguish a present GPT disk from no match.
///
/// # Parameters
/// This test takes no parameters.
#[test]
fn jsonpath_check_uses_structured_observation_values() {
    let document = serde_json::json!({"disks":[
        {"partition_scheme":"mbr"},
        {"partition_scheme":"gpt"}
    ]});

    assert!(jsonpath_matches(&document, "$.disks[?(@.partition_scheme == \"gpt\")]").unwrap());
    assert!(!jsonpath_matches(&document, "$.disks[?(@.partition_scheme == \"apm\")]").unwrap());
}

/// Verify instructor review predicates stay pending with their prompt retained as the reason.
///
/// # Parameters
/// This test takes no parameters.
#[test]
fn review_check_remains_pending_until_an_explicit_review_record_exists() {
    let student = Expedient {
        nodes: BTreeMap::new(),
        schema_version: "thot.expedient/v1".into(),
        student_id: "student-1".into(),
        name: "Student 1".into(),
        email: None,
        assignment: serde_yaml::Value::Null,
        availability: BTreeMap::new(),
        tests: BTreeMap::new(),
        evaluation: serde_yaml::Value::Null,
    };
    let rule = Check {
        name: None,
        description: None,
        tests: Vec::new(),
        predicate: Predicate::Review {
            prompt: "Check the PDF privately".into(),
        },
    };

    let result = check(
        Path::new("/unused"),
        &Value::Null,
        &student,
        &Value::Null,
        &rule,
        None,
    );

    assert_eq!(result.state, State::Pending);
    assert!(result.reasons[0].contains("Check the PDF privately"));

    let recorded = ReviewRecord {
        decision: true,
        reviewer: "instructor".into(),
        reviewed_at: Utc::now(),
        comment: Some("concepts and evidence are present".into()),
    };
    let result = check(
        Path::new("/unused"),
        &Value::Null,
        &student,
        &Value::Null,
        &rule,
        Some(&recorded),
    );
    assert_eq!(result.state, State::Resolved);
    assert_eq!(result.value, Some(1.0));
    assert!(
        result
            .reasons
            .iter()
            .any(|reason| reason.contains("instructor note"))
    );
}

/// Verify formula marks can score numeric values read from test JSON observations.
#[test]
fn formula_mark_calculates_relative_error_from_test_json() {
    let run = std::env::temp_dir().join(format!("thot-formula-{}", uuid::Uuid::new_v4()));
    let stdout_path = run.join("student-1/disk/attempt-1/stdout");
    std::fs::create_dir_all(stdout_path.parent().unwrap()).unwrap();
    let stdout = br#"{"disk":{"bytes":110}}"#;
    std::fs::write(&stdout_path, stdout).unwrap();
    let stream = Stream {
        path: "student-1/disk/attempt-1/stdout".into(),
        bytes: 22,
        truncated: false,
        sha256: format!("{:x}", sha2::Sha256::digest(stdout)),
    };
    let attempt = Attempt {
        number: 1,
        prerequisites: vec![],
        started_at: Utc::now(),
        finished_at: Utc::now(),
        outcome: "completed".into(),
        reason_code: None,
        exit_code: Some(0),
        signal: None,
        process_diagnostic: None,
        runner_exit_code: None,
        runner_signal: None,
        child_result: None,
        stdout: stream,
        stderr: Stream {
            path: "student-1/disk/attempt-1/stderr".into(),
            bytes: 0,
            truncated: false,
            sha256: "unused-in-test".into(),
        },
        artifacts: vec![],
        evaluation: serde_yaml::Value::Null,
    };
    let student = Expedient {
        nodes: BTreeMap::new(),
        schema_version: "thot.expedient/v1".into(),
        student_id: "student-1".into(),
        name: "Student 1".into(),
        email: None,
        assignment: serde_yaml::Value::Null,
        availability: BTreeMap::new(),
        tests: BTreeMap::from([("disk".into(), vec![attempt])]),
        evaluation: serde_yaml::Value::Null,
    };
    let rule = Mark {
        name: None,
        description: None,
        tests: vec!["disk".into()],
        calculation: "formula".into(),
        values: BTreeMap::from([
            (
                "actual".into(),
                crate::planning::evaluation::MarkValue {
                    test: Some("disk".into()),
                    jsonpath: Some("$.disk.bytes".into()),
                    literal: None,
                    student_property: None,
                },
            ),
            (
                "required".into(),
                crate::planning::evaluation::MarkValue {
                    test: None,
                    jsonpath: None,
                    literal: Some(100.0),
                    student_property: None,
                },
            ),
        ]),
        formula: Some("max(0, 1 - abs(actual - required) / required)".into()),
    };

    let result = formula_mark(
        &run,
        &Value::Null,
        &student,
        &serde_json::Value::Null,
        &rule,
    );

    assert_eq!(result.state, State::Resolved);
    assert_eq!(result.value, Some(0.9));
    assert_eq!(result.scale, Some(1.0));
    assert_eq!(result.evidence[0].test, "disk");
    std::fs::remove_dir_all(run).unwrap();
}

/// Create a running durable writer for the standard grading fixture.
///
/// # Parameters
/// - `fixture`: temporary project used to compile and reserve the test run.
fn writer(fixture: &Fixture) -> RunWriter {
    let mut writer = repository::test_reserve(&fixture.root).unwrap();
    writer.transition(RunState::Validating, None, None).unwrap();
    let plan = serde_json::to_value(fixture.compile().unwrap()).unwrap();
    writer
        .freeze_value(serde_yaml::to_value(plan).unwrap())
        .unwrap();
    writer.transition(RunState::Running, None, None).unwrap();
    writer
}

/// Create a run fixture whose frozen plan contains one private instructor review.
///
/// # Parameters
/// - `fixture`: temporary project used to compile a valid frozen run plan.
fn review_writer(fixture: &Fixture) -> RunWriter {
    let mut writer = repository::test_reserve(&fixture.root).unwrap();
    writer.transition(RunState::Validating, None, None).unwrap();
    let mut plan = serde_json::to_value(fixture.compile().unwrap()).unwrap();
    plan["plan"]["evaluation"] = serde_json::json!({
        "checks": {"private-review": {
            "tests": [],
            "predicate": {"review": {"prompt": "Check the private worksheet"}}
        }},
        "rubrics": {},
        "grades": {}
    });
    writer
        .freeze_value(serde_yaml::to_value(plan).unwrap())
        .unwrap();
    writer.transition(RunState::Running, None, None).unwrap();
    writer
}

/// Ensure instructor decisions persist, resolve the check, and cannot be silently replaced.
#[test]
fn review_decisions_are_durable_immutable_and_recompute_pending_grades() {
    let fixture = Fixture::new();
    let mut writer = review_writer(&fixture);
    let initial = evaluate_run(writer.path()).unwrap().remove(0);
    assert_eq!(initial.checks["private-review"].state, State::Pending);
    writer.commit_evaluation(initial).unwrap();
    writer.transition(RunState::Completed, None, None).unwrap();

    let decision = ReviewRecord {
        decision: true,
        reviewer: "instructor".into(),
        reviewed_at: Utc::now(),
        comment: Some("worksheet checked".into()),
    };
    writer
        .record_review("student-01", "private-review", decision.clone())
        .unwrap();
    let evaluated = evaluate_run(writer.path()).unwrap().remove(0);
    assert_eq!(evaluated.checks["private-review"].value, Some(1.0));
    assert_eq!(evaluated.reviews["private-review"], decision);
    writer.commit_evaluation(evaluated).unwrap();
    writer
        .record_review("student-01", "private-review", decision.clone())
        .unwrap();

    let mut replacement = decision;
    replacement.decision = false;
    assert!(
        writer
            .record_review("student-01", "private-review", replacement)
            .unwrap_err()
            .contains("already recorded")
    );
}

/// Verify an existing run adopts changed evaluation rules while preserving legacy execution evidence.
///
/// # Parameters
/// This test takes no parameters.
#[test]
fn terminal_run_publishes_a_complete_evaluation_revision() {
    let fixture = Fixture::new();
    let mut writer = writer(&fixture);
    commit(
        &mut writer,
        "student-01",
        "divide",
        "completed",
        Some(0),
        b"4\n",
        b"",
    );
    writer.transition(RunState::Completed, None, None).unwrap();

    let previous = evaluate_run_fresh(writer.path()).unwrap().remove(0);
    assert_eq!(previous.checks["division"].value, Some(1.0));
    writer.commit_evaluation(previous.clone()).unwrap();

    let effective_path = writer.path().join("snapshots/effective-plan.yaml");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&effective_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut legacy: serde_yaml::Value =
        serde_yaml::from_slice(&std::fs::read(&effective_path).unwrap()).unwrap();
    let legacy_plan = serde_json::to_value(&legacy["plan"]).unwrap();
    let legacy_digest = format!(
        "{:x}",
        sha2::Sha256::digest(serde_json::to_vec(&legacy_plan).unwrap())
    );
    legacy["schema_version"] = serde_yaml::Value::from("thot.run-plan/v1");
    legacy["digest"] = serde_yaml::Value::from(legacy_digest);
    std::fs::write(&effective_path, serde_yaml::to_string(&legacy).unwrap()).unwrap();
    std::fs::remove_file(writer.path().join("snapshots/evaluation-plan.yaml")).unwrap();

    let assessment_path = fixture.root.join("definition/assessment.yaml");
    let mut assessment: serde_yaml::Value =
        serde_yaml::from_slice(&std::fs::read(&assessment_path).unwrap()).unwrap();
    assessment["checks"]["division"]["parameters"]["pattern"] =
        serde_yaml::Value::from("^not four$");
    std::fs::write(
        &assessment_path,
        serde_yaml::to_string(&assessment).unwrap(),
    )
    .unwrap();
    let candidate = fixture.compile().unwrap();
    let frozen_plan = crate::recovery::frozen(writer.path()).unwrap();
    let candidate_json = serde_json::to_value(&candidate).unwrap();
    let mut frozen_projection = frozen_plan["plan"].clone();
    let mut candidate_projection = candidate_json["plan"].clone();
    for projection in [&mut frozen_projection, &mut candidate_projection] {
        projection.as_object_mut().unwrap().remove("evaluation");
        for field in ["checks", "marks", "rubrics", "grades", "reports"] {
            projection["snapshots"]["assessment"]
                .as_object_mut()
                .unwrap()
                .remove(field);
        }
    }
    let differing_fields = frozen_projection
        .as_object()
        .unwrap()
        .keys()
        .filter(|key| frozen_projection[*key] != candidate_projection[*key])
        .cloned()
        .collect::<Vec<_>>();
    assert!(
        differing_fields.is_empty(),
        "different execution fields: {differing_fields:?}; frozen nodes: {}; candidate nodes: {}",
        frozen_projection["nodes"],
        candidate_projection["nodes"]
    );
    assert_eq!(
        crate::planning::execution_plan_digest(&frozen_plan).unwrap(),
        crate::planning::execution_plan_digest(&candidate_json).unwrap(),
        "evaluation-only assessment edits must not alter execution identity"
    );
    let execution_snapshot = std::fs::read(&effective_path).unwrap();
    writer.reevaluate(&candidate).unwrap();
    assert_eq!(std::fs::read(&effective_path).unwrap(), execution_snapshot);
    let active: serde_json::Value = serde_yaml::from_slice(
        &std::fs::read(writer.path().join("snapshots/evaluation-revision.yaml")).unwrap(),
    )
    .unwrap();
    let revision = active["revision_id"].as_str().unwrap();
    let revision_plan: serde_json::Value = serde_yaml::from_slice(
        &std::fs::read(
            writer
                .path()
                .join("evaluation-revisions")
                .join(revision)
                .join("evaluation-plan.yaml"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(active["evaluation_plan_digest"], revision_plan["digest"]);

    let current = evaluate_run_fresh(writer.path()).unwrap().remove(0);
    assert_eq!(
        current.execution_plan_digest,
        previous.execution_plan_digest
    );
    assert_ne!(
        current.evaluation_plan_digest,
        previous.evaluation_plan_digest
    );
    assert_eq!(current.checks["division"].value, Some(0.0));
}
/// Commit a single synthetic test observation to the run.
///
/// # Parameters
/// - `writer`: active durable run writer.
/// - `student`: student identifier receiving the attempt.
/// - `test`: frozen workflow node identifier.
/// - `outcome`: execution outcome to record.
/// - `code`: optional process exit code.
/// - `out`: raw stdout bytes.
/// - `err`: raw stderr bytes.
fn commit(
    writer: &mut RunWriter,
    student: &str,
    test: &str,
    outcome: &str,
    code: Option<i32>,
    out: &[u8],
    err: &[u8],
) {
    writer
        .commit_attempt(AttemptCommit {
            student: student.into(),
            test: test.into(),
            number: 1,
            prerequisites: vec![],
            started_at: Utc::now(),
            finished_at: Utc::now(),
            outcome: outcome.into(),
            reason_code: None,
            exit_code: code,
            standalone: false,
            signal: None,
            process_diagnostic: None,
            runner_exit_code: None,
            runner_signal: None,
            child_result: None,
            stdout: out.into(),
            stderr: err.into(),
            stdout_truncated: false,
            stderr_truncated: false,
            artifacts: vec![],
            evaluation: serde_yaml::Value::Null,
        })
        .unwrap();
}
/// Commit the passing reference observations for one student.
///
/// # Parameters
/// - `writer`: active durable run writer.
/// - `id`: student identifier receiving the fixture observations.
fn reference_student(writer: &mut RunWriter, id: &str) {
    commit(writer, id, "divide", "completed", Some(0), b"4\n", b"");
    commit(
        writer,
        id,
        "divide-by-zero",
        "completed",
        Some(99),
        b"",
        b"Division by 0\n",
    );
    commit(
        writer,
        id,
        "invalid-format",
        "completed",
        Some(1),
        b"",
        b"Incorrect parameter format\n",
    );
}
/// Evaluate and return the standard fixture student's committed results.
///
/// # Parameters
/// - `run`: run directory containing frozen plan and committed attempts.
fn student(run: &Path) -> StudentEvaluation {
    evaluate_run(run)
        .unwrap()
        .into_iter()
        .find(|e| e.student_id == "student-01")
        .unwrap()
}
/// Verify reference observations produce the expected grades and immutable commits.
#[test]
fn five_reference_rows_grade_10_9_5_8_0_and_commit_once() {
    let fixture = Fixture::new();
    let mut writer = writer(&fixture);
    for number in 1..=5 {
        let id = format!("student-{number:02}");
        let syntax = b"syntax error: unexpected end of file\n";
        commit(
            &mut writer,
            &id,
            "divide",
            "completed",
            Some(if number == 5 { 2 } else { 0 }),
            if number == 5 {
                b""
            } else if number == 3 {
                b"36\n"
            } else {
                b"4\n"
            },
            if number == 5 { syntax } else { b"" },
        );
        commit(
            &mut writer,
            &id,
            "divide-by-zero",
            "completed",
            Some(if number == 2 || number == 5 { 2 } else { 99 }),
            b"",
            if number == 5 {
                syntax
            } else {
                b"Division by 0\n"
            },
        );
        commit(
            &mut writer,
            &id,
            "invalid-format",
            "completed",
            Some(if number >= 4 { 2 } else { 1 }),
            b"",
            if number == 4 {
                b""
            } else if number == 5 {
                syntax
            } else {
                b"Incorrect parameter format\n"
            },
        );
    }
    let evaluations = evaluate_run(writer.path()).unwrap();
    assert_eq!(
        evaluations
            .iter()
            .map(|e| e.grades["final"].value.unwrap())
            .collect::<Vec<_>>(),
        [10., 9., 5., 8., 0.]
    );
    assert_eq!(
        evaluations.iter().flat_map(|e| e.checks.values()).count(),
        30
    );
    for evaluation in evaluations {
        assert!(
            evaluation
                .checks
                .values()
                .all(|c| c.state == State::Resolved && !c.evidence.is_empty())
        );
        writer.commit_evaluation(evaluation.clone()).unwrap();
        writer.commit_evaluation(evaluation.clone()).unwrap();
        let mut changed = evaluation;
        changed.grades.get_mut("final").unwrap().value = Some(123.);
        assert!(
            writer
                .commit_evaluation(changed)
                .unwrap_err()
                .contains("already committed")
        );
    }
    writer.transition(RunState::Completed, None, None).unwrap();
    let summary: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(writer.path().join("student-01.yaml")).unwrap()).unwrap();
    assert_eq!(summary["evaluation"]["checks"][0]["id"], "normal-exit");
    assert_eq!(summary["evaluation"]["grades"][0]["result"], 10.0);
    assert!(!writer.path().join("id-student-01.yaml").exists());
    assert!(
        repository::expedients(writer.path())
            .unwrap()
            .iter()
            .all(|e| !e.evaluation.is_null())
    );
}
/// Verify malformed or unavailable selected streams affect only dependent checks.
#[test]
fn only_missing_or_altered_evidence_leaves_its_checks_pending() {
    for fault in ["invalid_utf8", "truncated", "missing", "digest", "symlink"] {
        let fixture = Fixture::new();
        let mut writer = writer(&fixture);
        reference_student(&mut writer, "student-01");
        let file = writer
            .path()
            .join(repository::encode_id("student-01"))
            .join("runtime.yaml");
        let mut expedient: Expedient = serde_yaml::from_slice(&fs::read(&file).unwrap()).unwrap();
        let stream = &mut expedient.tests.get_mut("divide").unwrap()[0].stdout;
        let path = writer.path().join(&stream.path);
        use std::os::unix::fs::PermissionsExt;
        match fault {
            "truncated" => stream.truncated = true,
            "missing" => fs::remove_file(&path).unwrap(),
            "symlink" => {
                fs::remove_file(&path).unwrap();
                std::os::unix::fs::symlink("/etc/passwd", &path).unwrap();
            }
            _ => {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
                fs::write(&path, [255]).unwrap();
                if fault == "invalid_utf8" {
                    use sha2::Digest;
                    stream.bytes = 1;
                    stream.sha256 = format!("{:x}", sha2::Sha256::digest([255]));
                }
            }
        }
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&file, serde_yaml::to_string(&expedient).unwrap()).unwrap();
        let result = student(writer.path());
        assert_eq!(result.checks["normal-exit"].value, Some(1.), "{fault}");
        assert_eq!(result.checks["zero-text"].value, Some(1.));
        let division = &result.checks["division"];
        match fault {
            // The saved part still contains the expected answer.
            "truncated" => assert_eq!(division.value, Some(1.)),
            "invalid_utf8" => {
                assert_eq!(division.value, Some(0.));
                assert!(division.reasons[0].contains("not valid UTF-8"));
            }
            _ => {
                assert_eq!(division.state, State::Pending);
                assert!(!division.reasons.is_empty());
                assert_eq!(result.grades["final"].state, State::Pending);
            }
        }
    }
}
/// Verify missing submissions and operational failures keep distinct grade states.
#[test]
fn missing_work_is_preserved_and_operational_pending_takes_precedence() {
    for operational in [false, true] {
        let fixture = Fixture::new();
        let mut writer = writer(&fixture);
        commit(
            &mut writer,
            "student-01",
            "acquire-script",
            "missing",
            None,
            b"",
            b"",
        );
        for test in [
            "transfer-script",
            "divide",
            "divide-by-zero",
            "invalid-format",
        ] {
            commit(
                &mut writer,
                "student-01",
                test,
                if operational && test == "divide-by-zero" {
                    "platform_error"
                } else {
                    "blocked"
                },
                None,
                b"",
                b"",
            );
        }
        let result = student(writer.path());
        assert_eq!(result.missing_deliveries, ["script"]);
        assert_eq!(result.grades["final"].value, None);
        assert_eq!(
            result.grades["final"].state,
            if operational {
                State::Pending
            } else {
                State::MissingSubmission
            }
        );
        assert_eq!(result.checks["normal-exit"].state, State::MissingSubmission);
    }
}
/// Verify the latest retry is evaluated and a timeout of an old run remains pending.
#[test]
fn latest_retry_is_selected_and_infrastructure_timeout_stays_pending() {
    let fixture = Fixture::new();
    let mut writer = writer(&fixture);
    commit(
        &mut writer,
        "student-01",
        "divide",
        "platform_error",
        None,
        b"",
        b"I/O failure",
    );
    writer
        .commit_attempt(AttemptCommit {
            student: "student-01".into(),
            test: "divide".into(),
            number: 2,
            prerequisites: vec![],
            started_at: Utc::now(),
            finished_at: Utc::now(),
            outcome: "completed".into(),
            reason_code: None,
            exit_code: Some(0),
            standalone: false,
            signal: None,
            process_diagnostic: None,
            runner_exit_code: None,
            runner_signal: None,
            child_result: None,
            stdout: b"4\n".to_vec(),
            stderr: vec![],
            stdout_truncated: false,
            stderr_truncated: false,
            artifacts: vec![],
            evaluation: serde_yaml::Value::Null,
        })
        .unwrap();
    commit(
        &mut writer,
        "student-01",
        "divide-by-zero",
        "timed_out",
        None,
        b"",
        b"Division by 0\n",
    );
    let result = student(writer.path());
    assert_eq!(result.checks["division"].value, Some(1.));
    assert_eq!(result.checks["division"].evidence[0].attempt, 2);
    assert_eq!(result.checks["zero-status"].state, State::Pending);
    assert_eq!(result.checks["zero-text"].state, State::Pending);
}
/// Verify rubric units are normalized and fractional grade precision is preserved.
#[test]
fn grade_normalizes_rubric_units_and_keeps_fractional_precision() {
    let fixture = Fixture::new();
    let path = fixture.root.join("definition/assessment.yaml");
    let mut assessment: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    assessment["rubrics"]["correctness"]["scale"] = 20.into();
    assessment["rubrics"]["other"] = serde_yaml::from_str(
        "{calculation: weighted_sum, scale: 4, criteria: [{input: normal-exit}]}",
    )
    .unwrap();
    assessment["grades"]["final"] =
        serde_yaml::from_str("{rubrics: [correctness, other], weights: [2, 1], scale: 100}")
            .unwrap();
    fs::write(&path, serde_yaml::to_string(&assessment).unwrap()).unwrap();
    let mut writer = writer(&fixture);
    reference_student(&mut writer, "student-01");
    let result = student(writer.path());
    assert_eq!(result.rubrics["correctness"].value, Some(10.));
    assert_eq!(
        result.grades["final"].value,
        Some((0.5 * 2. + 0.25) / 3. * 100.)
    );
    fs::write(path, b"invalid live definition").unwrap();
    assert_eq!(student(writer.path()), result);
}

/// Verify pending selected evidence takes precedence over a known failed predicate.
#[test]
fn pending_selected_evidence_wins_over_a_known_mismatch() {
    let fixture = Fixture::new();
    let path = fixture.root.join("definition/assessment.yaml");
    let mut assessment: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    assessment["checks"]["normal-exit"]["tests"] =
        serde_yaml::from_str("[divide, divide-by-zero]").unwrap();
    fs::write(path, serde_yaml::to_string(&assessment).unwrap()).unwrap();
    let mut writer = writer(&fixture);
    commit(
        &mut writer,
        "student-01",
        "divide",
        "completed",
        Some(2),
        b"wrong",
        b"",
    );
    commit(
        &mut writer,
        "student-01",
        "divide-by-zero",
        "timed_out",
        None,
        b"",
        b"",
    );
    let result = student(writer.path());
    assert_eq!(result.checks["normal-exit"].state, State::Pending);
    assert_eq!(result.checks["division"].value, Some(0.));
}
/// Verify unrelated invalid UTF-8 streams do not block complete checks.
#[test]
fn irrelevant_binary_streams_do_not_hold_complete_checks_pending() {
    let fixture = Fixture::new();
    let mut writer = writer(&fixture);
    commit(
        &mut writer,
        "student-01",
        "divide",
        "completed",
        Some(0),
        b"4\n",
        &[255],
    );
    commit(
        &mut writer,
        "student-01",
        "divide-by-zero",
        "completed",
        Some(99),
        &[255],
        b"Division by 0\n",
    );
    commit(
        &mut writer,
        "student-01",
        "invalid-format",
        "completed",
        Some(1),
        &[255],
        b"Incorrect parameter format\n",
    );
    assert_eq!(student(writer.path()).grades["final"].value, Some(10.));
}

#[test]
fn offline_checks_accept_legacy_and_wrapped_bash_and_leave_runner_failures_pending() {
    use thot_core::native_test::{CHILD_RESULT_PATH, CHILD_RESULT_ROLE, ChildResult};
    let fixture = Fixture::new();
    let mut legacy = writer(&fixture);
    reference_student(&mut legacy, "student-01");
    legacy.transition(RunState::Completed, None, None).unwrap();

    fixture.configure_standalone_bash();
    legacy.reevaluate(&fixture.compile().unwrap()).unwrap();
    assert_eq!(
        student(legacy.path()).checks["zero-status"].value,
        Some(1.0)
    );

    let mut standalone = writer(&fixture);
    for (test, code, stdout, stderr) in [
        ("divide", Some(0), b"4\n".as_slice(), b"".as_slice()),
        (
            "divide-by-zero",
            Some(99),
            b"".as_slice(),
            b"Division by 0\n".as_slice(),
        ),
        (
            "invalid-format",
            Some(101),
            b"".as_slice(),
            b"Incorrect parameter format\n".as_slice(),
        ),
    ] {
        let child = ChildResult {
            schema_version: 1,
            exit_code: code,
            signal: None,
        };
        standalone
            .commit_attempt(AttemptCommit {
                student: "student-01".into(),
                test: test.into(),
                number: 1,
                prerequisites: vec![],
                started_at: Utc::now(),
                finished_at: Utc::now(),
                outcome: "completed".into(),
                reason_code: None,
                exit_code: code,
                standalone: true,
                signal: None,
                process_diagnostic: None,
                runner_exit_code: Some(0),
                runner_signal: None,
                artifacts: vec![repository::ArtifactCommit {
                    role: CHILD_RESULT_ROLE.into(),
                    source_path: CHILD_RESULT_PATH.into(),
                    bytes: serde_json::to_vec(&child).unwrap(),
                }],
                child_result: Some(child),
                stdout: stdout.into(),
                stderr: stderr.into(),
                stdout_truncated: false,
                stderr_truncated: false,
                evaluation: serde_yaml::Value::Null,
            })
            .unwrap();
    }
    standalone
        .transition(RunState::Completed, None, None)
        .unwrap();
    standalone.reevaluate(&fixture.compile().unwrap()).unwrap();
    let fresh = evaluate_run_fresh(standalone.path()).unwrap();
    let graded = fresh
        .iter()
        .find(|evaluation| evaluation.student_id == "student-01")
        .unwrap();
    assert_eq!(graded.checks["zero-status"].value, Some(1.0));
    assert_eq!(graded.checks["format-status"].value, Some(0.0));
    assert_eq!(
        graded.checks["format-status"].evidence[0].exit_code,
        Some(101)
    );
    assert_eq!(
        graded.checks["format-status"].evidence[0].runner_exit_code,
        Some(0)
    );

    let mut broken = writer(&fixture);
    broken
        .commit_attempt(AttemptCommit {
            student: "student-01".into(),
            test: "divide".into(),
            number: 1,
            prerequisites: vec![],
            started_at: Utc::now(),
            finished_at: Utc::now(),
            outcome: "platform_error".into(),
            reason_code: None,
            exit_code: None,
            standalone: true,
            signal: None,
            process_diagnostic: Some(
                "probable infrastructure error (101): interpreter missing".into(),
            ),
            runner_exit_code: Some(101),
            runner_signal: None,
            child_result: None,
            stdout: vec![],
            stderr: b"Bash unavailable\n".to_vec(),
            stdout_truncated: false,
            stderr_truncated: false,
            artifacts: vec![],
            evaluation: serde_yaml::Value::Null,
        })
        .unwrap();
    let pending = student(broken.path());
    assert_eq!(pending.checks["normal-exit"].state, State::Pending);
    assert_eq!(pending.grades["final"].state, State::Pending);
    assert!(
        pending.checks["normal-exit"]
            .reasons
            .iter()
            .any(|reason| reason.contains("attempt 1") && reason.contains("101"))
    );
    if let Some(cli) = std::env::var_os("THOT_TEST_REPLAY_CLI") {
        let run_ids = [
            legacy.status().run_id.clone(),
            standalone.status().run_id.clone(),
        ];
        drop(legacy);
        drop(standalone);
        let runtime = fixture.root.join("cli-runtime");
        std::fs::create_dir_all(runtime.join("thot")).unwrap();
        std::fs::create_dir_all(fixture.root.join(".cache/thot")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
        for run_id in run_ids {
            let output = std::process::Command::new(&cli)
                .current_dir(&fixture.root)
                .env("XDG_RUNTIME_DIR", &runtime)
                .env("HOME", &fixture.root)
                .env("XDG_CONFIG_HOME", fixture.root.join("cli-config"))
                .args(["run", "checks", &run_id])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("reevaluated checks"));
        }
    }
}

#[test]
fn old_external_result_with_a_reserved_code_is_pending_unless_it_is_expected() {
    let fixture = Fixture::new();
    let mut writer = writer(&fixture);
    commit(
        &mut writer,
        "student-01",
        "divide",
        "completed",
        Some(101),
        b"4\n",
        b"notice\n",
    );
    let mut student = repository::expedients(writer.path())
        .unwrap()
        .into_iter()
        .find(|item| item.student_id == "student-01")
        .unwrap();
    student.tests.get_mut("divide").unwrap()[0].runner_exit_code = Some(101);
    let plan = serde_json::json!({"nodes":[{"id":"divide","operation":"extern/example"}]});
    let regex = Predicate::Regex {
        field: "stdout".into(),
        pattern: regex::Regex::new("^4").unwrap(),
    };
    for (predicate, expected) in [
        (Predicate::ExitCode { equals: 0 }, None),
        (Predicate::ExitCode { equals: 101 }, Some(1.0)),
        (regex, None),
    ] {
        let rule = Check {
            name: None,
            description: None,
            tests: vec!["divide".into()],
            predicate,
        };
        let result = check(writer.path(), &plan, &student, &Value::Null, &rule, None);
        assert_eq!(result.value, expected);
    }
}

#[test]
fn cut_inside_a_character_keeps_the_text_readable() {
    let text = "café".as_bytes();
    let cut = &text[..text.len() - 1];
    assert_eq!(saved_text(cut, true), Ok("caf"));
    assert!(saved_text(cut, false).is_err());
    assert!(saved_text(b"caf\xff\xffe", true).is_err());
}

#[test]
fn unreadable_output_gives_zero_in_a_formula_mark() {
    let number = |bytes: &[u8], cut| observed_number(bytes, cut, "$.n");
    assert_eq!(number(b"{\"n\":2}", false), Ok(2.0));
    assert!(number(b"{\"n\":2", true).unwrap_err().contains("was cut"));
    assert!(number(b"no", false).unwrap_err().contains("not valid JSON"));
    assert!(number(b"{}", false).is_err());

    let fixture = Fixture::new();
    let mut writer = writer(&fixture);
    commit(
        &mut writer,
        "student-01",
        "divide",
        "completed",
        Some(0),
        b"no",
        b"",
    );
    let student = repository::expedients(writer.path()).unwrap().remove(0);
    let rule: Mark = serde_json::from_value(serde_json::json!({
        "tests":["divide"], "calculation":"formula", "formula":"n",
        "values":{"n":{"test":"divide","jsonpath":"$.n"}}
    }))
    .unwrap();
    let mark = formula_mark(writer.path(), &Value::Null, &student, &Value::Null, &rule);
    assert_eq!((mark.state, mark.value), (State::Resolved, Some(0.0)));
}

#[test]
fn minimum_rubric_gives_points_only_when_every_check_is_met() {
    let fixture = Fixture::new();
    let path = fixture.root.join("definition/assessment.yaml");
    let mut assessment: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    assessment["rubrics"]["correctness"] = serde_yaml::from_str(
        "{calculation: min, scale: 10, criteria: [{input: normal-exit}, {input: division}]}",
    )
    .unwrap();
    fs::write(&path, serde_yaml::to_string(&assessment).unwrap()).unwrap();
    for (output, expected) in [(b"4\n", 10.), (b"5\n", 0.)] {
        let mut writer = writer(&fixture);
        commit(
            &mut writer,
            "student-01",
            "divide",
            "completed",
            Some(0),
            output,
            b"",
        );
        let result = student(writer.path());
        assert_eq!(result.rubrics["correctness"].value, Some(expected));
    }
    assessment["rubrics"]["correctness"]["criteria"][0]["weight"] = 2.into();
    fs::write(&path, serde_yaml::to_string(&assessment).unwrap()).unwrap();
    assert!(fixture.compile().unwrap_err().contains("not used with min"));
}
