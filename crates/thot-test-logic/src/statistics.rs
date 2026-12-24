use chrono::{DateTime, NaiveDate};
use regex::Regex;
use serde_json::{Value, json};
use serde_json_path::JsonPath;
use std::cmp::Ordering;
use std::collections::BTreeMap;

const STATISTICS: &[&str] = &[
    "max", "min", "avg", "freq", "p1", "p5", "p10", "p20", "p30", "p40", "p50", "p60", "p70",
    "p80", "p90", "p95", "p99", "var", "std",
];

pub fn valid_statistic(statistic: &str) -> bool {
    STATISTICS.contains(&statistic)
}

/// Calculate every statistic available for the selected scalar data type.
fn summarize_values(values: &[String], data_type: &str) -> Result<Value, String> {
    if values.is_empty() {
        return Err("no extracted values are available for statistical summary".into());
    }
    let samples = values
        .iter()
        .map(|value| parse_scalar(value, data_type, "extracted value"))
        .collect::<Result<Vec<_>, _>>()?;
    let mut summary = serde_json::Map::new();
    summary.insert("count".into(), json!(samples.len()));
    for name in STATISTICS {
        if data_type != "number" && matches!(*name, "avg" | "var" | "std")
            || data_type != "number" && name.starts_with('p')
        {
            continue;
        }
        let value = calculate_statistic(&samples, name, data_type)?;
        summary.insert((*name).into(), value.to_json());
    }
    Ok(Value::Object(summary))
}

#[derive(Clone, Debug)]
pub enum Scalar {
    Number(f64),
    Text(String),
    Date(NaiveDate),
    DateTime(DateTime<chrono::FixedOffset>),
}

impl Scalar {
    pub fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => {
                left.partial_cmp(right).unwrap_or(Ordering::Equal)
            }
            (Self::Text(left), Self::Text(right)) => left.cmp(right),
            (Self::Date(left), Self::Date(right)) => left.cmp(right),
            (Self::DateTime(left), Self::DateTime(right)) => left.cmp(right),
            _ => Ordering::Equal,
        }
    }

    pub fn as_text(&self) -> String {
        match self {
            Self::Number(value) => value.to_string(),
            Self::Text(value) => value.clone(),
            Self::Date(value) => value.format("%Y-%m-%d").to_string(),
            Self::DateTime(value) => value.to_rfc3339(),
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Self::Number(value) => json!(value),
            _ => json!(self.as_text()),
        }
    }
}

pub fn parse_scalar(value: &str, data_type: &str, label: &str) -> Result<Scalar, String> {
    match data_type {
        "number" => crate::properties::parse_finite_number(value, label).map(Scalar::Number),
        "text" => Ok(Scalar::Text(value.to_owned())),
        "date" => NaiveDate::parse_from_str(value, "%Y-%m-%d")
            .map(Scalar::Date)
            .map_err(|error| format!("{label} is not a YYYY-MM-DD date: {error}")),
        "datetime" => DateTime::parse_from_rfc3339(value)
            .map(Scalar::DateTime)
            .map_err(|error| format!("{label} is not an RFC 3339 datetime: {error}")),
        other => Err(format!("unsupported statistical data_type {other:?}")),
    }
}

pub fn calculate_statistic(
    samples: &[Scalar],
    name: &str,
    data_type: &str,
) -> Result<Scalar, String> {
    if samples.is_empty() {
        return Err(format!("cannot calculate {name} without samples"));
    }
    let numeric = || -> Result<Vec<f64>, String> {
        if data_type != "number" {
            return Err(format!("statistic {name:?} requires data_type number"));
        }
        samples
            .iter()
            .map(|sample| match sample {
                Scalar::Number(value) => Ok(*value),
                _ => Err("numeric statistic received a non-number sample".into()),
            })
            .collect()
    };

    match name {
        "max" => samples
            .iter()
            .max_by(|left, right| left.compare(right))
            .cloned()
            .ok_or_else(|| "cannot calculate max without samples".into()),
        "min" => samples
            .iter()
            .min_by(|left, right| left.compare(right))
            .cloned()
            .ok_or_else(|| "cannot calculate min without samples".into()),
        "freq" => {
            let mut sorted = samples.to_vec();
            sorted.sort_by(Scalar::compare);
            let mut best: Option<(Scalar, usize)> = None;
            let mut index = 0;
            while index < sorted.len() {
                let value = sorted[index].clone();
                let mut end = index + 1;
                while end < sorted.len() && sorted[end].compare(&value) == Ordering::Equal {
                    end += 1;
                }
                if best.as_ref().is_none_or(|(_, count)| end - index > *count) {
                    best = Some((value, end - index));
                }
                index = end;
            }
            best.map(|(value, _)| value)
                .ok_or_else(|| "cannot calculate freq without samples".into())
        }
        "avg" => {
            let values = numeric()?;
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            finite_statistic(mean, name)
        }
        "var" | "std" => {
            let values = numeric()?;
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            let variance = values
                .iter()
                .map(|value| (value - mean).powi(2))
                .sum::<f64>()
                / values.len() as f64;
            finite_statistic(
                if name == "var" {
                    variance
                } else {
                    variance.sqrt()
                },
                name,
            )
        }
        percentile => {
            let Some(percent) = percentile
                .strip_prefix('p')
                .and_then(|value| value.parse::<u32>().ok())
            else {
                return Err(format!("unknown statistical measure {name:?}"));
            };
            if !valid_statistic(percentile) {
                return Err(format!("unknown statistical measure {name:?}"));
            }
            let mut values = numeric()?;
            values.sort_by(f64::total_cmp);
            let position = (values.len() - 1) as f64 * f64::from(percent) / 100.0;
            let lower = position.floor() as usize;
            let upper = position.ceil() as usize;
            let fraction = position - lower as f64;
            finite_statistic(
                values[lower] + (values[upper] - values[lower]) * fraction,
                name,
            )
        }
    }
}

fn finite_statistic(value: f64, name: &str) -> Result<Scalar, String> {
    if value.is_finite() {
        Ok(Scalar::Number(value))
    } else {
        Err(format!("statistic {name:?} is not finite"))
    }
}

/// Extract statistics from results in the current evaluation unit.
pub fn summarize_results(
    reference: &str,
    parameters: &BTreeMap<String, String>,
    prior_results: &[Value],
) -> Result<Value, String> {
    let selected_tests = match parameters.get("tests") {
        Some(value) => value
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>(),
        None => return Err("stats test requires parameter tests".into()),
    };
    summarize_selected_results(reference, parameters, &selected_tests, prior_results)
}

pub fn summarize_selected_results(
    reference: &str,
    parameters: &BTreeMap<String, String>,
    selected_tests: &[&str],
    prior_results: &[Value],
) -> Result<Value, String> {
    if selected_tests.is_empty() {
        return Err("stats test parameter tests must list at least one test".into());
    }
    let property = required_parameter(parameters, "property")?;
    let data_type = parameters
        .get("data_type")
        .map(String::as_str)
        .unwrap_or("number");
    if !matches!(data_type, "number" | "text" | "date" | "datetime") {
        return Err("stats test data_type must be number, text, date, or datetime".into());
    }

    let expression = match reference {
        "stats/regex_extract" => Some(required_parameter(parameters, "regex")?),
        "stats/yaml_extract" => match parameters
            .get("JSONPath")
            .or_else(|| parameters.get("jsonpath"))
            .map(String::as_str)
            .filter(|value| !value.is_empty())
        {
            Some(value) => Some(value),
            None => return Err("stats/yaml_extract requires parameter JSONPath".into()),
        },
        unknown => return Err(format!("unsupported stats test {unknown:?}")),
    };
    if reference == "stats/regex_extract" {
        match Regex::new(expression.unwrap_or_default()) {
            Ok(regex) if regex.captures_len() >= 2 => {}
            Ok(_) => return Err("stats/regex_extract regex needs a capture group".into()),
            Err(error) => return Err(format!("invalid regex: {error}")),
        }
    } else if let Err(error) = JsonPath::parse(expression.unwrap_or_default()) {
        return Err(format!("invalid JSONPath: {error}"));
    }

    let mut values = Vec::new();
    let mut ignored_count = 0usize;
    for result in prior_results {
        let test_id = result["test_id"].as_str().unwrap_or_default();
        if !selected_tests
            .iter()
            .any(|selector| selects_test_result(selector, test_id))
        {
            continue;
        }
        match extract_value(reference, result, property, parameters) {
            Ok(value) => values.push(value),
            Err(_) => ignored_count += 1,
        }
    }
    if values.is_empty() {
        return Err(format!(
            "no selected test results contain an extractable value for property {property:?}"
        ));
    }
    let mut summary = summarize_values(&values, data_type)?;
    summary["ignored_count"] = json!(ignored_count);
    Ok(summary)
}

fn extract_value(
    test_reference: &str,
    result: &Value,
    property: &str,
    parameters: &BTreeMap<String, String>,
) -> Result<String, String> {
    let property_value = crate::properties::property_value(result, property)
        .ok_or_else(|| format!("test result property {property:?} does not exist"))?;
    if test_reference == "stats/regex_extract" {
        let expression = parameters
            .get("regex")
            .map(String::as_str)
            .ok_or("stats/regex_extract requires parameter regex")?;
        let regex = Regex::new(expression).map_err(|error| format!("invalid regex: {error}"))?;
        let text = crate::properties::property_text(property_value)
            .ok_or_else(|| format!("property {property:?} is not a scalar value"))?;
        return regex
            .captures(&text)
            .and_then(|captures| captures.get(1))
            .map(|capture| capture.as_str().to_owned())
            .ok_or_else(|| {
                "regex did not match a capture group in the selected test result".into()
            });
    }

    let expression = parameters
        .get("JSONPath")
        .or_else(|| parameters.get("jsonpath"))
        .map(String::as_str)
        .ok_or("stats/yaml_extract requires parameter JSONPath")?;
    let path = JsonPath::parse(expression).map_err(|error| format!("invalid JSONPath: {error}"))?;
    let document = crate::properties::parse_document(property_value, property)?;
    let selected = path
        .query(&document)
        .exactly_one()
        .map_err(|error| format!("JSONPath must select exactly one value: {error}"))?;
    crate::properties::property_text(selected)
        .ok_or_else(|| format!("JSONPath {expression:?} selected a non-scalar value"))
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

fn required_parameter<'a>(
    parameters: &'a BTreeMap<String, String>,
    name: &str,
) -> Result<&'a str, String> {
    parameters
        .get(name)
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("stats test requires parameter {name:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn params(property: &str, data_type: &str) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("property".into(), property.into()),
            ("data_type".into(), data_type.into()),
            ("regex".into(), r"value=(.+)".into()),
            ("JSONPath".into(), "$.value".into()),
        ])
    }

    #[test]
    fn regex_extract_summarizes_numbers_and_text_from_multiple_sources() {
        let rows = vec![
            json!({"test_id":"first","stdout":"value=2"}),
            json!({"test_id":"second","stdout":"value=4"}),
        ];
        let number = summarize_selected_results(
            "stats/regex_extract",
            &params("stdout", "number"),
            &["first", "second"],
            &rows,
        )
        .unwrap();
        assert_eq!(number["avg"], 3.0);
        assert_eq!(number["count"], 2);
        let text = summarize_selected_results(
            "stats/regex_extract",
            &params("stdout", "text"),
            &["first", "second"],
            &rows,
        )
        .unwrap();
        assert_eq!(text["min"], "2");
        assert_eq!(text["max"], "4");
    }

    #[test]
    fn yaml_extract_supports_date_and_datetime_and_rejects_bad_jsonpath() {
        let rows = vec![
            json!({"test_id":"date_01","stdout":"value: \"2026-01-02\"\n"}),
            json!({"test_id":"date_02","stdout":"value: \"2026-01-03\"\n"}),
        ];
        let mut date = params("stdout", "date");
        date.remove("regex");
        assert_eq!(
            summarize_selected_results("stats/yaml_extract", &date, &["date"], &rows).unwrap()["min"],
            "2026-01-02"
        );
        let mut datetime = params("stdout", "datetime");
        datetime.remove("regex");
        datetime.insert("JSONPath".into(), "$.value".into());
        let rows =
            vec![json!({"test_id":"clock_01","stdout":"{\"value\":\"2026-01-02T10:00:00Z\"}"})];
        assert_eq!(
            summarize_selected_results("stats/yaml_extract", &datetime, &["clock"], &rows).unwrap()
                ["min"],
            "2026-01-02T10:00:00+00:00"
        );
        date.insert("JSONPath".into(), "not a path".into());
        assert!(summarize_selected_results("stats/yaml_extract", &date, &["date"], &rows).is_err());
    }

    #[test]
    fn regex_without_capture_group_is_rejected() {
        let rows = vec![json!({"test_id":"one","stdout":"value=1"})];
        let mut input = params("stdout", "number");
        input.insert("regex".into(), "value=\\d+".into());
        assert!(
            summarize_selected_results("stats/regex_extract", &input, &["one"], &rows)
                .unwrap_err()
                .contains("capture group")
        );
    }
}
