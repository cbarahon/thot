//! Standalone data operations over committed observations and staged CSV input.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap, fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt,
    process::ExitCode,
};
use thot_core::guest_folders::GuestFolders;
use thot_test_logic::{aggregation, csv_import, statistics};
use thot_test_sdk::standalone;

const MAX_RESULTS_BYTES: u64 = 16 * 1024 * 1024;
/// Starts a message about the results file, which Thot writes for this test.
const STAGED_INPUT: &str = "results file from Thot: ";

fn main() -> ExitCode {
    standalone::guard(run_main)
}

fn run_main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(operation) = args.next() else {
        standalone::diagnostic("invalid_invocation", "missing operation ID");
        return standalone::invalid_invocation();
    };
    let args = args.collect::<Vec<_>>();
    let result = run(&operation, &args);
    match result {
        Ok((0, stdout, stderr)) => {
            print!("{stdout}");
            eprint!("{stderr}");
            ExitCode::SUCCESS
        }
        Ok((code, stdout, stderr)) => {
            print!("{stdout}");
            eprint!("{stderr}");
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
        Err(error) => {
            if let Some(message) = error.strip_prefix("invalid invocation: ") {
                standalone::diagnostic("invalid_invocation", message);
                standalone::invalid_invocation()
            } else if let Some(message) = error.strip_prefix(STAGED_INPUT) {
                standalone::diagnostic("results_unavailable", message);
                ExitCode::from(111)
            } else {
                standalone::diagnostic("measurement_failed", error);
                ExitCode::from(4)
            }
        }
    }
}

fn run(operation: &str, args: &[String]) -> Result<(i32, String, String), String> {
    let allowed: &[&str] = match operation {
        "import/csv" => &["filepath", "external_id", "delivery_name"],
        "stats/regex_extract" => &["tests", "property", "data_type", "regex", "results_file"],
        "stats/yaml_extract" => &["tests", "property", "data_type", "JSONPath", "results_file"],
        "aggr/select" => &["tests", "property", "condition", "value", "results_file"],
        "aggr/join" => &[
            "tests",
            "filter_property",
            "filter_condition",
            "filter_value",
            "results_file",
        ],
        other => {
            return Err(invalid_invocation(format!(
                "unsupported data operation {other:?}"
            )));
        }
    };
    let options = standalone::named(args, allowed).map_err(invalid_invocation)?;
    for (name, values) in &options {
        if name != "tests" && values.len() != 1 {
            return Err(invalid_invocation(format!("--{name} may appear only once")));
        }
    }
    if operation == "import/csv" {
        let result = csv_import::import_process_result(
            standalone::one(&options, "filepath").map_err(invalid_invocation)?,
            |path| GuestFolders::of_this_test().holds_input(path),
            optional_one(&options, "external_id")?,
            optional_one(&options, "delivery_name")?,
        )?;
        return Ok((0, csv_result_document(result), String::new()));
    }
    let path = standalone::one(&options, "results_file").map_err(invalid_invocation)?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|error| format!("{STAGED_INPUT}cannot open it: {error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("{STAGED_INPUT}cannot inspect it: {error}"))?;
    if !metadata.is_file() || metadata.len() > MAX_RESULTS_BYTES {
        return Err("results_file must be a regular file no larger than 16 MiB".into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.by_ref()
        .take(MAX_RESULTS_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{STAGED_INPUT}cannot read it: {error}"))?;
    if bytes.len() as u64 > MAX_RESULTS_BYTES {
        return Err("results_file exceeds 16 MiB".into());
    }
    let fixture: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("{STAGED_INPUT}invalid content: {error}"))?;
    if fixture["schema_version"] != 1 || !fixture["observations"].is_array() {
        return Err(format!("{STAGED_INPUT}unsupported format"));
    }
    let rows = fixture["observations"].as_array().unwrap();
    for row in rows {
        if row["status"] != "completed" {
            return Err(format!(
                "selected source {} is not committed as completed",
                row["test_id"]
            ));
        }
        if row["stdout_truncated"] == true || row["stderr_truncated"] == true {
            return Err(format!(
                "selected source {} has truncated streams",
                row["test_id"]
            ));
        }
        if !row["stdout"].is_string() || !row["stderr"].is_string() {
            return Err(format!(
                "selected source {} has binary output",
                row["test_id"]
            ));
        }
    }
    let parameters = options_to_values(&options)?;
    if matches!(operation, "aggr/select" | "aggr/join") {
        let result = aggregation::run(operation, &parameters, rows)?;
        if operation == "aggr/select" && result.source_test_id.is_none() {
            return Ok((result.exit_code, result.stdout, result.stderr));
        }
        let output = if operation == "aggr/select" {
            json!({
                "schema_version": 1,
                "source_test_id": result.source_test_id,
                "source_exit_code": result.exit_code,
                "stdout": result.stdout,
                "stderr": result.stderr
            })
        } else {
            json!({
                "schema_version": 1,
                "sources": rows.iter().map(|row| json!({
                    "test_id": row["test_id"],
                    "exit_code": row["exit_code"]
                })).collect::<Vec<_>>(),
                "stdout": result.stdout,
                "stderr": result.stderr
            })
        };
        return Ok((0, format!("{output}\n"), String::new()));
    }
    let selectors = options
        .get("tests")
        .ok_or_else(|| invalid_invocation("at least one --tests is required"))?;
    if selectors.is_empty() || selectors.iter().any(|v| v.is_empty() || v.contains(',')) {
        return Err(invalid_invocation(
            "--tests must be repeated with nonempty IDs (IDs cannot contain commas)",
        ));
    }
    let mut params = options
        .iter()
        .filter_map(|(name, values)| values.first().map(|value| (name.clone(), value.clone())))
        .collect::<BTreeMap<_, _>>();
    params
        .entry("data_type".into())
        .or_insert_with(|| "text".into());
    let selected = selectors.iter().map(String::as_str).collect::<Vec<_>>();
    let summary = statistics::summarize_selected_results(operation, &params, &selected, rows)?;
    let stdout = serde_yaml::to_string(&summary).map_err(|error| error.to_string())?;
    Ok((0, stdout, String::new()))
}

fn csv_result_document(result: aggregation::ProcessObservation) -> String {
    format!(
        "{}\n",
        json!({
            "schema_version": 1,
            "source_id": result.source_test_id,
            "source_exit_code": result.exit_code,
            "stdout": result.stdout,
            "stderr": result.stderr
        })
    )
}

fn invalid_invocation(message: impl std::fmt::Display) -> String {
    format!("invalid invocation: {message}")
}

fn optional_one<'a>(
    options: &'a BTreeMap<String, Vec<String>>,
    name: &str,
) -> Result<Option<&'a str>, String> {
    match options.get(name).map(Vec::as_slice) {
        None => Ok(None),
        Some([value]) => Ok(Some(value)),
        Some(_) => Err(format!("--{name} may appear only once")),
    }
}

fn options_to_values(
    options: &BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, Value>, String> {
    options
        .iter()
        .filter(|(name, _)| name.as_str() != "results_file")
        .map(|(name, values)| {
            let value = match name.as_str() {
                "tests" => json!(values),
                "value" | "filter_value" => values
                    .first()
                    .map(|value| serde_json::from_str(value).unwrap_or_else(|_| json!(value)))
                    .ok_or_else(|| format!("--{name} requires a value"))?,
                _ if values.len() == 1 => json!(values[0]),
                _ => return Err(format!("--{name} may appear only once")),
            };
            Ok((name.clone(), value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn statistics_accept_repeated_selectors_without_string_concatenation() {
        let fixture = tempfile::NamedTempFile::new().unwrap();
        fs::write(fixture.path(), r#"{"schema_version":1,"observations":[{"test_id":"a","status":"completed","exit_code":0,"stdout":"n=2","stderr":"","stdout_truncated":false,"stderr_truncated":false},{"test_id":"b","status":"completed","exit_code":0,"stdout":"n=4","stderr":"","stdout_truncated":false,"stderr_truncated":false}]}"#).unwrap();
        let args = vec![
            "--tests".into(),
            "a".into(),
            "--tests".into(),
            "b".into(),
            "--property".into(),
            "stdout".into(),
            "--regex".into(),
            r"n=(\d+)".into(),
            "--data_type".into(),
            "number".into(),
            "--results_file".into(),
            fixture.path().display().to_string(),
        ];
        let (code, output, _) = run("stats/regex_extract", &args).unwrap();
        assert_eq!(code, 0);
        assert!(output.contains("avg: 3"));
    }

    #[test]
    fn selecting_source_exit_101_keeps_the_operation_process_successful() {
        let fixture = tempfile::NamedTempFile::new().unwrap();
        fs::write(fixture.path(), r#"{"schema_version":1,"observations":[{"test_id":"probe","status":"completed","exit_code":101,"stdout":"observed","stderr":"note","stdout_truncated":false,"stderr_truncated":false}]}"#).unwrap();
        let args = vec![
            "--tests".into(),
            "probe".into(),
            "--results_file".into(),
            fixture.path().display().to_string(),
            "--property".into(),
            "exit_code".into(),
            "--condition".into(),
            "==".into(),
            "--value".into(),
            "101".into(),
        ];
        let (process_status, output, _) = run("aggr/select", &args).unwrap();
        let observation: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(process_status, 0);
        assert_eq!(observation["source_exit_code"], 101);
        assert_eq!(observation["source_test_id"], "probe");
        assert_eq!(observation["stdout"], "observed");
    }

    #[test]
    fn csv_imported_exit_101_is_in_observation_data_not_process_status() {
        let result = aggregation::ProcessObservation {
            exit_code: 101,
            stdout: "measured".into(),
            stderr: String::new(),
            source_test_id: Some("student-1".into()),
        };
        let process_status = 0;
        let observation: Value = serde_json::from_str(&csv_result_document(result)).unwrap();
        assert_eq!(process_status, 0);
        assert_eq!(observation["source_exit_code"], 101);
        assert_eq!(observation["source_id"], "student-1");
    }
}
