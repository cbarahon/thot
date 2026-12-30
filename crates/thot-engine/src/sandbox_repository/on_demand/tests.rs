use super::*;
use super::{evidence::reported_exit_code, summary::evaluation_section_summary};

#[test]
fn public_evaluation_results_contain_only_numeric_values() {
    let definition = serde_yaml::from_str::<serde_yaml::Value>(
        "checks: {c: {tests: [t]}}\nmarks: {m: {tests: [t]}}\nrubrics: {r: {criteria: []}}\ngrades: {g: {rubrics: []}}",
    )
    .unwrap();
    let evaluation = serde_yaml::from_str::<serde_yaml::Value>(
        "checks: {c: {state: resolved, value: 1.0, reasons: [], evidence: [private]}}\nmarks: {m: {state: pending, value: null, reasons: [missing], evidence: []}}\nrubrics: {r: {state: resolved, value: 6.5, scale: 8, reasons: [], evidence: []}}\ngrades: {g: {state: resolved, value: 9.0, scale: 10, reasons: [], evidence: []}}",
    )
    .unwrap();

    for (section, operation) in [
        ("checks", "exit_code"),
        ("marks", ""),
        ("rubrics", "weighted_sum"),
        ("grades", "weighted_avg"),
    ] {
        let summary = evaluation_section_summary(section, operation, &definition, &evaluation);
        assert!(summary[0]["result"].is_number() || summary[0]["result"].is_null());
        assert!(summary[0]["result"]["state"].is_null());
        assert!(summary[0]["result"]["evidence"].is_null());
    }
    assert_eq!(
        evaluation_section_summary("checks", "exit_code", &definition, &evaluation)[0]["result"],
        1.0
    );
    assert!(
        evaluation_section_summary("marks", "", &definition, &evaluation)[0]["result"].is_null()
    );
}

#[test]
fn expedients_loads_summaries_named_with_plain_student_ids() {
    let fixture = Fixture::new();
    let writer = fixture.writer();
    let student = Expedient {
        nodes: BTreeMap::new(),
        schema_version: "thot.expedient/v2".into(),
        student_id: "s01".into(),
        name: "Student".into(),
        email: None,
        assignment: serde_yaml::Value::Null,
        availability: BTreeMap::new(),
        tests: BTreeMap::new(),
        evaluation: serde_yaml::Value::Null,
    };
    writer
        .yaml(
            "s01.yaml",
            &serde_json::json!({"student": {"student_id": "s01"}}),
        )
        .unwrap();
    directory(&writer.path().join("id-s01")).unwrap();
    writer.yaml("id-s01/runtime.yaml", &student).unwrap();

    let records = expedients(writer.path()).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].student_id, "s01");
}

/// Confirms only infrastructure outcomes retain a null exit code.
#[test]
fn every_non_infrastructure_outcome_has_a_nonzero_exit_code() {
    assert_eq!(reported_exit_code("completed", Some(0)), Some(0));
    assert_eq!(reported_exit_code("completed", None), Some(0));
    assert_eq!(reported_exit_code("timed_out", None), Some(124));
    assert_eq!(reported_exit_code("cancelled", None), Some(130));
    assert_eq!(reported_exit_code("platform_error", None), None);
}

/// Ensure canonical planner source kinds reach the matching acquisition branch.
///
/// # Parameters
/// This test takes no parameters.
#[test]
fn canonical_drive_source_uses_drive_acquisition_dispatch() {
    let source = |kind: &str| {
        serde_json::from_value::<Source>(serde_json::json!({
            "kind":kind, "path":"deliveries", "folder_url":"https://example.invalid/folder"
        }))
    };
    assert!(matches!(source("drive").unwrap(), Source::Drive { .. }));
    assert!(matches!(source("gdrive").unwrap(), Source::Drive { .. }));
    assert!(matches!(source("local").unwrap(), Source::Local { .. }));
    assert!(source("unknown").is_err());
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("thot-store-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn writer(&self) -> RunWriter {
        RunWriter::reserve(&self.0, Some("demo"), Utc::now()).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn commit() -> AttemptCommit {
    let now = DateTime::parse_from_rfc3339("2026-12-12T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    AttemptCommit {
        student: "../status/ñ".into(),
        test: "divide".into(),
        number: 1,
        prerequisites: vec![],
        started_at: now,
        finished_at: now,
        outcome: "completed".into(),
        reason_code: None,
        exit_code: Some(99),
        standalone: false,
        signal: None,
        process_diagnostic: None,
        runner_exit_code: None,
        runner_signal: None,
        child_result: None,
        stdout: vec![0, 255, 1],
        stderr: b"Division by 0\n".to_vec(),
        stdout_truncated: true,
        stderr_truncated: false,
        artifacts: vec![],
        evaluation: serde_yaml::Value::Null,
    }
}
fn running(writer: &mut RunWriter) {
    writer.transition(State::Validating, None, None).unwrap();
    let plan = serde_json::json!({"plan":{"nodes":[{"id":"divide","operation":"bash/run"},{"id":"independent","operation":"bash/run"}],"evaluation":{}}});
    let plan = crate::test_plan::document(plan);
    writer.yaml("snapshots/effective-plan.yaml", &plan).unwrap();
    writer
        .yaml(
            "snapshots/evaluation-plan.yaml",
            &crate::planning::evaluation_plan_snapshot(&plan).unwrap(),
        )
        .unwrap();
    writer
        .yaml("snapshots/definition.yaml", &serde_json::json!({}))
        .unwrap();
    let encoded = encode_id(&commit().student);
    directory(&writer.path().join(&encoded)).unwrap();
    writer
        .yaml(
            &format!("{encoded}.yaml"),
            &serde_json::json!({"student": {"student_id": commit().student}}),
        )
        .unwrap();
    writer
        .yaml(
            &format!("{encoded}/runtime.yaml"),
            &Expedient {
                nodes: BTreeMap::new(),
                schema_version: "thot.expedient/v1".into(),
                student_id: commit().student,
                name: String::new(),
                email: None,
                assignment: serde_yaml::Value::Null,
                availability: BTreeMap::new(),
                tests: BTreeMap::new(),
                evaluation: serde_yaml::Value::Null,
            },
        )
        .unwrap();
    writer.transition(State::Running, None, None).unwrap();
}
#[test]
fn attempts_update_the_plain_summary_and_count_each_student_once() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer();
    running(&mut writer);
    let mut attempt = commit();
    attempt.student = "s01".into();
    let mut record = read_expedient(writer.path(), &encode_id(&commit().student)).unwrap();
    record.student_id = attempt.student.clone();
    writer.save_expedient(record, Change::Everything).unwrap();
    writer.commit_attempt(attempt).unwrap();
    let summary: serde_yaml::Value = read_yaml(&writer.path().join("s01.yaml")).unwrap();
    assert_eq!(summary["tests"][0]["id"], "divide");
    assert!(!writer.path().join("id-s01.yaml").exists());
    writer.yaml("id-s01.yaml", &summary).unwrap();
    writer.cache = None;
    writer.load().unwrap();
    assert_eq!(writer.status.committed_attempts, 1);
}

/// Freeze a run with several students and one test, ready to save results.
fn class(fixture: &Fixture, students: usize, nodes: usize) -> RunWriter {
    let mut writer = fixture.writer();
    writer.transition(State::Validating, None, None).unwrap();
    let students = (0..students)
        .map(|index| serde_json::json!({"student_id":format!("s{index}"), "assignments":{}}))
        .collect::<Vec<_>>();
    let nodes = (0..nodes)
        .map(|index| serde_json::json!({"id":format!("t{index}"), "operation":"bash/run"}))
        .collect::<Vec<_>>();
    let plan = crate::test_plan::document(
        serde_json::json!({"plan":{"students":students, "nodes":nodes}}),
    );
    writer
        .freeze_value(serde_yaml::to_value(plan).unwrap())
        .unwrap();
    writer.transition(State::Running, None, None).unwrap();
    writer
}
fn result_of(student: &str, test: &str) -> AttemptCommit {
    AttemptCommit {
        student: student.into(),
        test: test.into(),
        ..commit()
    }
}

#[test]
fn interrupted_save_is_recovered_with_the_correct_count() {
    let fixture = Fixture::new();
    let mut writer = class(&fixture, 2, 2);
    let run = writer.path().to_owned();
    writer.commit_attempt(result_of("s0", "t0")).unwrap();
    let status = fs::read(run.join("status.yaml")).unwrap();
    let summary = fs::read(run.join("s0.yaml")).unwrap();
    writer.commit_attempt(result_of("s0", "t1")).unwrap();
    let complete = fs::read(run.join("s0.yaml")).unwrap();
    drop(writer);
    // The process stopped just after the runtime record of the student was saved.
    atomic(&run.join("status.yaml"), &status).unwrap();
    atomic(&run.join("s0.yaml"), &summary).unwrap();
    for file in ["stdout", "stderr", "t1.log"] {
        fs::remove_file(run.join("s0/t1").join(file)).unwrap();
    }

    let mut writer = RunWriter::reopen_for_test(&run).unwrap();
    assert_eq!(writer.status.committed_attempts, 2);
    assert_eq!(read_status(&run).unwrap().committed_attempts, 2);
    assert_eq!(fs::read(run.join("s0.yaml")).unwrap(), complete);
    assert_eq!(fs::read(run.join("s0/t1/stdout")).unwrap(), commit().stdout);
    assert!(run.join("s0/t1/t1.log").is_file());
    writer.commit_attempt(result_of("s0", "t1")).unwrap();
    assert_eq!(writer.status.committed_attempts, 2);
    writer.commit_attempt(result_of("s1", "t0")).unwrap();
    assert_eq!(writer.status.committed_attempts, 3);
}

#[test]
fn failed_save_is_completed_when_it_is_sent_again() {
    let fixture = Fixture::new();
    let mut writer = class(&fixture, 1, 1);
    // A folder in the place of the student file makes the save fail half way.
    let summary = writer.path().join("s0.yaml");
    let saved = fs::read(&summary).unwrap();
    fs::remove_file(&summary).unwrap();
    fs::create_dir(&summary).unwrap();
    fs::write(summary.join("blocker"), b"").unwrap();
    assert!(writer.commit_attempt(result_of("s0", "t0")).is_err());

    fs::remove_dir_all(&summary).unwrap();
    atomic(&summary, &saved).unwrap();
    writer.commit_attempt(result_of("s0", "t0")).unwrap();
    assert_eq!(writer.status.committed_attempts, 1);
    let shown: serde_yaml::Value = read_yaml(&summary).unwrap();
    assert_eq!(shown["tests"][0]["id"], "t0");
}

#[test]
fn saving_a_result_does_not_read_or_write_other_results() {
    let fixture = Fixture::new();
    let mut writer = class(&fixture, 2, 2);
    writer.commit_attempt(result_of("s0", "t0")).unwrap();
    // Any use of these files would now fail or restore them.
    let other = writer.path().join("s1/runtime.yaml");
    fs::remove_file(&other).unwrap();
    fs::remove_dir_all(writer.path().join("s0/t0")).unwrap();
    writer.commit_attempt(result_of("s0", "t1")).unwrap();
    assert_eq!(writer.status.committed_attempts, 2);
    assert!(!other.exists());
    assert!(!writer.path().join("s0/t0").exists());
}

#[test]
fn run_with_encoded_student_folders_continues_in_them() {
    let fixture = Fixture::new();
    let mut writer = class(&fixture, 2, 2);
    let run = writer.path().to_owned();
    assert!(run.join("s0/runtime.yaml").is_file());
    drop(writer);
    // Thot 0.3.2 and earlier saved the results of a student in `id-<student ID>`.
    fs::rename(run.join("s0"), run.join("id-s0")).unwrap();

    writer = RunWriter::reopen_for_test(&run).unwrap();
    writer.commit_attempt(result_of("s0", "t0")).unwrap();
    writer.commit_attempt(result_of("s1", "t0")).unwrap();
    assert!(run.join("id-s0/id-t0/stdout").is_file());
    assert!(!run.join("s0").exists());
    assert!(run.join("s1/t0/stdout").is_file());
    let students = expedients(&run).unwrap();
    assert_eq!(students.len(), 2);
    assert_eq!(
        students[0].tests["t0"][0].stdout.path,
        "id-s0/id-t0/attempt-1/stdout"
    );
}

/// Measure how long one result takes to save. Run it in release mode with `--nocapture`.
#[test]
#[ignore = "measurement"]
fn time_to_save_a_result_does_not_grow_with_the_class() {
    for students in [10, 100, 300] {
        let fixture = Fixture::new();
        let mut writer = class(&fixture, students, 15);
        let start = std::time::Instant::now();
        for student in 0..students {
            for test in 0..15 {
                let (student, test) = (format!("s{student}"), format!("t{test}"));
                let progress = NodeProgress {
                    started_at: Some(Utc::now()),
                    attempt: 1,
                    eligible: true,
                    reason: None,
                };
                writer.node(&student, &test, progress).unwrap();
                writer
                    .commit_attempt(AttemptCommit {
                        stdout: vec![b'x'; 4096],
                        ..result_of(&student, &test)
                    })
                    .unwrap();
            }
        }
        let total = start.elapsed();
        println!(
            "{students} students: {total:.1?} in total, {:.2?} per result",
            total / (students as u32 * 15)
        );
    }
}

fn request<'a>(
    student: &'a str,
    delivery: &'a str,
    source: &'a str,
    attempt: u32,
    timeout_ms: u64,
) -> AcquireRequest<'a> {
    AcquireRequest {
        student,
        test: "acquire-script",
        delivery,
        source,
        attempt,
        timeout_ms,
        cancel: Arc::default(),
    }
}

/// Verify that a lost release acknowledgment is replayed without touching the original.
#[test]
fn acquisition_matches_active_frozen_identity_and_replays_retained_bytes() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer();
    running(&mut writer);
    fs::create_dir_all(fixture.0.join("instances/demo/deliveries/nested path")).unwrap();
    let original = fixture
        .0
        .join("instances/demo/deliveries/nested path/script.sh");
    fs::write(&original, b"first").unwrap();
    writer.yaml("snapshots/effective-plan.yaml",&crate::test_plan::document(serde_json::json!({"plan":{
        "group":"demo","nodes":[{"id":"acquire-script","operation":"delivery/acquire","parameters":{"delivery":{"delivery_id":"script"}},"settings":{"timeout_seconds":2}},{"id":"release-script","operation":"delivery/release","parameters":{"delivery":{"delivery_id":"script"}},"settings":{"timeout_seconds":2}}],
        "sources":{"submissions":{"kind":"local","path":"deliveries"}},
        "settings":{"delivery":{"max_bytes":100,"max_files":1}}
    }}))).unwrap();
    let student = commit().student;
    let name = format!("{}/runtime.yaml", encode_id(&student));
    let mut expedient = read_expedient(&writer.path, &encode_id(&student)).unwrap();
    expedient.assignment=serde_yaml::to_value(serde_json::json!({"script":{"source":"submissions","source_directory":"deliveries","locator":"file:nested path/script.sh"}})).unwrap();
    writer.yaml(&name, &expedient).unwrap();
    assert!(
        writer
            .acquire(&request(&student, "script", "submissions", 1, 1000))
            .is_err()
    );
    writer
        .node(
            &student,
            "acquire-script",
            NodeProgress {
                started_at: None,
                attempt: 1,
                eligible: true,
                reason: None,
            },
        )
        .unwrap();
    for (delivery, source, attempt) in [
        ("other", "submissions", 1),
        ("script", "wrong", 1),
        ("script", "submissions", 2),
    ] {
        assert!(
            writer
                .acquire(&request(&student, delivery, source, attempt, 1000))
                .is_err()
        );
    }
    assert!(
        writer
            .acquire(&request(&student, "script", "submissions", 1, 3000))
            .is_err()
    );
    let result = writer
        .acquire(&request(&student, "script", "submissions", 1, 1000))
        .unwrap();
    assert_eq!(result["available"], true);
    fs::write(original, b"replacement").unwrap();
    assert_eq!(
        writer
            .acquire(&request(&student, "script", "submissions", 1, 1000))
            .unwrap(),
        result
    );
    assert_eq!(
        fs::read(result["path"].as_str().unwrap()).unwrap(),
        b"first"
    );
    writer
        .node(
            &student,
            "release-script",
            NodeProgress {
                started_at: None,
                attempt: 1,
                eligible: true,
                reason: None,
            },
        )
        .unwrap();
    writer
        .release(&student, "release-script", "script", 1, 1)
        .unwrap();
    assert!(!Path::new(result["path"].as_str().unwrap()).exists());
    let expedient = read_expedient(&writer.path, &encode_id(&student)).unwrap();
    assert!(expedient.availability["script"].released);

    // Model a crash after the staging copy was unlinked but before the
    // final release receipt was acknowledged in the expedient.
    let mut interrupted = read_expedient(&writer.path, &encode_id(&student)).unwrap();
    interrupted.availability.get_mut("script").unwrap().released = false;
    interrupted
        .availability
        .get_mut("script")
        .unwrap()
        .release_error = Some("release_pending".into());
    writer.yaml(&name, &interrupted).unwrap();
    writer.cache = None;
    writer
        .release(&student, "release-script", "script", 1, 1)
        .unwrap();
    let replayed = read_expedient(&writer.path, &encode_id(&student)).unwrap();
    assert!(replayed.availability["script"].released);
    assert_eq!(replayed.availability["script"].release_error, None);

    writer
        .release(&student, "release-script", "script", 1, 1)
        .unwrap();
    assert_eq!(
        fs::read(
            fixture
                .0
                .join("instances/demo/deliveries/nested path/script.sh")
        )
        .unwrap(),
        b"replacement"
    );
}
#[test]
fn identifiers_round_trip_and_cannot_collide_with_run_metadata() {
    for id in [
        "status",
        "runtime",
        "..",
        "/",
        "%2F",
        "ñ/学生",
        "a.yaml",
        ".partial-1",
    ] {
        let safe = encode_id(id);
        assert_eq!(decode_id(&safe).unwrap(), id);
        assert!(!safe.contains(['/', '.']));
    }
}
#[test]
fn colliding_run_names_are_reserved_exclusively() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let first = RunWriter::reserve(&fixture.0, None, now).unwrap();
    let second = RunWriter::reserve(&fixture.0, None, now).unwrap();
    assert_ne!(first.path(), second.path());
    assert!(second.status.run_id.ends_with("_0"));
    assert!(writer_lock(first.path()).is_err());
    let mut last = second.status.run_id.clone();
    for _ in 0..11 {
        last = RunWriter::reserve(&fixture.0, None, now)
            .unwrap()
            .status
            .run_id
            .clone();
    }
    assert_eq!(
        select(&fixture.0, None)
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap(),
        last
    );
}
#[test]
fn commits_are_durable_idempotent_and_preserve_raw_bytes() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer();
    running(&mut writer);
    writer.commit_attempt(commit()).unwrap();
    writer.commit_attempt(commit()).unwrap();
    assert_eq!(writer.status.committed_attempts, 1);
    let summary_path = writer.path.join(format!(
        "{}.yaml",
        student_expedient_filename(&commit().student)
    ));
    let summary: serde_yaml::Value = read_yaml(&summary_path).unwrap();
    let keys = summary
        .as_mapping()
        .unwrap()
        .keys()
        .filter_map(serde_yaml::Value::as_str)
        .collect::<Vec<_>>();
    assert_eq!(keys, ["student", "deliveries", "tests", "evaluation"]);
    assert!(summary.get("nodes").is_none());
    assert!(summary.get("availability").is_none());
    assert_eq!(
        summary["evaluation"]
            .as_mapping()
            .unwrap()
            .keys()
            .filter_map(serde_yaml::Value::as_str)
            .collect::<Vec<_>>(),
        ["checks", "marks", "rubrics", "grades"]
    );
    assert_eq!(summary["tests"][0]["id"], "divide");
    assert_eq!(
        summary["tests"][0]
            .as_mapping()
            .unwrap()
            .keys()
            .filter_map(serde_yaml::Value::as_str)
            .collect::<Vec<_>>(),
        [
            "id",
            "outcome",
            "diagnosis",
            "output_cut",
            "exit_code",
            "stdout",
            "stderr",
            "artifacts"
        ]
    );
    assert_eq!(summary["tests"][0]["stdout"], "\u{fffd}\u{fffd}\u{fffd}");
    assert_eq!(summary["tests"][0]["stderr"], "Division by 0");
    let student_directory = writer.path().join(encode_id(&commit().student));
    let test_directory = student_directory.join(&commit().test);
    assert_eq!(
        fs::read(test_directory.join("stdout")).unwrap(),
        commit().stdout
    );
    assert_eq!(
        fs::read(test_directory.join("stderr")).unwrap(),
        commit().stderr
    );
    assert!(test_directory.join("divide.log").is_file());
    let mut student = expedients(writer.path()).unwrap().remove(0);
    student.evaluation = serde_yaml::Value::String("x".repeat(5 * 1024 * 1024));
    writer.save_expedient(student, Change::Evaluation).unwrap();
    let records = expedients(writer.path()).unwrap();
    let attempt = &records[0].tests["divide"][0];
    assert_eq!(
        fs::read(writer.path().join(&attempt.stdout.path)).unwrap(),
        vec![0, 255, 1]
    );
    assert_eq!(
        fs::metadata(writer.path().join(&attempt.stdout.path))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o400
    );
    let mut changed = commit();
    changed.exit_code = Some(0);
    assert!(writer.commit_attempt(changed).is_err());
    let mut other = commit();
    other.test = "independent".into();
    writer.commit_attempt(other).unwrap();
    assert_eq!(writer.status.committed_attempts, 2);
}
/// Verify that declared native outputs are persisted and replay-verified with an attempt.
#[test]
fn declared_artifacts_are_durable_and_undeclared_outputs_are_rejected() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer();
    writer.transition(State::Validating, None, None).unwrap();
    writer
        .freeze_value(
            serde_yaml::to_value(crate::test_plan::document(serde_json::json!({
                "plan": {
                "students": [{"student_id":"../status/ñ", "assignments":{}}],
                    "nodes": [{"id":"capture", "operation":"libvirt/boot_capture"}],
                    "operations": {"libvirt/boot_capture": {"output_specs": [{
                        "role":"capture_diagnostics", "path":"capture-diagnostics.json",
                        "required":true, "max_bytes":1024
                    }]}}
                }
            })))
            .unwrap(),
        )
        .unwrap();
    writer.transition(State::Running, None, None).unwrap();
    let mut attempt = commit();
    attempt.test = "capture".into();
    attempt.artifacts = vec![ArtifactCommit {
        role: "capture_diagnostics".into(),
        source_path: "capture-diagnostics.json".into(),
        bytes: br#"{"attempt":1}"#.to_vec(),
    }];
    writer.commit_attempt(attempt.clone()).unwrap();
    let recorded = expedients(writer.path()).unwrap().remove(0);
    let artifact = &recorded.tests["capture"][0].artifacts[0];
    assert_eq!(artifact.role, "capture_diagnostics");
    assert_eq!(
        read_stream(writer.path(), &artifact.stream).unwrap(),
        attempt.artifacts[0].bytes
    );
    assert!(
        artifact
            .stream
            .path
            .ends_with("capture_diagnostics.attempt-1.json")
    );
    assert!(!artifact.stream.path.contains("/artifacts/"));
    let public: serde_yaml::Value = read_yaml(
        &writer
            .path()
            .join(format!("{}.yaml", encode_id("../status/ñ"))),
    )
    .unwrap();
    assert_eq!(
        public["tests"][0]["artifacts"][0],
        format!(
            "{}/capture/id-capture_diagnostics.attempt-1.json",
            encode_id("../status/ñ")
        )
    );

    writer.commit_attempt(attempt).unwrap();
    let student = encode_id("../status/ñ");
    let attempt_dir = writer
        .path()
        .join(&student)
        .join("capture")
        .join("attempt-2");
    directory(&attempt_dir).unwrap();
    atomic(
        &writer
            .path()
            .join(&student)
            .join("capture")
            .join("capture_diagnostics.attempt-2.json"),
        b"partial publication",
    )
    .unwrap();
    assert_eq!(
        expedients(writer.path()).unwrap()[0].tests["capture"].len(),
        1
    );

    let mut replay = commit();
    replay.test = "capture".into();
    replay.number = 2;
    replay.artifacts = vec![ArtifactCommit {
        role: "capture_diagnostics".into(),
        source_path: "capture-diagnostics.json".into(),
        bytes: br#"{"attempt":2}"#.to_vec(),
    }];
    writer.commit_attempt(replay.clone()).unwrap();
    writer.commit_attempt(replay).unwrap();
    let attempts = expedients(writer.path()).unwrap();
    assert_eq!(attempts[0].tests["capture"].len(), 2);
    assert_eq!(
        read_stream(
            writer.path(),
            &attempts[0].tests["capture"][1].artifacts[0].stream
        )
        .unwrap(),
        br#"{"attempt":2}"#
    );

    let mut undeclared = commit();
    undeclared.test = "capture".into();
    undeclared.number = 3;
    undeclared.artifacts = vec![ArtifactCommit {
        role: "other".into(),
        source_path: "other.bin".into(),
        bytes: b"data".to_vec(),
    }];
    assert!(writer.commit_attempt(undeclared).is_err());
}
#[test]
fn orphan_streams_are_ignored_and_progress_can_be_reconciled() {
    let fixture = Fixture::new();
    let mut writer = fixture.writer();
    running(&mut writer);
    let directory_path = writer.path.join(encode_id(&commit().student));
    directory(&directory_path).unwrap();
    atomic(&directory_path.join(".partial-orphan"), b"interrupted").unwrap();
    let test_path = directory_path.join("divide");
    directory(&test_path).unwrap();
    let orphan_attempt = test_path.join("attempt-1");
    directory(&orphan_attempt).unwrap();
    atomic(&orphan_attempt.join("stdout"), b"interrupted before stderr").unwrap();
    assert!(expedients(writer.path()).unwrap()[0].tests.is_empty());
    writer.commit_attempt(commit()).unwrap();
    // Simulate process loss after expedient publication and before status publication.
    writer.status.committed_attempts = 0;
    writer.persist_status().unwrap();
    writer.cache = None;
    writer.load().unwrap();
    assert_eq!(read_status(writer.path()).unwrap().committed_attempts, 1);
    let record = &expedients(writer.path()).unwrap()[0].tests["divide"][0];
    fs::remove_file(writer.path.join(&record.stderr.path)).unwrap();
    assert!(verify_stream(writer.path(), &record.stderr).is_err());
}
#[test]
fn unsupported_mounts_are_inspectable_but_cannot_execute() {
    assert!(
        preflight(Path::new("/proc"), false)
            .unwrap_err()
            .contains("move active run storage")
    );
}
#[test]
fn guest_intents_are_confined_and_lifecycle_acknowledgments_are_durable() {
    use thot_core::on_demand::RelativePath;
    use thot_provider_kvm::resources::KvmResource;
    let fixture = Fixture::new();
    let mut writer = fixture.writer();
    running(&mut writer);
    let uuid = uuid::Uuid::new_v4().to_string();
    let key = "a".repeat(64);
    let saved = |path: String| RelativePath::try_from(path).unwrap();
    let mut resource = OwnedResource {
        run_id: writer.status.run_id.clone(),
        project_id: "project-test".into(),
        platform_id: "platform-test".into(),
        provider: Some(thot_core::sandbox_contracts::ProviderKind::KvmAlpine),
        student_id: commit().student,
        uuid: uuid.clone(),
        state: "intent".into(),
        details: OwnedResource::fields(&KvmResource {
            share_identity: None,
            domain: format!("thot-{uuid}"),
            overlay: saved(format!("runtime/overlays/{uuid}/disk.qcow2")),
            baseline: saved(format!("alpine/{key}/baseline.qcow2")),
            cache_key: key.clone(),
            cache_lease: saved(format!("alpine/leases/{key}/{uuid}.json")),
            seed: saved(format!("runtime/overlays/{uuid}/seed.iso")),
        })
        .unwrap(),
    };
    writer.record_resource(&resource).unwrap();
    resource.state = "active".into();
    writer.record_resource(&resource).unwrap();
    resource.state = "removed".into();
    assert!(writer.record_resource(&resource).is_err());
    resource.state = "destroying".into();
    writer.record_resource(&resource).unwrap();
    resource.state = "removed".into();
    writer.record_resource(&resource).unwrap();
    let manifest: serde_json::Value =
        read_yaml(&writer.path.join("runtime/ownership.yaml")).unwrap();
    assert_eq!(manifest["resources"][0]["state"], "removed");
    resource
        .details
        .insert("overlay".into(), "unowned.qcow2".into());
    assert!(writer.record_resource(&resource).is_err());
}

/// Keep Debian resource baselines and leases confined to the Debian provider cache.
///
/// # Parameters
/// This test takes no parameters.
#[test]
fn debian_guest_intents_use_the_debian_cache_namespace() {
    use thot_core::on_demand::RelativePath;
    use thot_provider_kvm::resources::KvmResource;
    let fixture = Fixture::new();
    let mut writer = fixture.writer();
    running(&mut writer);
    let uuid = uuid::Uuid::new_v4().to_string();
    let key = "b".repeat(64);
    let saved = |path: String| RelativePath::try_from(path).unwrap();
    let resource = OwnedResource {
        run_id: writer.status.run_id.clone(),
        project_id: "project-test".into(),
        platform_id: "debian-platform".into(),
        provider: Some(thot_core::sandbox_contracts::ProviderKind::KvmDebian),
        student_id: commit().student,
        uuid: uuid.clone(),
        state: "intent".into(),
        details: OwnedResource::fields(&KvmResource {
            share_identity: None,
            domain: format!("thot-{uuid}"),
            overlay: saved(format!("runtime/overlays/{uuid}/disk.qcow2")),
            baseline: saved(format!("debian/{key}/baseline.qcow2")),
            cache_key: key.clone(),
            cache_lease: saved(format!("debian/leases/{key}/{uuid}.json")),
            seed: saved(format!("runtime/overlays/{uuid}/seed.iso")),
        })
        .unwrap(),
    };

    writer.record_resource(&resource).unwrap();
    let mut wrong_cache = resource;
    let foreign = format!("alpine/{key}/baseline.qcow2");
    wrong_cache
        .details
        .insert("baseline".into(), foreign.into());
    assert!(writer.record_resource(&wrong_cache).is_err());
}
