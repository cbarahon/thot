use super::*;
use crate::{
    planning::tests::Fixture,
    sandbox_repository::on_demand::{AttemptCommit, NodeProgress, RunWriter, State},
};
use chrono::Utc;
use std::os::unix::fs::PermissionsExt;
fn writer(f: &Fixture) -> RunWriter {
    let mut writer = repository::test_reserve(&f.root).unwrap();
    writer.transition(State::Validating, None).unwrap();
    writer
        .freeze_value(
            serde_yaml::to_value(serde_json::to_value(f.compile().unwrap()).unwrap()).unwrap(),
        )
        .unwrap();
    writer.transition(State::Running, None).unwrap();
    writer
}
#[test]
fn interrupted_acquisition_reuses_verified_bytes_and_exhausts_recovery_budget() {
    let f = Fixture::new();
    let mut writer = writer(&f);
    let source = f
        .root
        .join("instances/demo/deliveries/student-01/divide.sh");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, b"original").unwrap();
    writer
        .node(
            "student-01",
            "acquire-script",
            NodeProgress {
                started_at: Some(Utc::now()),
                attempt: 1,
                eligible: true,
                reason: None,
            },
        )
        .unwrap();
    let acquired = writer
        .acquire(
            "student-01",
            "acquire-script",
            "script",
            "submissions",
            1,
            1000,
        )
        .unwrap();
    writer.unfinished("interrupted", false).unwrap();
    let checkpoint = history(writer.path()).unwrap();
    let student = &checkpoint.students["student-01"];
    assert_eq!(student.tests["acquire-script"][0].outcome, "interrupted");
    assert_eq!(checkpoint.committed, 1);
    fs::write(&source, b"changed original").unwrap();
    assert_eq!(
        retained(writer.path(), student).unwrap()["script"]["sha256"],
        acquired["sha256"]
    );
    let path = Path::new(acquired["path"].as_str().unwrap());
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(path, b"damaged").unwrap();
    assert!(
        retained(writer.path(), student)
            .unwrap_err()
            .contains("originals will not be substituted")
    );
    assert_eq!(fs::read(source).unwrap(), b"changed original");
    assert!(!writer.recovery_restart(1).unwrap());
    assert!(writer.recovery_restart(1).unwrap());
}
#[test]
fn frozen_identity_and_exact_approval_are_required() {
    let f = Fixture::new();
    let writer = writer(&f);
    let mut plan = frozen(writer.path()).unwrap();
    verify_tools(&plan).unwrap();
    approved(writer.path(), &plan).unwrap();
    plan["plan"]["risks"] = serde_json::json!(["student-network"]);
    assert!(approved(writer.path(), &plan).is_err());
    let path = writer.path().join("snapshots/approvals.yaml");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let mut approval = control::Authorization {
        version: 1,
        run_id: writer.status().run_id.clone(),
        digest: plan["digest"].as_str().unwrap().into(),
        risks: vec!["student-network".into()],
        approve: false,
    };
    fs::write(&path, serde_yaml::to_string(&approval).unwrap()).unwrap();
    assert!(approved(writer.path(), &plan).is_err());
    approval.approve = true;
    fs::write(&path, serde_yaml::to_string(&approval).unwrap()).unwrap();
    approved(writer.path(), &plan).unwrap();
    approval.risks.clear();
    fs::write(&path, serde_yaml::to_string(&approval).unwrap()).unwrap();
    assert!(approved(writer.path(), &plan).is_err());
    let path = writer.path().join("snapshots/effective-plan.yaml");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(path, serde_yaml::to_string(&plan).unwrap()).unwrap();
    assert!(frozen(writer.path()).unwrap_err().contains("digest"));
}
fn commit(w: &mut RunWriter, number: u32, outcome: &str, stdout: &[u8]) {
    w.commit_attempt(AttemptCommit {
        student: "student-01".into(),
        test: "divide".into(),
        number,
        prerequisites: vec![],
        started_at: Utc::now(),
        finished_at: Utc::now(),
        outcome: outcome.into(),
        exit_code: (outcome == "completed").then_some(0),
        stdout: stdout.into(),
        stderr: vec![],
        stdout_truncated: false,
        stderr_truncated: false,
        evaluation: serde_yaml::Value::Null,
    })
    .unwrap();
}
#[test]
fn recovery_resolves_pending_checks_without_repeating_committed_judgments() {
    let f = Fixture::new();
    let mut writer = writer(&f);
    commit(&mut writer, 1, "interrupted", b"");
    let evaluate = |path: &Path| {
        crate::grading::evaluate_run(path)
            .unwrap()
            .into_iter()
            .find(|e| e.student_id == "student-01")
            .unwrap()
    };
    let pending = evaluate(writer.path());
    writer.commit_evaluation(pending).unwrap();
    commit(&mut writer, 2, "completed", b"4\n");
    let resolved = evaluate(writer.path());
    assert_eq!(resolved.checks["division"].value, Some(1.));
    writer.commit_evaluation(resolved.clone()).unwrap();
    commit(&mut writer, 3, "completed", b"wrong");
    let locked = evaluate(writer.path());
    assert_eq!(locked.checks["division"], resolved.checks["division"]);
    assert_eq!(locked.checks["division"].evidence[0].attempt, 2);
}

#[test]
fn symlinked_runtime_is_rejected_before_loading_a_manifest() {
    let f = Fixture::new();
    let run = f.root.join("run_test");
    fs::create_dir(&run).unwrap();
    let foreign = f.root.join("foreign");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("sentinel"), b"unowned").unwrap();
    std::os::unix::fs::symlink(&foreign, run.join("runtime")).unwrap();
    assert!(verify_runtime(&run).unwrap_err().contains("preserved"));
    assert_eq!(fs::read(foreign.join("sentinel")).unwrap(), b"unowned");
}
