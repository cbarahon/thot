use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, process::ExitCode};
use thot_core::native_test::{
    AttemptContext, ModuleError, Observation, Operation, OperationSpecs,
    Parameters as NativeParameters,
};
use thot_test_logic::statistics::summarize_results;
use thot_test_sdk::{TestContext, parameters, serve};

#[derive(Deserialize)]
#[serde(untagged)]
enum Selectors {
    String(String),
    List(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatsParameters {
    tests: Selectors,
    property: String,
    #[serde(default)]
    data_type: Option<String>,
    #[serde(default)]
    regex: Option<String>,
    #[serde(default, rename = "JSONPath", alias = "jsonpath")]
    json_path: Option<String>,
}

fn main() -> ExitCode {
    serve(&operation_specs(), run)
}

fn operation_specs() -> OperationSpecs {
    #[derive(Deserialize)]
    struct CatalogueEntry {
        parameter_specs: OperationSpecs,
    }
    serde_json::from_str::<CatalogueEntry>(include_str!(
        "../../../packaging/native-tests/stats.json"
    ))
    .expect("packaged statistics operation specs are valid")
    .parameter_specs
}

fn run(
    operation: &Operation,
    values: &NativeParameters,
    request: &AttemptContext,
    _: &mut TestContext<'_>,
) -> Result<Observation, ModuleError> {
    match operation.as_str() {
        "stats/regex_extract" | "stats/yaml_extract" => run_stats(operation, values, request),
        "aggr/select" | "aggr/join" => run_aggregation(operation, values, request),
        "import/csv" => run_csv_import(values),
        _ => Err(ModuleError::InvalidRequest {
            message: format!("unsupported data operation {operation:?}"),
        }),
    }
}

fn run_stats(
    operation: &str,
    values: &NativeParameters,
    request: &AttemptContext,
) -> Result<Observation, ModuleError> {
    let input: StatsParameters = parameters(values)?;
    let selectors = match input.tests {
        Selectors::String(tests) => tests,
        Selectors::List(tests) => tests.join(","),
    };
    let mut params = BTreeMap::from([
        ("tests".into(), selectors),
        ("property".into(), input.property),
    ]);
    params.extend(
        [
            ("data_type", input.data_type),
            ("regex", input.regex),
            ("JSONPath", input.json_path),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key.into(), value))),
    );
    let outcome = match summarize_results(operation, &params, &request.prior_results) {
        Ok(summary) => Observation {
            exit_code: 0,
            stdout: serde_yaml::to_string(&summary).map_err(|error| {
                ModuleError::Infrastructure {
                    message: format!("cannot serialize statistics observation: {error}"),
                }
            })?,
            stderr: String::new(),
        },
        Err(stderr) => Observation {
            exit_code: 1,
            stdout: String::new(),
            stderr,
        },
    };
    Ok(outcome)
}

fn run_aggregation(
    operation: &str,
    values: &NativeParameters,
    request: &AttemptContext,
) -> Result<Observation, ModuleError> {
    let outcome = thot_test_logic::aggregation::run(operation, values, &request.prior_results)
        .map_err(|message| ModuleError::InvalidRequest { message })?;
    Ok(Observation {
        exit_code: outcome.exit_code,
        stdout: outcome.stdout,
        stderr: outcome.stderr,
    })
}

fn run_csv_import(values: &NativeParameters) -> Result<Observation, ModuleError> {
    let filepath = values
        .get("filepath")
        .and_then(Value::as_str)
        .ok_or_else(|| ModuleError::InvalidRequest {
            message: "import/csv requires a staged filepath".into(),
        })?;
    let external_id = values.get("external_id").and_then(Value::as_str);
    let delivery_name = values.get("delivery_name").and_then(Value::as_str);
    let outcome =
        thot_test_logic::csv_import::import_process_result(filepath, external_id, delivery_name)
            .map_err(|message| ModuleError::InvalidRequest { message })?;
    Ok(Observation {
        exit_code: outcome.exit_code,
        stdout: outcome.stdout,
        stderr: outcome.stderr,
    })
}
