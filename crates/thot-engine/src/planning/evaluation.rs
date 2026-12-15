//! Purpose: Compile frozen on-demand checks, reviews, rubrics, and grade rules.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-15.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};
use thot_core::on_demand::{Result, keys, list, map, string};

use super::{id, unsupported_unless_empty, workflow::Node};

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Evaluation {
    pub(crate) checks: BTreeMap<String, Check>,
    #[serde(default)]
    pub(crate) marks: BTreeMap<String, Mark>,
    pub(crate) rubrics: BTreeMap<String, Rubric>,
    pub(crate) grades: BTreeMap<String, Grade>,
}

/// A normalized mark calculated from resolved checks or earlier marks.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Mark {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    pub(crate) inputs: Vec<String>,
    pub(crate) calculation: String,
    pub(crate) weights: Vec<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Check {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    pub(crate) tests: Vec<String>,
    pub(crate) predicate: Predicate,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Predicate {
    ExitCode {
        equals: u8,
    },
    Regex {
        field: String,
        #[serde(
            serialize_with = "serialize_regex",
            deserialize_with = "deserialize_regex"
        )]
        pattern: Regex,
    },
    JsonPath {
        field: String,
        path: String,
    },
    Review {
        prompt: String,
    },
}

fn deserialize_regex<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Regex, D::Error> {
    Regex::new(&String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

fn serialize_regex<S: serde::Serializer>(
    value: &Regex,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(value.as_str())
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Criterion {
    pub(crate) input: String,
    pub(crate) weight: f64,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Rubric {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    pub(crate) calculation: String,
    pub(crate) scale: f64,
    pub(crate) criteria: Vec<Criterion>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Grade {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    pub(crate) calculation: String,
    pub(crate) scale: f64,
    pub(crate) rubrics: Vec<String>,
    pub(crate) weights: Vec<f64>,
    pub(crate) not_delivered_mark: Option<f64>,
}

/// Read an optional human-facing label or description from an evaluation rule.
///
/// # Parameters
/// - `value`: evaluation rule mapping.
/// - `key`: metadata field name to read.
/// - `path`: rule path used to report type errors.
fn optional_text(value: &Value, key: &str, path: &str) -> Result<Option<String>> {
    value
        .get(key)
        .map(|field| string(field, &format!("{path}.{key}")).map(str::to_owned))
        .transpose()
}

/// Compile the supported evaluation contract from an assessment and its frozen workflow nodes.
///
/// # Parameters
/// - `assessment`: resolved assessment YAML mapping.
/// - `nodes`: workflow nodes available as check evidence.
pub(super) fn compile(assessment: &Value, nodes: &[Node]) -> Result<Evaluation> {
    unsupported_unless_empty(assessment, "", "extern", false)?;
    if let Some(reports) = assessment.get("reports") {
        keys(reports, "reports", &["formats", "view"])?;
        if let Some(formats) = reports.get("formats")
            && list(formats, "reports.formats")? != [Value::from("terminal")]
        {
            return Err("reports.formats: only the terminal report is supported".into());
        }
        operation(reports, "view", "instructor", "reports")?;
    }
    let mut ids = BTreeSet::new();
    let mut checks = BTreeMap::new();
    let mut marks = BTreeMap::new();
    let mut rubrics = BTreeMap::new();
    let mut grades = BTreeMap::new();
    let empty = Mapping::new();
    for (name, value) in section(assessment, "checks", &empty)? {
        let (name, path) = register(name, "checks", &mut ids)?;
        keys(
            value,
            &path,
            &[
                "name",
                "description",
                "tests",
                "operation",
                "parameters",
                "decode",
                "match",
                "applicable_if",
                "round_digits",
            ],
        )?;
        reject_extras(value, &path)?;
        operation(value, "match", "all", &path)?;
        let decode = value
            .get("decode")
            .map(|value| string(value, &format!("{path}.decode")))
            .transpose()?
            .unwrap_or("none");
        if !matches!(decode, "none" | "stdout") {
            return Err(format!("{path}.decode: expected none or stdout"));
        }
        let kind = value
            .get("operation")
            .map(|value| string(value, &format!("{path}.operation")))
            .transpose()?
            .unwrap_or("exit_code");
        let tests = references(
            value,
            "tests",
            &path,
            |id| nodes.iter().any(|node| node.id == id),
            kind == "review",
        )?;
        let parameters = value
            .get("parameters")
            .cloned()
            .unwrap_or_else(|| Value::Mapping(Mapping::new()));
        let field = format!("{path}.parameters");
        let predicate = match kind {
            "exit_code" => {
                keys(&parameters, &field, &["equals"])?;
                let equals = parameters
                    .get("equals")
                    .map_or(Some(0), Value::as_u64)
                    .and_then(|value| u8::try_from(value).ok())
                    .ok_or_else(|| format!("{field}.equals: expected exit code 0..=255"))?;
                Predicate::ExitCode { equals }
            }
            "regex" => {
                keys(&parameters, &field, &["field", "pattern"])?;
                let stream = parameters
                    .get("field")
                    .map(|value| string(value, &format!("{field}.field")))
                    .transpose()?
                    .unwrap_or("stdout");
                if !matches!(stream, "stdout" | "stderr") {
                    return Err(format!("{field}.field: expected stdout or stderr"));
                }
                let regex = string(&parameters["pattern"], &format!("{field}.pattern"))?;
                let pattern =
                    Regex::new(regex).map_err(|error| format!("{field}.pattern: {error}"))?;
                Predicate::Regex {
                    field: stream.to_owned(),
                    pattern,
                }
            }
            "jsonpath" => {
                if decode != "stdout" {
                    return Err(format!("{path}.decode: jsonpath checks require stdout"));
                }
                keys(&parameters, &field, &["predicate"])?;
                let path = string(&parameters["predicate"], &format!("{field}.predicate"))?;
                validate_jsonpath(path, &format!("{field}.predicate"))?;
                Predicate::JsonPath {
                    field: "stdout".into(),
                    path: path.into(),
                }
            }
            "review" => {
                keys(&parameters, &field, &["prompt"])?;
                let prompt = string(&parameters["prompt"], &format!("{field}.prompt"))?;
                if prompt.trim().is_empty() {
                    return Err(format!(
                        "{field}.prompt: expected a non-empty review prompt"
                    ));
                }
                Predicate::Review {
                    prompt: prompt.into(),
                }
            }
            _ => {
                return Err(format!(
                    "{path}.operation: unsupported check operation {kind:?}"
                ));
            }
        };
        checks.insert(
            name,
            Check {
                name: optional_text(value, "name", &path)?,
                description: optional_text(value, "description", &path)?,
                tests,
                predicate,
            },
        );
    }
    for (name, value) in section(assessment, "marks", &empty)? {
        let (name, path) = register(name, "marks", &mut ids)?;
        keys(
            value,
            &path,
            &["name", "description", "inputs", "calculation", "weights"],
        )?;
        reject_extras(value, &path)?;
        let inputs = references(
            value,
            "inputs",
            &path,
            |id| checks.contains_key(id) || marks.contains_key(id),
            false,
        )?;
        let calculation = value
            .get("calculation")
            .map(|v| string(v, &format!("{path}.calculation")))
            .transpose()?
            .unwrap_or("avg");
        if !matches!(
            calculation,
            "avg" | "weighted_avg" | "min" | "max" | "median"
        ) {
            return Err(format!(
                "{path}.calculation: unsupported mark calculation {calculation:?}"
            ));
        }
        let weights = if calculation == "weighted_avg" {
            let values = list(
                value
                    .get("weights")
                    .ok_or_else(|| format!("{path}.weights: required for weighted_avg"))?,
                &format!("{path}.weights"),
            )?;
            let weights = values
                .iter()
                .enumerate()
                .map(|(index, weight)| {
                    positive(Some(weight), 1.0, &format!("{path}.weights[{index}]"))
                })
                .collect::<Result<Vec<_>>>()?;
            if weights.len() != inputs.len() {
                return Err(format!("{path}.weights: expected one weight per input"));
            }
            weights
        } else {
            if value.get("weights").is_some() {
                return Err(format!("{path}.weights: only valid with weighted_avg"));
            }
            vec![]
        };
        marks.insert(
            name,
            Mark {
                name: optional_text(value, "name", &path)?,
                description: optional_text(value, "description", &path)?,
                inputs,
                calculation: calculation.into(),
                weights,
            },
        );
    }
    for (name, value) in section(assessment, "rubrics", &empty)? {
        let (name, path) = register(name, "rubrics", &mut ids)?;
        keys(
            value,
            &path,
            &[
                "name",
                "description",
                "criteria",
                "calculation",
                "scale",
                "applicable_if",
                "round_digits",
            ],
        )?;
        reject_extras(value, &path)?;
        if value["calculation"].as_str() != Some("weighted_sum") {
            return Err(format!(
                "{path}.calculation: only weighted_sum is supported for rubrics"
            ));
        }
        let scale = positive(value.get("scale"), 10.0, &format!("{path}.scale"))?;
        let mut criteria = Vec::new();
        let mut seen = BTreeSet::new();
        let mut total = 0.0;
        for (index, criterion) in list(&value["criteria"], &format!("{path}.criteria"))?
            .iter()
            .enumerate()
        {
            let field = format!("{path}.criteria[{index}]");
            keys(criterion, &field, &["input", "weight"])?;
            let input = id(&criterion["input"], &format!("{field}.input"))?;
            if (!checks.contains_key(input) && !marks.contains_key(input)) || !seen.insert(input) {
                return Err(format!(
                    "{field}.input: unknown or duplicate check {input:?}"
                ));
            }
            let weight = positive(criterion.get("weight"), 1.0, &format!("{field}.weight"))?;
            total += weight;
            if total > scale {
                return Err(format!(
                    "{field}.weight: maximum rubric points exceed its scale {scale}"
                ));
            }
            criteria.push(Criterion {
                input: input.to_owned(),
                weight,
            });
        }
        if criteria.is_empty() {
            return Err(format!("{path}.criteria: expected at least one criterion"));
        }
        rubrics.insert(
            name,
            Rubric {
                name: optional_text(value, "name", &path)?,
                description: optional_text(value, "description", &path)?,
                calculation: "weighted_sum".into(),
                scale,
                criteria,
            },
        );
    }
    for (name, value) in section(assessment, "grades", &empty)? {
        let (name, path) = register(name, "grades", &mut ids)?;
        keys(
            value,
            &path,
            &[
                "name",
                "description",
                "rubrics",
                "weights",
                "calculation",
                "scale",
                "not_delivered_mark",
                "applicable_if",
                "round_digits",
            ],
        )?;
        reject_extras(value, &path)?;
        operation(value, "calculation", "weighted_avg", &path)?;
        let scale = positive(value.get("scale"), 10.0, &format!("{path}.scale"))?;
        let references = references(
            value,
            "rubrics",
            &path,
            |id| rubrics.contains_key(id),
            false,
        )?;
        let weights = match value.get("weights") {
            None => vec![1.0; references.len()],
            Some(weights) => list(weights, &format!("{path}.weights"))?
                .iter()
                .enumerate()
                .map(|(index, weight)| {
                    positive(Some(weight), 1.0, &format!("{path}.weights[{index}]"))
                })
                .collect::<Result<Vec<_>>>()?,
        };
        if weights.len() != references.len() || !weights.iter().sum::<f64>().is_finite() {
            return Err(format!(
                "{path}.weights: expected an aligned list with a finite total"
            ));
        }
        if value
            .get("not_delivered_mark")
            .is_some_and(|value| !value.is_null())
        {
            return Err(format!("{path}.not_delivered_mark: only null is supported"));
        }
        if !grades.is_empty() {
            return Err(format!("{path}: only one final grade is supported"));
        }
        grades.insert(
            name,
            Grade {
                name: optional_text(value, "name", &path)?,
                description: optional_text(value, "description", &path)?,
                calculation: "weighted_avg".into(),
                scale,
                rubrics: references,
                weights,
                not_delivered_mark: None,
            },
        );
    }
    Ok(Evaluation {
        checks,
        marks,
        rubrics,
        grades,
    })
}

fn section<'a>(value: &'a Value, field: &str, empty: &'a Mapping) -> Result<&'a Mapping> {
    value
        .get(field)
        .map(|value| map(value, field))
        .transpose()
        .map(|value| value.unwrap_or(empty))
}

fn register(key: &Value, section: &str, ids: &mut BTreeSet<String>) -> Result<(String, String)> {
    let name = id(key, section)?;
    let path = format!("{section}.{name}");
    if !ids.insert(name.to_owned()) {
        return Err(format!("{path}: duplicate evaluation ID"));
    }
    Ok((name.to_owned(), path))
}

fn reject_extras(value: &Value, field: &str) -> Result<()> {
    for unsupported in ["applicable_if", "round_digits"] {
        if value.get(unsupported).is_some() {
            return Err(format!(
                "{field}.{unsupported}: unsupported evaluation policy"
            ));
        }
    }
    Ok(())
}

fn operation(value: &Value, key: &str, expected: &str, path: &str) -> Result<()> {
    if value
        .get(key)
        .is_some_and(|value| value.as_str() != Some(expected))
    {
        return Err(format!("{path}.{key}: only {expected} is supported"));
    }
    Ok(())
}

fn positive(value: Option<&Value>, default: f64, field: &str) -> Result<f64> {
    value
        .map_or(Some(default), Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .ok_or_else(|| format!("{field}: expected a positive finite number"))
}

/// Validate unique references to earlier workflow or evaluation entries.
///
/// # Parameters
/// - `value`: YAML mapping containing the reference sequence.
/// - `key`: mapping key holding references.
/// - `field`: parent field path for diagnostics.
/// - `exists`: predicate confirming a referenced ID is valid.
/// - `allow_empty`: whether an empty sequence is valid for this rule.
fn references(
    value: &Value,
    key: &str,
    field: &str,
    exists: impl Fn(&str) -> bool,
    allow_empty: bool,
) -> Result<Vec<String>> {
    let field = format!("{field}.{key}");
    let mut seen = BTreeSet::new();
    let references = list(&value[key], &field)?
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let field = format!("{field}[{index}]");
            let name = id(value, &field)?;
            if !exists(name) || !seen.insert(name) {
                return Err(format!(
                    "{field}: unknown, incompatible or duplicate reference {name:?}"
                ));
            }
            Ok(name.to_owned())
        })
        .collect::<Result<Vec<_>>>()?;
    if references.is_empty() && !allow_empty {
        return Err(format!("{field}: expected at least one reference"));
    }
    Ok(references)
}

/// Validate the JSONPath subset used for JSON output checks.
///
/// # Parameters
/// - `path`: authored JSONPath expression.
/// - `field`: YAML path used to report malformed input.
fn validate_jsonpath(path: &str, field: &str) -> Result<()> {
    if !path.starts_with("$.") || !path.contains("[?(@.") || !path.contains(")]") {
        return Err(format!("{field}: unsupported JSONPath expression"));
    }
    let (_, filter) = path
        .split_once("[?(@.")
        .ok_or_else(|| format!("{field}: malformed JSONPath filter"))?;
    let (filter, suffix) = filter
        .split_once(")]")
        .ok_or_else(|| format!("{field}: malformed JSONPath filter"))?;
    for condition in filter.split(" && ") {
        let condition = condition.strip_prefix("@.").unwrap_or(condition);
        let Some((key, operator, literal)) = jsonpath_comparison(condition) else {
            return Err(format!("{field}: malformed JSONPath condition"));
        };
        let value = serde_json::from_str::<Value>(literal)
            .map_err(|_| format!("{field}: invalid JSONPath condition"))?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            || (matches!(operator, ">" | ">=" | "<" | "<=") && !value.is_number())
        {
            return Err(format!("{field}: invalid JSONPath condition"));
        }
    }
    if !suffix.is_empty()
        && (!suffix.starts_with('.')
            || suffix[1..].is_empty()
            || !suffix[1..]
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
    {
        return Err(format!("{field}: malformed JSONPath property"));
    }
    Ok(())
}

/// Split one supported JSONPath comparison into its field, operator, and JSON literal.
///
/// # Parameters
/// - `condition`: filter condition without the leading `@.` marker.
pub(crate) fn jsonpath_comparison(condition: &str) -> Option<(&str, &str, &str)> {
    ["==", "!=", ">=", "<=", ">", "<"]
        .into_iter()
        .find_map(|operator| {
            let delimiter = format!(" {operator} ");
            let (field, literal) = condition.split_once(delimiter.as_str())?;
            Some((field, operator, literal))
        })
}
