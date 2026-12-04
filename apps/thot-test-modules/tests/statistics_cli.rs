use serde_json::json;
use std::{
    io::Write,
    process::{Command, Stdio},
};
use thot_core::native_test::decode_output;

#[test]
fn native_statistics_accept_typed_arguments_and_context_on_stdin() {
    for (operation, parameters) in [
        (
            "stats/regex_extract",
            json!({
                "tests": ["sample"],
                "property": "stdout",
                "regex": "value: ([0-9]+)"
            }),
        ),
        (
            "stats/yaml_extract",
            json!({
                "tests": "sample",
                "property": "stdout",
                "JSONPath": "$.value"
            }),
        ),
    ] {
        let context = json!({
            "schema_version": 2,
            "key": {"run_id":"run","unit_id":"sample-unit","platform_id":"alpine",
                "test_id":"summary","repetition":1,"attempt":1},
            "prior_results": [
                {"test_id":"sample_01","stdout":"value: 2"},
                {"test_id":"sample_02","stdout":"value: 8"},
                {"test_id":"sample_03","stdout":"no value"},
                {"test_id":"another","stdout":"value: 100"},
            ]
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_thot-test-stats"));
        command.arg(operation);
        for (name, value) in parameters.as_object().unwrap() {
            let encoded = if value.is_string() {
                value.as_str().unwrap().to_owned()
            } else {
                value.to_string()
            };
            command.arg(format!("{name}={encoded}"));
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(context.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let observation = decode_output(std::str::from_utf8(&output.stdout).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(observation.exit_code, 0, "{}", observation.stderr);
        let summary: serde_json::Value = serde_yaml::from_str(&observation.stdout).unwrap();
        assert_eq!(summary["count"], 2);
        assert_eq!(summary["avg"], 5.0);
        assert_eq!(summary["ignored_count"], 1);
    }
}
