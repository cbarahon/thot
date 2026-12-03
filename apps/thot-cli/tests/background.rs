use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
#[test]
fn sandbox_launch_returns_an_id_and_retains_preflight_failure_after_worker_exit() {
    let project = std::env::temp_dir().join(format!("thot-cli-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&project).unwrap();
    fs::write(
        project.join("configuration.thot.yaml"),
        r#"schema_version: thot.dev/v2
project_id: cli-test
name: CLI test
delivery_folder: missing-submissions
sandbox_platforms:
  - tests:
      - id: check
        argv: [sh, -c, "exit 0"]
    evaluation:
      sample: {tests: [check]}
      rubric: {calculation: weighted_sum, scale: 1, criteria: [{check: sample, points: 1}]}
"#,
    )
    .unwrap();
    let invoke = |cwd: &Path, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_thot"))
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap()
    };
    let launch = invoke(&project, &["run", "--agent", "/bin/true"]);
    assert!(launch.status.success(), "{:?}", launch.stderr);
    let stdout = String::from_utf8(launch.stdout).unwrap();
    let id = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Run "))
        .unwrap();
    uuid::Uuid::parse_str(id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = invoke(&project, &["status"]);
        let msg = String::from_utf8(status.stdout).unwrap();
        if msg.contains("failed:") {
            assert!(msg.contains(id));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "worker did not report failure: {msg}"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    let log = invoke(&project, &["log", id]);
    assert!(log.status.success());
    assert!(String::from_utf8(log.stdout).unwrap().contains("inventory"));
    fs::remove_dir_all(project).unwrap();
}

#[test]
fn sandbox_assignment_commands_use_local_agent_and_project_files() {
    let project = std::env::temp_dir().join(format!("thot-cli-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(project.join("submissions")).unwrap();
    fs::write(project.join("submissions/student1.ova"), b"test").unwrap();
    fs::write(
        project.join("students.yaml"),
        "students: [{student_id: student1}]\n",
    )
    .unwrap();
    fs::write(
        project.join("configuration.thot.yaml"),
        r#"schema_version: thot.dev/v2
project_id: assignment-test
name: Assignment test
delivery_folder: missing-legacy-folder
delivery_agent: {kind: local, path: submissions}
sandbox_platforms:
  - tests:
      - id: check
        argv: ["true"]
    evaluation:
      sample: {tests: [check]}
      rubric: {calculation: weighted_sum, scale: 1, criteria: [{check: sample, points: 1}]}
"#,
    )
    .unwrap();
    let invoke = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_thot"))
            .args(args)
            .current_dir(&project)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let guess = invoke(&["assignments", "guess", "--json"]);
    let proposed: serde_json::Value = serde_json::from_slice(&guess).unwrap();
    assert_eq!(
        proposed["assignments"][0]["resources"]["ova"]["name"],
        "student1.ova"
    );
    assert_eq!(
        proposed["assignments"][0]["resources"]["ova"]["locator"],
        "file:student1.ova"
    );
    assert!(!project.join("assignments.yaml").exists());
    fs::write(project.join("draft.json"), guess).unwrap();
    invoke(&["assignments", "import", "draft.json"]);
    let saved: serde_json::Value =
        serde_json::from_slice(&invoke(&["assignments", "get", "--json"])).unwrap();
    assert_eq!(saved, proposed);

    fs::rename(
        project.join("students.yaml"),
        project.join("original-roster.yaml"),
    )
    .unwrap();
    fs::write(
        project.join("students.csv"),
        "Nom,Cognoms,student_id,Adreça electrònica\nJan,Canet Cortés,student1,student1@example.test\n",
    )
    .unwrap();
    let guessed_from_csv: serde_json::Value =
        serde_json::from_slice(&invoke(&["assignments", "guess", "--json"])).unwrap();
    assert_eq!(guessed_from_csv, proposed);
    invoke(&["assignments", "import", "draft.json"]);

    fs::write(project.join("submissions/student1.pdf"), b"documentation").unwrap();
    // A shared first name must not cause a file to be assigned twice.
    fs::write(project.join("submissions/Jan.pdf"), b"ambiguous").unwrap();
    fs::write(
        project.join("students.csv"),
        "Nom,Cognoms,student_id,Adreça electrònica\nJan,Canet Cortés,student1,student1@example.test\nJan,Giralt,student2,student2@example.test\n",
    ).unwrap();
    let guess: serde_json::Value =
        serde_json::from_slice(&invoke(&["assignments", "guess", "--json"])).unwrap();
    assert_eq!(
        guess["assignments"],
        serde_json::json!([{
            "student_id": "student1",
            "resources": {
                "ova": {"name": "student1.ova", "locator": "file:student1.ova"},
                "pdf": {"name": "student1.pdf", "locator": "file:student1.pdf"}
            }
        }])
    );
    let group = serde_json::json!({"assignments": [{
        "student_ids": ["student1", "student2"],
        "resources": guess["assignments"][0]["resources"],
    }]});
    fs::write(project.join("group.json"), group.to_string()).unwrap();
    invoke(&["assignments", "import", "group.json"]);
    let saved: serde_json::Value =
        serde_json::from_slice(&invoke(&["assignments", "get", "--json"])).unwrap();
    assert_eq!(saved, group);

    let mut duplicate = group.clone();
    duplicate["assignments"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "student_id": "student1", "deliverable": "Jan.pdf",
        }));
    fs::write(project.join("duplicate.json"), duplicate.to_string()).unwrap();
    let rejected = Command::new(env!("CARGO_BIN_EXE_thot"))
        .args(["assignments", "import", "duplicate.json"])
        .current_dir(&project)
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("unknown or duplicated"));
    let saved: serde_json::Value =
        serde_json::from_slice(&invoke(&["assignments", "get", "--json"])).unwrap();
    assert_eq!(saved, group);
    fs::remove_dir_all(project).unwrap();
}
