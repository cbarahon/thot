//! Purpose: Validate frozen-plan recovery, retained acquisitions, and cleanup safeguards.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-14.

use super::*;
use crate::{
    planning::tests::Fixture,
    sandbox_repository::on_demand::{Attempt, AttemptCommit, NodeProgress, RunWriter, State},
};
use chrono::Utc;
use std::os::unix::fs::PermissionsExt;

/// Verify that recovery reimports a committed VM when unfinished dependent work needs it.
#[test]
fn resume_rebuilds_committed_import_for_outstanding_descendant() {
    let nodes = crate::test_plan::nodes(serde_json::json!([
        {"id":"import","operation":"libvirt/import_ova","requires":[]},
        {"id":"inventory","operation":"ova/inspect_disks","requires":[{"test":"import"}]},
        {"id":"root","operation":"libguestfs/linux_rootfs_info","requires":[{"test":"inventory"}]}
    ]));
    let now = Utc::now();
    let student = Expedient {
        nodes: Default::default(),
        schema_version: "thot.expedient/v1".into(),
        student_id: "student-01".into(),
        name: "Student 01".into(),
        email: None,
        assignment: serde_yaml::Value::Null,
        availability: Default::default(),
        tests: [(
            "import".into(),
            vec![Attempt {
                number: 1,
                prerequisites: vec![],
                started_at: now,
                finished_at: now,
                outcome: "completed".into(),
                reason_code: None,
                exit_code: Some(0),
                signal: None,
                process_diagnostic: None,
                runner_exit_code: None,
                runner_signal: None,
                child_result: None,
                stdout: repository::Stream {
                    path: String::new(),
                    bytes: 0,
                    truncated: false,
                    sha256: String::new(),
                },
                stderr: repository::Stream {
                    path: String::new(),
                    bytes: 0,
                    truncated: false,
                    sha256: String::new(),
                },
                artifacts: vec![],
                evaluation: serde_yaml::Value::Null,
            }],
        )]
        .into_iter()
        .collect(),
        evaluation: serde_yaml::Value::Null,
    };
    assert_eq!(
        resume_steps(&nodes, "student-01", Some(&student), None).unwrap(),
        vec![
            ResumeStep::RebuildWorkspace,
            ResumeStep::Execute,
            ResumeStep::Execute
        ]
    );
}

/// Verify that a completed import remains reusable when all dependent work is committed.
#[test]
fn resume_reuses_import_when_no_dependent_work_remains() {
    let nodes = crate::test_plan::nodes(serde_json::json!([
        {"id":"import","operation":"libvirt/import_ova","requires":[]},
        {"id":"inventory","operation":"ova/inspect_disks","requires":[{"test":"import"}]}
    ]));
    let mut student = Expedient {
        nodes: Default::default(),
        schema_version: "thot.expedient/v1".into(),
        student_id: "student-01".into(),
        name: "Student 01".into(),
        email: None,
        assignment: serde_yaml::Value::Null,
        availability: Default::default(),
        tests: Default::default(),
        evaluation: serde_yaml::Value::Null,
    };
    for id in ["import", "inventory"] {
        let now = Utc::now();
        student.tests.insert(
            id.into(),
            vec![Attempt {
                number: 1,
                prerequisites: vec![],
                started_at: now,
                finished_at: now,
                outcome: "completed".into(),
                reason_code: None,
                exit_code: Some(0),
                signal: None,
                process_diagnostic: None,
                runner_exit_code: None,
                runner_signal: None,
                child_result: None,
                stdout: repository::Stream {
                    path: String::new(),
                    bytes: 0,
                    truncated: false,
                    sha256: String::new(),
                },
                stderr: repository::Stream {
                    path: String::new(),
                    bytes: 0,
                    truncated: false,
                    sha256: String::new(),
                },
                artifacts: vec![],
                evaluation: serde_yaml::Value::Null,
            }],
        );
    }
    assert_eq!(
        resume_steps(&nodes, "student-01", Some(&student), None).unwrap(),
        vec![ResumeStep::Reuse; 2]
    );
}
/// Create a run with a frozen fixture plan in the running state.
///
/// # Parameters
/// - `f`: plan fixture that owns the temporary run directory.
fn writer(f: &Fixture) -> RunWriter {
    let mut plan = f.compile().unwrap();
    plan.set_image(crate::planning::tests::test_image())
        .unwrap();
    let mut writer = repository::test_reserve(&f.root).unwrap();
    writer.transition(State::Validating, None, None).unwrap();
    writer
        .freeze_value(serde_yaml::to_value(serde_json::to_value(plan).unwrap()).unwrap())
        .unwrap();
    writer.transition(State::Running, None, None).unwrap();
    writer
}

/// Verify that recovery rejects an ownership record from a different provider before dispatch.
#[test]
fn reconcile_rejects_resource_from_provider_outside_verified_plan() {
    let f = Fixture::new();
    let writer = writer(&f);
    let resource = serde_json::json!({
        "run_id": writer.status().run_id,
        "project_id": "bash-hello-world",
        "platform_id": "alpine",
        "provider": "kvm-debian",
        "share_identity": null,
        "student_id": "student-01",
        "domain": "foreign-domain",
        "uuid": "foreign-uuid",
        "overlay": "foreign/overlay.qcow2",
        "baseline": "foreign/baseline.qcow2",
        "cache_key": "foreign-cache",
        "cache_lease": "foreign/lease.json",
        "seed": "foreign/seed.iso",
        "state": "active"
    });
    let manifest_path = writer.path().join("runtime/ownership.yaml");
    let mut manifest: Value = serde_yaml::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest["resources"] = serde_json::json!([resource]);
    fs::set_permissions(&manifest_path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&manifest_path, serde_yaml::to_string(&manifest).unwrap()).unwrap();

    let error = reconcile(
        &crate::providers::ProviderRegistry,
        writer.path(),
        &f.root.join("cache"),
        &mut NoopOwnership,
    )
    .unwrap_err();

    assert!(error.contains("does not match the verified frozen plan"));
}

struct NoopOwnership;

impl Ownership for NoopOwnership {
    /// Accept a test ownership update without writing persistent state.
    fn commit(&mut self, _resource: &OwnedResource) -> std::result::Result<(), String> {
        Ok(())
    }
}
#[test]
/// Verify that interrupted acquisition resumes from retained bytes and obeys its retry budget.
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
        .acquire(&crate::sandbox_repository::on_demand::AcquireRequest {
            student: "student-01",
            test: "acquire-script",
            delivery: "script",
            source: "submissions",
            attempt: 1,
            timeout_ms: 1000,
            cancel: Default::default(),
        })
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

/// Verify that cleanup removes only an owned empty runtime share parent.
///
/// # Parameters
/// This test takes no parameters.
#[test]
fn cleanup_removes_empty_share_parent_and_preserves_nonempty_directory() {
    let root = std::env::temp_dir().join(format!("thot-recovery-shares-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let empty = root.join("empty");
    std::fs::create_dir(&empty).unwrap();

    remove_empty_owned_directory(&empty).unwrap();
    assert!(!empty.exists());

    let nonempty = root.join("nonempty");
    std::fs::create_dir(&nonempty).unwrap();
    std::fs::write(nonempty.join("resource"), b"still owned").unwrap();
    assert!(remove_empty_owned_directory(&nonempty).is_err());
    assert!(nonempty.join("resource").exists());

    std::fs::remove_dir_all(root).unwrap();
}
#[test]
/// Verify frozen identity and exact risk approval before a run may resume.
fn frozen_identity_and_exact_approval_are_required() {
    let f = Fixture::new();
    let writer = writer(&f);
    let saved = frozen(writer.path()).unwrap();
    let asking = |risk: &str| {
        let mut document = saved.document().clone();
        document["plan"]["risks"] = serde_json::json!([risk]);
        SavedPlan::new(document).unwrap()
    };
    verify_tools(&saved.plan, f.catalog(), writer.path()).unwrap();
    approved(writer.path(), &saved).unwrap();
    let plan = asking("student-network");
    assert!(approved(writer.path(), &plan).is_err());
    let path = writer.path().join("snapshots/approvals.yaml");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let mut approval = control::Authorization {
        version: 1,
        run_id: writer.status().run_id.clone(),
        digest: plan.digest().into(),
        risks: vec!["student-network".into()],
        approve: false,
    };
    fs::write(&path, serde_yaml::to_string(&approval).unwrap()).unwrap();
    assert!(approved(writer.path(), &plan).is_err());
    approval.approve = true;
    fs::write(&path, serde_yaml::to_string(&approval).unwrap()).unwrap();
    approved(writer.path(), &plan).unwrap();
    let plan = asking("student-internet");
    assert!(approved(writer.path(), &plan).is_err());
    approval.risks = vec!["student-internet".into()];
    fs::write(&path, serde_yaml::to_string(&approval).unwrap()).unwrap();
    approved(writer.path(), &plan).unwrap();
    approval.risks.clear();
    fs::write(&path, serde_yaml::to_string(&approval).unwrap()).unwrap();
    assert!(approved(writer.path(), &plan).is_err());
    let path = writer.path().join("snapshots/effective-plan.yaml");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(path, serde_yaml::to_string(plan.document()).unwrap()).unwrap();
    assert!(frozen(writer.path()).unwrap_err().contains("digest"));
}
/// Commit a synthetic observation for repository and recovery tests.
///
/// # Parameters
/// - `w`: run writer receiving the durable observation.
/// - `number`: logical attempt number.
/// - `outcome`: attempt outcome to persist.
/// - `stdout`: exact raw stdout bytes for the attempt.
fn commit(w: &mut RunWriter, number: u32, outcome: &str, stdout: &[u8]) {
    w.commit_attempt(AttemptCommit {
        student: "student-01".into(),
        test: "divide".into(),
        number,
        prerequisites: vec![],
        started_at: Utc::now(),
        finished_at: Utc::now(),
        outcome: outcome.into(),
        reason_code: None,
        exit_code: (outcome == "completed").then_some(0),
        standalone: false,
        signal: None,
        process_diagnostic: None,
        runner_exit_code: None,
        runner_signal: None,
        child_result: None,
        stdout: stdout.into(),
        stderr: vec![],
        stdout_truncated: false,
        stderr_truncated: false,
        artifacts: vec![],
        evaluation: serde_yaml::Value::Null,
    })
    .unwrap();
}
#[test]
/// Verify that recovery resolves pending checks without repeating committed judgments.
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
/// Verify that a symlinked runtime is rejected without touching its foreign target.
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

#[test]
fn restarted_engine_keeps_the_student_selection() {
    let f = Fixture::new();
    let chosen = vec!["student-02".to_owned()];
    let mut writer = repository::test_reserve(&f.root).unwrap();
    writer.transition(State::Validating, None, None).unwrap();
    let plan = serde_json::to_value(f.compile_for(&chosen).unwrap()).unwrap();
    writer
        .freeze_value(serde_yaml::to_value(plan).unwrap())
        .unwrap();
    writer.transition(State::Running, None, None).unwrap();
    let run = writer.path().to_owned();
    drop(writer);

    // A restarted engine reads only what was saved.
    let plan = frozen(&run).unwrap();
    assert_eq!(plan.plan.selection, chosen);
    assert_eq!(plan.plan.students.len(), 1);
    let students = history(&run).unwrap().students;
    assert_eq!(students.into_keys().collect::<Vec<_>>(), chosen);
    let whole_class = crate::test_plan::plan(serde_json::json!({}));
    assert!(whole_class.selection.is_empty());
}
