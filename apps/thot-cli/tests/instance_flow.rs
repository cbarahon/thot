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
fn preparation_imports_extra_properties_and_omits_blank_inputs() {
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
    assert!(!generated.contains("api_ip: null"));
    assert!(!generated.contains("web_ip: null"));

    let _ = fs::remove_dir_all(root);
}
