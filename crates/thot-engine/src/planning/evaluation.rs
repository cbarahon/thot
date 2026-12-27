//! Purpose: Compile frozen on-demand checks, reviews, rubrics, and grade rules.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-15.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};
use thot_core::on_demand::{Result, keys, list, map, string};

use super::{id, workflow::Node};

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Evaluation {
    // JSON object keys are sorted during snapshot serialization.
    #[serde(default)]
    pub(crate) display_order: BTreeMap<String, Vec<String>>,
    pub(crate) checks: BTreeMap<String, Check>,
    #[serde(default)]
    pub(crate) marks: BTreeMap<String, Mark>,
    pub(crate) rubrics: BTreeMap<String, Rubric>,
    pub(crate) grades: BTreeMap<String, Grade>,
}

/// A normalized formula mark calculated from test observations.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Mark {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    pub(crate) tests: Vec<String>,
    pub(crate) calculation: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) values: BTreeMap<String, MarkValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) formula: Option<String>,
}

/// A scalar used by a formula mark, read from test JSON or supplied literally.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct MarkValue {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) test: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) jsonpath: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) literal: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) student_property: Option<String>,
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
    StudentExitCode {
        student_property: String,
    },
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        student_property: Option<String>,
    },
    /// Whether the test reached its own time limit.
    TimedOut {
        equals: bool,
    },
    /// Whether `field` was longer than its limit, so that only the first part was saved.
    OutputCut {
        field: String,
        equals: bool,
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
use thot_core::on_demand::student::student_property_selector as student_property_key;

pub(super) fn compile(assessment: &Value, nodes: &[Node]) -> Result<Evaluation> {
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
                if let Some(student_property) =
                    parameters["equals"].as_str().and_then(student_property_key)
                {
                    Predicate::StudentExitCode { student_property }
                } else {
                    let equals = parameters
                        .get("equals")
                        .map_or(Some(0), Value::as_u64)
                        .and_then(|value| u8::try_from(value).ok())
                        .ok_or_else(|| format!("{field}.equals: expected exit code 0..=255"))?;
                    Predicate::ExitCode { equals }
                }
            }
            "regex" => {
                keys(&parameters, &field, &["field", "pattern"])?;
                let stream = output_field(&parameters, &field)?;
                let regex = string(&parameters["pattern"], &format!("{field}.pattern"))?;
                let pattern =
                    Regex::new(regex).map_err(|error| format!("{field}.pattern: {error}"))?;
                Predicate::Regex {
                    field: stream.to_owned(),
                    pattern,
                }
            }
            "timed_out" => {
                keys(&parameters, &field, &["equals"])?;
                Predicate::TimedOut {
                    equals: boolean(&parameters, "equals", &field)?,
                }
            }
            "output_cut" => {
                keys(&parameters, &field, &["field", "equals"])?;
                Predicate::OutputCut {
                    field: output_field(&parameters, &field)?.to_owned(),
                    equals: boolean(&parameters, "equals", &field)?,
                }
            }
            "jsonpath" => {
                if decode != "stdout" {
                    return Err(format!("{path}.decode: jsonpath checks require stdout"));
                }
                if parameters.get("predicate").is_some() {
                    keys(&parameters, &field, &["predicate"])?;
                    let path = string(&parameters["predicate"], &format!("{field}.predicate"))?;
                    validate_jsonpath(path, &format!("{field}.predicate"))?;
                    Predicate::JsonPath {
                        field: "stdout".into(),
                        path: path.into(),
                        student_property: None,
                    }
                } else {
                    keys(&parameters, &field, &["path", "equals"])?;
                    let path = string(&parameters["path"], &format!("{field}.path"))?;
                    if !path.starts_with("$.") || path.contains('[') {
                        return Err(format!("{field}.path: expected a simple $.field.path"));
                    }
                    let selector = string(&parameters["equals"], &format!("{field}.equals"))?;
                    let key = student_property_key(selector).ok_or_else(|| {
                        format!("{field}.equals: expected a student property selector")
                    })?;
                    Predicate::JsonPath {
                        field: "stdout".into(),
                        path: path.into(),
                        student_property: Some(key),
                    }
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
            &[
                "name",
                "description",
                "tests",
                "values",
                "calculation",
                "formula",
            ],
        )?;
        reject_extras(value, &path)?;
        let test_ids = references(
            value,
            "tests",
            &path,
            |id| nodes.iter().any(|node| node.id == id),
            false,
        )?;
        let calculation = value
            .get("calculation")
            .map(|v| string(v, &format!("{path}.calculation")))
            .transpose()?
            .unwrap_or("formula");
        if calculation != "formula" {
            return Err(format!(
                "{path}.calculation: marks currently support only formula"
            ));
        }
        let formula = string(&value["formula"], &format!("{path}.formula"))?.to_owned();
        let mut bindings = BTreeMap::new();
        if let Some(raw_values) = value.get("values") {
            for (key, raw_binding) in map(raw_values, &format!("{path}.values"))? {
                let key = string(key, &format!("{path}.values key"))?.to_owned();
                let field = format!("{path}.values.{key}");
                if key.is_empty()
                    || !key.as_bytes()[0].is_ascii_alphabetic() && !key.starts_with('_')
                    || !key
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                {
                    return Err(format!("{field}: formula variable must be an identifier"));
                }
                let binding = if let Some(selector) =
                    raw_binding.as_str().and_then(student_property_key)
                {
                    MarkValue {
                        test: None,
                        jsonpath: None,
                        literal: None,
                        student_property: Some(selector),
                    }
                } else if raw_binding.is_mapping() {
                    keys(raw_binding, &field, &["test", "jsonpath"])?;
                    reject_extras(raw_binding, &field)?;
                    let test = id(&raw_binding["test"], &format!("{field}.test"))?.to_owned();
                    if !test_ids.contains(&test) {
                        return Err(format!("{field}.test: test must be listed in {path}.tests"));
                    }
                    let jsonpath =
                        string(&raw_binding["jsonpath"], &format!("{field}.jsonpath"))?.to_owned();
                    if !jsonpath.strip_prefix("$.").is_some_and(|path| {
                        path.split('.').all(|part| {
                            !part.is_empty()
                                && part
                                    .bytes()
                                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                        })
                    }) {
                        return Err(format!(
                            "{field}.jsonpath: expected a simple path such as $.field.value"
                        ));
                    }
                    MarkValue {
                        test: Some(test),
                        jsonpath: Some(jsonpath),
                        literal: None,
                        student_property: None,
                    }
                } else {
                    let literal = raw_binding
                        .as_f64()
                        .filter(|number| number.is_finite())
                        .ok_or_else(|| {
                            format!("{field}: expected a finite number or test JSONPath binding")
                        })?;
                    MarkValue {
                        test: None,
                        jsonpath: None,
                        literal: Some(literal),
                        student_property: None,
                    }
                };
                if bindings.insert(key.clone(), binding).is_some() {
                    return Err(format!("{path}.values: duplicate variable {key:?}"));
                }
            }
        }
        let bound_tests = bindings
            .values()
            .filter_map(|binding| binding.test.as_deref())
            .collect::<BTreeSet<_>>();
        if test_ids.is_empty()
            || formula.trim().is_empty()
            || bindings.is_empty()
            || bound_tests.is_empty()
            || test_ids
                .iter()
                .any(|test| !bound_tests.contains(test.as_str()))
        {
            return Err(format!(
                "{path}: formula marks require tests, values, and a formula"
            ));
        }
        marks.insert(
            name,
            Mark {
                name: optional_text(value, "name", &path)?,
                description: optional_text(value, "description", &path)?,
                tests: test_ids,
                calculation: calculation.into(),
                values: bindings,
                formula: Some(formula),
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
        let calculation = value["calculation"].as_str().unwrap_or("weighted_avg");
        if !matches!(calculation, "weighted_avg" | "weighted_sum" | "min") {
            return Err(format!(
                "{path}.calculation: expected weighted_avg, weighted_sum or min for rubrics"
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
            if calculation == "min" && criterion.get("weight").is_some() {
                return Err(format!(
                    "{field}.weight: not used with min; delete this line"
                ));
            }
            let weight = positive(criterion.get("weight"), 1.0, &format!("{field}.weight"))?;
            total += weight;
            if calculation == "weighted_sum" && total > scale {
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
                calculation: calculation.into(),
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
    let display_order = ["checks", "marks", "rubrics", "grades"]
        .into_iter()
        .filter_map(|section| {
            let rules = assessment[section].as_mapping()?;
            let ids = rules
                .keys()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            Some((section.to_owned(), ids))
        })
        .collect();
    Ok(Evaluation {
        display_order,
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

/// Read which output stream a check uses. The default is `stdout`.
fn output_field<'a>(parameters: &'a Value, path: &str) -> Result<&'a str> {
    let stream = parameters
        .get("field")
        .map(|value| string(value, &format!("{path}.field")))
        .transpose()?
        .unwrap_or("stdout");
    if !matches!(stream, "stdout" | "stderr") {
        return Err(format!("{path}.field: expected stdout or stderr"));
    }
    Ok(stream)
}

/// Read a required true or false value.
fn boolean(value: &Value, key: &str, path: &str) -> Result<bool> {
    value[key]
        .as_bool()
        .ok_or_else(|| format!("{path}.{key}: expected true or false"))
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
