use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, process::ExitCode};
use thot_core::native_test::{ModuleError, Observation, TestRequest};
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
struct Parameters {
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
    serve(run)
}

fn run(request: &TestRequest, _: &mut TestContext<'_>) -> Result<Observation, ModuleError> {
    if request.operation == "import/csv" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct CsvParameters {
            filepath: String,
            external_id: Option<String>,
            delivery_name: Option<String>,
        }
        let input: CsvParameters = parameters(request)?;
        let result = thot_test_logic::csv_import::import_process_result(
            &input.filepath,
            input.external_id.as_deref(),
            input.delivery_name.as_deref(),
        )
        .map_err(|message| ModuleError::InvalidRequest { message })?;
        return Ok(Observation {
            exit_code: result.exit_code,
            stdout: result.stdout,
            stderr: result.stderr,
        });
    }
    if matches!(request.operation.as_str(), "aggr/select" | "aggr/join") {
        let values = request.parameters.clone().into_iter().collect();
        let result =
            thot_test_logic::aggregation::run(&request.operation, &values, &request.prior_results)
                .map_err(|message| ModuleError::InvalidRequest { message })?;
        return Ok(Observation {
            exit_code: result.exit_code,
            stdout: result.stdout,
            stderr: result.stderr,
        });
    }
    let input: Parameters = parameters(request)?;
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
        let observation = summarize_results(&request.operation, &params, rows)?;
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
