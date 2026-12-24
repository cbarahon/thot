use std::{fs, path::Path, process::Command};
use thot_core::native_test::{CHILD_RESULT_PATH, ChildResult};

fn run(script: &Path, args: &[&str]) -> (ChildResult, Vec<u8>, Vec<u8>) {
    let directory = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_thot-test-bash"));
    command
        .env_remove("THOT_CHILD_RESULT_FD")
        .arg("--script")
        .arg(script)
        .arg("--output_dir")
        .arg(directory.path());
    for arg in args {
        command.args(["--args", arg]);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let child =
        ChildResult::decode(&fs::read(directory.path().join(CHILD_RESULT_PATH)).unwrap()).unwrap();
    (child, output.stdout, output.stderr)
}

#[test]
fn division_reference_preserves_stdout_and_the_expected_child_99() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/bash-hello-world/instances/demo/deliveries/student-01/divide.sh");
    let (record, stdout, _) = run(&script, &["12", "3"]);
    assert_eq!(record.exit_code, Some(0));
    assert_eq!(std::str::from_utf8(&stdout).unwrap().trim(), "4");
    let (record, _, stderr) = run(&script, &["12", "0"]);
    assert_eq!(record.exit_code, Some(99));
    assert_eq!(
        std::str::from_utf8(&stderr).unwrap().trim(),
        "Division by 0"
    );
}

#[test]
fn bash_runner_preserves_binary_streams_arguments_child_101_and_signal() {
    let directory = tempfile::tempdir().unwrap();
    let script = directory.path().join("script with spaces");
    fs::write(
        &script,
        br#"printf '%s\0\377' "$1"; printf '\376' >&2; exit 101"#,
    )
    .unwrap();
    let (record, stdout, stderr) = run(&script, &["-literal with spaces"]);
    assert_eq!(record.exit_code, Some(101));
    assert_eq!(stdout, b"-literal with spaces\0\xff");
    assert_eq!(stderr, b"\xfe");
    fs::write(&script, b"kill -TERM $$").unwrap();
    let (record, _, _) = run(&script, &[]);
    assert_eq!(record.exit_code, None);
    assert_eq!(record.signal, Some(libc::SIGTERM));
}
