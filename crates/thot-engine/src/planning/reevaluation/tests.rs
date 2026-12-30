//! Grade saved runs again after moving or correcting their project.

use std::{
    fs,
    path::{Path, PathBuf},
};

use chrono::Utc;
use serde_json::{Value, json};

use super::*;
use crate::{
    planning::{prepare_reevaluation, tests::Fixture},
    sandbox_repository::on_demand::{self as repository, AttemptCommit, RunWriter, State},
};

const ROSTER: &str = "instances/demo/instance.yaml";
const ASSESSMENT: &str = "definition/assessment.yaml";

/// Build a normal result of the program of one student.
fn result(student: &str, test: &str, code: i32, stdout: &[u8], stderr: &[u8]) -> AttemptCommit {
    AttemptCommit {
        student: student.into(),
        test: test.into(),
        number: 1,
        prerequisites: vec![],
        started_at: Utc::now(),
        finished_at: Utc::now(),
        outcome: "completed".into(),
        reason_code: None,
        exit_code: Some(code),
        standalone: false,
        signal: None,
        process_diagnostic: None,
        runner_exit_code: None,
        runner_signal: None,
        child_result: None,
        stdout: stdout.into(),
        stderr: stderr.into(),
        stdout_truncated: false,
        stderr_truncated: false,
        artifacts: vec![],
        evaluation: serde_yaml::Value::Null,
    }
}

/// Save a run where `student-01` solved everything, with changes made by `edit`.
fn run(fixture: &Fixture, edit: impl Fn(&mut AttemptCommit)) -> PathBuf {
    let mut writer = repository::test_reserve(&fixture.root).unwrap();
    writer.transition(State::Validating, None, None).unwrap();
    let plan = serde_json::to_value(fixture.compile().unwrap()).unwrap();
    writer
        .freeze_value(serde_yaml::to_value(plan).unwrap())
        .unwrap();
    writer.transition(State::Running, None, None).unwrap();
    for mut attempt in [
        result("student-01", "divide", 0, b"4\n", b""),
        result("student-01", "divide-by-zero", 99, b"", b"Division by 0\n"),
        result(
            "student-01",
            "invalid-format",
            1,
            b"",
            b"Incorrect parameter format\n",
        ),
    ] {
        edit(&mut attempt);
        writer.commit_attempt(attempt).unwrap();
    }
    for evaluation in crate::grading::evaluate_run(writer.path()).unwrap() {
        writer.commit_evaluation(evaluation).unwrap();
    }
    writer.transition(State::Completed, None, None).unwrap();
    writer.path().to_owned()
}

/// Grade the run again with the current project, as `thot run checks` does.
fn regrade(fixture: &Fixture, run: &Path) -> Result<ChangeReport> {
    let mut writer = RunWriter::reopen_for_test(run)?;
    writer.require_regradable()?;
    let candidate = prepare_reevaluation(
        &writer.project()?,
        true,
        writer.status().group.as_deref(),
        fixture.installation(),
        &crate::recovery::frozen(run)?,
    )?;
    writer.reevaluate(&candidate)
}

fn locations(changes: &[PlanChange]) -> Vec<&str> {
    changes
        .iter()
        .map(|change| change.location.as_str())
        .collect()
}

/// Return the folder of the active regrading.
fn revision(run: &Path) -> PathBuf {
    let active = repository::active_evaluation_revision(run)
        .unwrap()
        .unwrap();
    run.join("evaluation-revisions").join(active.revision_id)
}

/// Return the grades that the professor imports in Moodle.
fn reported_grades(project: &Path) -> String {
    let output = project.join("outputs");
    let arguments = ["grades", "--all", "--output-dir", output.to_str().unwrap()];
    thot_reporting::handle(project, &arguments.map(str::to_owned)).unwrap();
    fs::read_to_string(output.join("moodle_grades.csv")).unwrap()
}

fn final_grade(run: &Path, student: &str) -> Option<f64> {
    crate::grading::evaluate_run(run)
        .unwrap()
        .into_iter()
        .find(|evaluation| evaluation.student_id == student)
        .unwrap()
        .grades["final"]
        .value
}

/// Call `check` with every YAML and JSON file below `folder`.
fn saved_files(folder: &Path, check: &mut impl FnMut(&Path, &str)) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            saved_files(&path, check);
        } else if path
            .extension()
            .is_some_and(|kind| kind == "yaml" || kind == "json" || kind == "log")
        {
            check(&path, &fs::read_to_string(&path).unwrap());
        }
    }
}

fn absolute_text(value: &serde_yaml::Value) -> Option<String> {
    use serde_yaml::Value;
    match value {
        Value::String(text) => text.starts_with('/').then(|| text.clone()),
        Value::Sequence(items) => items.iter().find_map(absolute_text),
        Value::Mapping(fields) => fields
            .iter()
            .find_map(|(key, value)| absolute_text(key).or_else(|| absolute_text(value))),
        _ => None,
    }
}

#[test]
fn saved_run_contains_no_absolute_path() {
    let fixture = Fixture::new();
    let run = run(&fixture, |_| {});
    regrade(&fixture, &run).unwrap();
    let root = fixture.root.to_str().unwrap();
    let mut files = 0;
    saved_files(&run, &mut |path, text| {
        files += 1;
        assert!(!text.contains(root), "{}: {text}", path.display());
        if path.extension().is_some_and(|kind| kind != "log") {
            let value = serde_yaml::from_str(text).unwrap();
            assert_eq!(absolute_text(&value), None, "{}", path.display());
        }
    });
    assert!(files > 20, "only {files} files were checked");
}

#[test]
fn moved_project_can_be_reported_and_regraded() {
    let mut fixture = Fixture::new();
    let run = run(&fixture, |_| {});
    let before = fixture.root.clone();
    let run_id = run.file_name().unwrap().to_owned();
    fixture.move_to(before.with_extension("moved"));
    assert!(!before.exists());

    let run = fixture.root.join("runs").join(run_id);
    assert!(reported_grades(&fixture.root).contains("Ada Example,student-01,,10"));
    fixture.replace(ROSTER, "Ada Example", "Ada Corrected");
    fixture.replace(ASSESSMENT, "equals: 99", "equals: 98");
    regrade(&fixture, &run).unwrap();
    let grade = final_grade(&run, "student-01").unwrap();
    assert!(grade < 10.0, "the new rule was not used: {grade}");
    let report = reported_grades(&fixture.root);
    assert!(report.contains("Ada Corrected,student-01,,"), "{report}");
    assert!(!report.contains("Ada Example"), "{report}");
}

#[test]
fn changed_email_is_accepted_and_recorded() {
    let fixture = Fixture::new();
    fixture.replace(
        ROSTER,
        "name: Ada Example",
        "name: Ada Example, email: wrong@example.test",
    );
    let run = run(&fixture, |_| {});
    fixture.replace(ROSTER, "wrong@example.test", "right@example.test");
    let changes = regrade(&fixture, &run).unwrap();
    assert_eq!(locations(&changes.accepted), ["students.student-01.email"]);
    assert_eq!(final_grade(&run, "student-01"), Some(10.0));

    let roster = fs::read_to_string(revision(&run).join("roster.yaml")).unwrap();
    assert!(roster.contains("right@example.test"));
    let recorded = fs::read_to_string(revision(&run).join("changes.yaml")).unwrap();
    assert!(recorded.contains("students.student-01.email"));
    assert!(!recorded.contains("example.test"), "{recorded}");
    assert!(reported_grades(&fixture.root).contains("right@example.test"));
}

#[test]
fn changed_test_parameter_blocks_and_names_the_test() {
    let fixture = Fixture::new();
    let run = run(&fixture, |_| {});
    fixture.replace(ASSESSMENT, r#"["12", "3"]"#, r#"["12", "4"]"#);
    fixture.replace(
        ROSTER,
        "file:student-01/divide.sh",
        "file:student-01/other.sh",
    );
    let error = regrade(&fixture, &run).unwrap_err();
    // Every blocking change is listed, not only the first one.
    assert!(error.contains("tests.divide.parameters: "), "{error}");
    assert!(
        error.contains("students.student-01.deliveries.script: "),
        "{error}"
    );
    assert!(
        !run.join("evaluation-revisions").exists(),
        "nothing is saved"
    );
}

#[test]
fn new_test_is_named_even_if_its_operation_was_not_saved() {
    let fixture = Fixture::new();
    let run = run(&fixture, |_| {});
    fixture.replace(
        ASSESSMENT,
        "checks:\n",
        "      - id: ports\n        test: network/nmap\n        parameters: {target: x}\nchecks:\n",
    );
    let error = regrade(&fixture, &run).unwrap_err();
    assert!(error.contains("tests.ports: the test is new"), "{error}");
}

#[test]
fn timeout_change_blocks_only_when_that_test_timed_out() {
    let fixture = Fixture::new();
    let run = run(&fixture, |attempt| {
        if attempt.test == "divide" {
            attempt.outcome = "timed_out".into();
            attempt.reason_code = Some(ReasonCode::TestTimeout);
        }
    });
    let limit = |test: &str| {
        fixture.replace(
            ASSESSMENT,
            &format!("- id: {test}\n"),
            &format!("- id: {test}\n        timeout_seconds: 7\n"),
        );
    };
    limit("divide-by-zero");
    let changes = regrade(&fixture, &run).unwrap();
    assert_eq!(
        locations(&changes.accepted),
        ["tests.divide-by-zero.timeout_seconds"]
    );
    limit("divide");
    let error = regrade(&fixture, &run).unwrap_err();
    assert!(error.contains("tests.divide.timeout_seconds: "), "{error}");
    assert!(!error.contains("divide-by-zero"), "{error}");
}

#[test]
fn output_limit_change_blocks_only_when_saved_output_is_affected() {
    let fixture = Fixture::new();
    let run = run(&fixture, |attempt| {
        attempt.stdout_truncated = attempt.test == "divide";
    });
    let set = |test: &str, limit: &str| {
        fixture.replace(
            ASSESSMENT,
            &format!("- id: {test}\n"),
            &format!("- id: {test}\n        {limit}\n"),
        );
    };
    set("invalid-format", "stderr_bytes: 20000");
    assert_eq!(
        locations(&regrade(&fixture, &run).unwrap().accepted),
        ["tests.invalid-format.stderr_bytes"]
    );
    set("divide", "stdout_bytes: 20000");
    set("divide-by-zero", "stderr_bytes: 3");
    let error = regrade(&fixture, &run).unwrap_err();
    assert!(
        error.contains("tests.divide.stdout_bytes: the saved output of a student was cut"),
        "{error}"
    );
    assert!(
        error
            .contains("tests.divide-by-zero.stderr_bytes: the saved output of a student is longer"),
        "{error}"
    );
    assert!(!error.contains("invalid-format"), "{error}");
}

#[test]
fn text_shown_to_the_professor_can_change_without_running_tests() {
    let fixture = Fixture::new();
    let run = run(&fixture, |_| {});
    fixture.replace(
        ASSESSMENT,
        "- id: divide\n",
        "- id: divide\n        stdout_grep: '[0-9]'\n        stderr_max_bytes: 10\n",
    );
    assert_eq!(
        locations(&regrade(&fixture, &run).unwrap().accepted),
        ["tests.divide.stdout_grep", "tests.divide.stderr_max_bytes"]
    );
}

#[test]
fn run_saved_before_the_limits_of_the_shown_text_reports_no_changes() {
    let old = json!({"nodes":[{"id":"t", "settings":{"retries":0}}]});
    let new = json!({"nodes":[{"id":"t", "settings":{
        "retries":0, "stdout_max_bytes":1024, "stderr_max_bytes":1024
    }}]});
    let mut report = ChangeReport::default();
    compare_tests(&old, &new, &[], &mut report).unwrap();
    assert!(report.accepted.is_empty() && report.blocking.is_empty());
}

#[test]
fn late_student_is_listed_as_not_executed() {
    let fixture = Fixture::new();
    let run = run(&fixture, |_| {});
    let original = fs::read_to_string(fixture.root.join(ROSTER)).unwrap();
    fixture.replace(
        ROSTER,
        "assignments:\n",
        "  - {student_id: late, name: Late Example}\nassignments:\n  - student_id: late\n    resources: {script: {source: submissions, locator: \"file:late/divide.sh\"}}\n",
    );
    fixture.replace(
        ROSTER,
        "  - {student_id: \"student-05\", name: Eli Example}\n",
        "",
    );
    fixture.replace(
        ROSTER,
        "  - student_id: \"student-05\"\n    resources: {script: {source: submissions, locator: \"file:student-05/divide.sh\"}}",
        "",
    );
    let changes = regrade(&fixture, &run).unwrap();
    assert_eq!(
        locations(&changes.accepted),
        ["students.late", "students.student-05"]
    );
    let grades = reported_grades(&fixture.root);
    assert!(grades.contains("Late Example,late,,\r\n"), "{grades}");
    assert!(!grades.contains("student-05"), "{grades}");
    assert_eq!(final_grade(&run, "student-01"), Some(10.0));

    // A student who comes back still has the saved results.
    fs::write(fixture.root.join(ROSTER), original).unwrap();
    assert!(regrade(&fixture, &run).unwrap().accepted.is_empty());
    assert!(reported_grades(&fixture.root).contains("student-05"));
}

#[test]
fn grading_uses_properties_from_the_active_revision() {
    let fixture = Fixture::new();
    fixture.replace(
        ROSTER,
        "name: Ada Example",
        "name: Ada Example, properties: {code: \"98\", note: old}",
    );
    fixture.replace(
        ASSESSMENT,
        "equals: 99",
        "equals: $.student.properties.code",
    );
    let run = run(&fixture, |_| {});
    let before = final_grade(&run, "student-01").unwrap();
    assert!(before < 10.0);
    fixture.replace(ROSTER, "code: \"98\", note: old", "code: \"99\", note: new");
    let changes = regrade(&fixture, &run).unwrap();
    assert_eq!(
        locations(&changes.accepted),
        [
            "students.student-01.properties.code",
            "students.student-01.properties.note"
        ]
    );
    assert_eq!(final_grade(&run, "student-01"), Some(10.0));
}

#[test]
fn property_given_to_a_test_blocks_only_students_with_results() {
    let plan = |address: &str| {
        let student = |id| json!({"student_id":id, "properties":{"ip":address}});
        json!({
            "nodes":[{"id":"web", "parameters":{"url":{"student_property":"ip"}}}],
            "students":[student("ana"), student("ben")],
        })
    };
    let fixture = Fixture::new();
    let run = run(&fixture, |_| {});
    let mut ana = repository::expedients(&run).unwrap().remove(0);
    let attempts = ana.tests.remove("divide").unwrap();
    ana.student_id = "ana".into();
    ana.tests.insert("web".into(), attempts);
    let changes = reevaluation_changes(&plan("10.0.0.1"), &plan("10.0.0.2"), &[ana]).unwrap();
    assert_eq!(locations(&changes.blocking), ["students.ana.properties.ip"]);
    assert_eq!(locations(&changes.accepted), ["students.ben.properties.ip"]);
    let shown: Value = serde_json::to_value(&changes).unwrap();
    assert!(!shown.to_string().contains("10.0.0"), "{shown}");
}

#[test]
fn older_run_format_is_refused_with_instructions() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let run = run(&fixture, |_| {});
    for (file, version, older) in [
        (
            "snapshots/effective-plan.yaml",
            "run-plan/v4",
            "run-plan/v3",
        ),
        ("status.yaml", "status/v3", "status/v2"),
    ] {
        let path = run.join(file);
        let saved = fs::read_to_string(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&path, saved.replacen(version, older, 1)).unwrap();
        let error = regrade(&fixture, &run).unwrap_err();
        for expected in [
            "was saved by another version of Thot",
            "Use the version of Thot that created it",
            older,
        ] {
            assert!(error.contains(expected), "{error}");
        }
        fs::write(&path, saved).unwrap();
    }
    regrade(&fixture, &run).unwrap();
}

#[test]
fn cancelled_run_is_not_graded_again() {
    let fixture = Fixture::new();
    let mut writer = repository::test_reserve(&fixture.root).unwrap();
    writer.transition(State::Validating, None, None).unwrap();
    let plan = serde_json::to_value(fixture.compile().unwrap()).unwrap();
    writer
        .freeze_value(serde_yaml::to_value(plan).unwrap())
        .unwrap();
    writer.transition(State::Cancelled, None, None).unwrap();
    let run = writer.path().to_owned();
    drop(writer);
    let error = regrade(&fixture, &run).unwrap_err();
    assert!(error.contains("use thot run retry"), "{error}");
}
