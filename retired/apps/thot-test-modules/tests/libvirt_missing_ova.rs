use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn missing_ova_returns_completed_observation_with_exit_code_two() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_thot-test-libvirt"))
        .arg("run")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = serde_json::json!({
        "schema_version": 1,
        "key": {"run_id":"run", "unit_id":"student", "platform_id":"platform", "test_id":"import", "repetition":1, "attempt":1},
        "operation":"libvirt/import_ova", "parameters":{"name":"student-vm"}
    });
    write!(child.stdin.take().unwrap(), "{request}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let event: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(event["observation"]["exit_code"], 2);
    assert_eq!(
        event["observation"]["stderr"],
        "required OVA was not supplied"
    );
}
