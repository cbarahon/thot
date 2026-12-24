#[test]
fn legacy_only_project_is_rejected_without_starting_a_supervisor() {
    let root = std::env::temp_dir().join(format!("thot-legacy-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    std::fs::write(
        root.join("configuration.thot.yaml"),
        "schema_version: thot.dev/v2\n",
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_thot"))
        .arg("validate")
        .arg(&root)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("legacy-only project"));
    assert!(!root.join("runs").exists());
    std::fs::remove_dir_all(root).unwrap();
}
