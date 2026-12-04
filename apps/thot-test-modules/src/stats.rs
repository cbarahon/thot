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
    let summarize = |rows: &[Value]| {
        let observation = summarize_results(operation, &params, rows)?;
        serde_yaml::to_string(&observation).map_err(|error| error.to_string())
    };
    Ok(match summarize(&request.prior_results) {
        Ok(stdout) => Observation {
            exit_code: 0,
            stdout,
            stderr: String::new(),
        },
        Err(stderr) => Observation {
            exit_code: 1,
            stdout: String::new(),
            stderr,
        },
    })
}
