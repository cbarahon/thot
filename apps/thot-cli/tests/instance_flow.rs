use std::{fs, path::PathBuf, process::Command, time::SystemTime};

fn project_dir() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("thot-instance-flow-{}-{nonce}", std::process::id()));
    fs::create_dir_all(root.join("instances/cohort")).expect("create fixture directories");
    fs::create_dir_all(root.join("definition")).expect("create definition directory");
    fs::write(
        root.join("project.yaml"),
        "schema_version: thot.project/v1\nproject_id: fixture\n",
    )
    .expect("write project");
    fs::write(
        root.join("definition/assessment.yaml"),
        "schema_version: thot.assessment/v1\nname: Fixture\nplatforms: []\n",
    )
    .expect("write assessment");
    fs::write(
        root.join("instances/cohort/students.csv"),
        "student_id,web_ip,api_ip,extra field\nready,https://web.example.invalid,https://api.example.invalid,alpha\nfrontend,https://web.example.invalid,,beta\nempty,,,gamma\n",
    )
    .expect("write roster");
    root
}

#[test]
fn preparation_imports_extra_properties_and_preserves_blank_keys() {
    let root = project_dir();
    let status = Command::new(env!("CARGO_BIN_EXE_thot"))
        .args([
            "instance",
            "prepare",
            "--project",
            root.to_str().expect("UTF-8 temp path"),
            "--instance",
            "cohort",
        ])
        .status()
        .expect("run instance preparation");
    assert!(status.success());

    let generated = fs::read_to_string(root.join("instances/cohort/instance.yaml"))
        .expect("read generated instance");
    assert!(generated.contains("extra field: alpha"));
    assert!(generated.contains("api_ip: https://api.example.invalid"));
    assert!(generated.contains("web_ip: https://web.example.invalid"));
    assert!(generated.contains("api_ip: null"));
    assert!(generated.contains("web_ip: null"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn roombook_preview_validation_selection_and_refresh() {
    let root = project_dir();
    let dir = root.join("instances/cohort");
    let demo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/roombook");
    fs::copy(
        demo.join("instances/demo/students.csv"),
        dir.join("students.csv"),
    )
    .unwrap();
    fs::copy(
        demo.join("definition/assessment.yaml"),
        root.join("definition/assessment.yaml"),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_thot"))
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    let preview = run(&["instance", "prepare", "--dry-run"]);
    assert!(preview.status.success(), "{:?}", preview);
    let summary = String::from_utf8(preview.stdout).unwrap();
    for line in [
        "14 ready",
        "1 missing api_ip",
        "3 missing api_ip, missing web_ip",
    ] {
        assert!(summary.lines().any(|s| s == line), "{summary}")
    }
    let validation = run(&["validate"]);
    // This computer may have no Thot installed, or another version with a different catalogue.
    let errors = String::from_utf8_lossy(&validation.stderr);
    assert!(
        validation.status.success()
            || errors.contains("/etc/thot")
            || errors.contains("catalog tests."),
        "{validation:?}"
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert!(!root.join("runs").exists());
    let other = root.join("instances/legacy");
    fs::create_dir(&other).unwrap();
    fs::write(
        other.join("instance.yaml"),
        "schema_version: thot.instance/v1\ngroup_id: legacy\n",
    )
    .unwrap();
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_thot"))
            .args(["instance", "prepare"])
            .current_dir(&root)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(run(&["instance", "prepare"]).status.success());
    let target = dir.join("instance.yaml");
    let original = fs::read(&target).unwrap();
    let roster = fs::read_to_string(dir.join("students.csv")).unwrap();
    fs::write(
        dir.join("students.csv"),
        roster.replace("Student01", "Changed"),
    )
    .unwrap();
    assert!(run(&["instance", "prepare"]).status.success());
    let backup = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("instance.bak_"))
        .unwrap();
    assert_eq!(fs::read(backup.path()).unwrap(), original);
    fs::write(dir.join("students.csv"), roster).unwrap();
    assert!(run(&["instance", "prepare"]).status.success());
    assert_eq!(fs::read(&target).unwrap(), original);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn invalid_reference_never_falls_back_to_matching_filename() {
    let root = project_dir();
    let dir = root.join("instances/cohort");
    fs::create_dir(dir.join("deliveries")).unwrap();
    fs::write(dir.join("deliveries/alex.sh"), "echo ok").unwrap();
    fs::write(
        dir.join("students.csv"),
        "student_id;name;ref\nalex;Alex;absent.sh\n",
    )
    .unwrap();
    fs::write(
        dir.join("sources.yaml"),
        "sources: {local: {kind: local, delivery: script, reference_column: ref}}\n",
    )
    .unwrap();
    fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/bash-hello-world/definition/assessment.yaml"),
        root.join("definition/assessment.yaml"),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_thot"))
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap()
    };
    let result = run(&["instance", "prepare"]);
    assert!(result.status.success(), "{result:?}");
    let load = || {
        serde_yaml::from_slice::<serde_yaml::Value>(&fs::read(dir.join("instance.yaml")).unwrap())
            .unwrap()
    };
    assert!(
        load()["assignments"]
            .as_sequence()
            .unwrap()
            .iter()
            .all(|row| row["student_id"] == "")
    );
    let assigned = run(&[
        "instance",
        "assign",
        "--student",
        "alex",
        "--delivery",
        "script",
        "--file",
        "alex.sh",
    ]);
    assert!(assigned.status.success(), "{assigned:?}");
    assert!(run(&["instance", "prepare"]).status.success());
    let saved = load();
    let rows = saved["assignments"].as_sequence().unwrap();
    assert_eq!(
        rows.iter()
            .filter(|row| row["resources"]["script"]["locator"] == "file:alex.sh")
            .count(),
        1
    );
    assert!(rows.iter().any(|row| row["student_id"] == "alex"));
    fs::remove_dir_all(root).unwrap();
}
