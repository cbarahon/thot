//! Shared selection and join operations over earlier execution observations.
use chrono::{DateTime, NaiveDate};
use regex::Regex;
use serde_json::Value;
use serde_json_path::JsonPath;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessObservation {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub source_test_id: Option<String>,
}

pub fn run(
    operation: &str,
    parameters: &BTreeMap<String, Value>,
    prior_results: &[Value],
) -> Result<ProcessObservation, String> {
    let selectors = string_list(parameters.get("tests"))?;
    if selectors.is_empty() {
        return Err("aggregation test parameter tests must list at least one test".into());
    }
    let selected = select_results(&selectors, prior_results);
    match operation {
        "aggr/select" => select(parameters, &selected),
        "aggr/join" => join(parameters, &selected),
        other => Err(format!("unsupported aggregation operation {other:?}")),
    }
}

fn select(
    parameters: &BTreeMap<String, Value>,
    selected: &[&Value],
) -> Result<ProcessObservation, String> {
    let property = parameter_text(parameters, "property").unwrap_or("exit_code");
    let condition = parameter_text(parameters, "condition").unwrap_or("==");
    let implicit_default = property == "exit_code" && condition == "==";
    let expected = parameters
        .get("value")
        .map(value_text)
        .transpose()?
        .or_else(|| implicit_default.then(|| "0".into()));
    let mut matches = Vec::new();
    for result in selected {
        let Some(candidate) = crate::properties::property_value(result, property) else {
            continue;
        };
        if evaluate_condition(candidate, expected.as_deref(), condition)? {
            matches.push(*result);
        }
    }
    match matches.as_slice() {
        [result] => Ok(observation_from(result)),
        [] => Ok(failed(
            "aggr/select found no observation matching the requested condition",
        )),
        _ => Ok(failed(format!(
            "aggr/select found {} observations matching the requested condition; select one",
            matches.len()
        ))),
    }
}

fn join(
    parameters: &BTreeMap<String, Value>,
    selected: &[&Value],
) -> Result<ProcessObservation, String> {
    let property = parameter_text(parameters, "filter_property");
    let condition = parameter_text(parameters, "filter_condition");
    let value = parameters.get("filter_value").map(value_text).transpose()?;
    if property.is_some() != condition.is_some() {
        return Err(
            "aggr/join filtering requires both filter_property and filter_condition".into(),
        );
    }
    let mut stdout = String::new();
    let mut stderr = String::new();
    let mut exit_code = 0;
    for result in selected {
        if let (Some(property), Some(condition)) = (property, condition) {
            let Some(candidate) = crate::properties::property_value(result, property) else {
                continue;
            };
            if !evaluate_condition(candidate, value.as_deref(), condition)? {
                continue;
            }
        }
        append_text(&mut stdout, result["stdout"].as_str().unwrap_or_default());
        append_text(&mut stderr, result["stderr"].as_str().unwrap_or_default());
        if result["exit_code"].as_i64() != Some(0) {
            exit_code = 1;
        }
    }
    Ok(ProcessObservation {
        exit_code,
        stdout,
        stderr,
        source_test_id: None,
    })
}

fn select_results<'a>(selectors: &[String], results: &'a [Value]) -> Vec<&'a Value> {
    let mut seen = HashSet::new();
    let mut selected = Vec::new();
    for selector in selectors {
        for result in results {
            let id = result["test_id"].as_str().unwrap_or_default();
            if selects_test_result(selector, id) && seen.insert(id.to_owned()) {
                selected.push(result);
            }
        }
    }
    selected
}

fn selects_test_result(selector: &str, test_id: &str) -> bool {
    test_id == selector
        || test_id
            .strip_prefix(selector)
            .and_then(|suffix| suffix.strip_prefix('_'))
            .is_some_and(|digits| {
                digits.len() >= 2 && digits.bytes().all(|byte| byte.is_ascii_digit())
            })
}

fn evaluate_condition(
    candidate: &Value,
    expected: Option<&str>,
    condition: &str,
) -> Result<bool, String> {
    if let Some(expression) = condition
        .strip_prefix("r'")
        .and_then(|value| value.strip_suffix('\''))
    {
        let regex =
            Regex::new(expression).map_err(|error| format!("invalid condition regex: {error}"))?;
        let text =
            crate::properties::property_text(candidate).unwrap_or_else(|| candidate.to_string());
        return Ok(regex.is_match(&text));
    }
    if let Some(expression) = condition
        .strip_prefix("json'")
        .and_then(|value| value.strip_suffix('\''))
    {
        let document = crate::properties::parse_document(candidate, "condition candidate")?;
        let path = JsonPath::parse(expression)
            .map_err(|error| format!("invalid condition JSONPath: {error}"))?;
        return Ok(!path.query(&document).all().is_empty());
    }
    let expected = expected.ok_or_else(|| format!("condition {condition:?} requires a value"))?;
    let actual = crate::properties::property_text(candidate)
        .ok_or("comparison condition requires a scalar candidate value")?;
    if condition == "contains" {
        return Ok(actual.contains(expected));
    }
    let ordering = compare_scalars(&actual, expected);
    Ok(match condition {
        "==" => ordering == std::cmp::Ordering::Equal,
        "!=" => ordering != std::cmp::Ordering::Equal,
        "<" => ordering == std::cmp::Ordering::Less,
        "<=" => ordering != std::cmp::Ordering::Greater,
        ">" => ordering == std::cmp::Ordering::Greater,
        ">=" => ordering != std::cmp::Ordering::Less,
        other => return Err(format!("unsupported comparison condition {other:?}")),
    })
}

fn compare_scalars(left: &str, right: &str) -> std::cmp::Ordering {
    if let (Ok(left), Ok(right)) = (left.parse::<f64>(), right.parse::<f64>())
        && left.is_finite()
        && right.is_finite()
    {
        return left.total_cmp(&right);
    }
    if let (Ok(left), Ok(right)) = (
        NaiveDate::parse_from_str(left, "%Y-%m-%d"),
        NaiveDate::parse_from_str(right, "%Y-%m-%d"),
    ) {
        return left.cmp(&right);
    }
    if let (Ok(left), Ok(right)) = (
        DateTime::parse_from_rfc3339(left),
        DateTime::parse_from_rfc3339(right),
    ) {
        return left.cmp(&right);
    }
    left.cmp(right)
}

fn observation_from(result: &Value) -> ProcessObservation {
    ProcessObservation {
        exit_code: result["exit_code"]
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .unwrap_or(1),
        stdout: result["stdout"].as_str().unwrap_or_default().into(),
        stderr: result["stderr"].as_str().unwrap_or_default().into(),
        source_test_id: result["test_id"].as_str().map(str::to_owned),
    }
}

fn failed(message: impl Into<String>) -> ProcessObservation {
    let message = message.into();
    ProcessObservation {
        exit_code: 1,
        stdout: String::new(),
        stderr: message,
        source_test_id: None,
    }
}

fn append_text(output: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    output.push_str(text);
    if !output.ends_with('\n') {
        output.push('\n');
    }
}

fn string_list(value: Option<&Value>) -> Result<Vec<String>, String> {
    match value {
        Some(Value::String(value)) => Ok(value
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect()),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "test selectors must be strings".into())
            })
            .collect(),
        _ => Err("aggregation test requires parameter tests".into()),
    }
}

fn parameter_text<'a>(parameters: &'a BTreeMap<String, Value>, name: &str) -> Option<&'a str> {
    parameters.get(name).and_then(Value::as_str)
}

fn value_text(value: &Value) -> Result<String, String> {
    crate::properties::property_text(value).ok_or_else(|| "comparison value must be scalar".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn select_uses_prior_observation_and_preserves_nonzero_recovery() {
        let rows = vec![
            json!({"test_id":"boot_01","status":"completed","exit_code":1,"stdout":"failed"}),
            json!({"test_id":"boot_02","status":"completed","exit_code":2,"stdout":"recovered","stderr":""}),
        ];
        let parameters = BTreeMap::from([
            ("tests".into(), json!(["boot"])),
            ("property".into(), json!("exit_code")),
            ("condition".into(), json!("==")),
            ("value".into(), json!(2)),
        ]);
        let result = run("aggr/select", &parameters, &rows).unwrap();
        assert_eq!(result.exit_code, 2);
        assert_eq!(result.stdout, "recovered");
    }

    #[test]
    fn join_preserves_order_and_separates_streams() {
        let rows = vec![
            json!({"test_id":"first","exit_code":0,"stdout":"one","stderr":""}),
            json!({"test_id":"second","exit_code":0,"stdout":"two","stderr":"note"}),
        ];
        let parameters = BTreeMap::from([("tests".into(), json!(["first", "second"]))]);
        let result = run("aggr/join", &parameters, &rows).unwrap();
        assert_eq!(result.exit_code, 0);
        assert_eq!(result.stdout, "one\ntwo\n");
        assert_eq!(result.stderr, "note\n");
    }

    #[test]
    fn select_supports_scalar_comparisons_and_preserves_imported_exit_101() {
        let rows = vec![json!({"test_id":"second","exit_code":101,"stdout":"measured"})];
        for (condition, expected) in [
            ("==", "101"),
            ("!=", "0"),
            (">", "100"),
            (">=", "101"),
            ("<", "102"),
            ("<=", "101"),
        ] {
            let parameters = BTreeMap::from([
                ("tests".into(), json!(["second"])),
                ("property".into(), json!("exit_code")),
                ("condition".into(), json!(condition)),
                ("value".into(), json!(expected.parse::<i32>().unwrap())),
            ]);
            let result = run("aggr/select", &parameters, &rows).unwrap();
            assert_eq!(result.exit_code, 101, "condition {condition}");
            assert_eq!(result.stdout, "measured");
        }
    }

    #[test]
    fn select_and_join_reject_invalid_regex_and_jsonpath_conditions() {
        let rows = vec![json!({"test_id":"one","stdout":"value"})];
        for condition in ["r'['", "json'not-a-path'"] {
            let parameters = BTreeMap::from([
                ("tests".into(), json!(["one"])),
                ("property".into(), json!("stdout")),
                ("condition".into(), json!(condition)),
            ]);
            assert!(run("aggr/select", &parameters, &rows).is_err());
        }
    }
}
