use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};
use thot_core::on_demand::{Result, keys, list, map, string};

use super::{id, unsupported_unless_empty, workflow::Node};

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Evaluation {
    pub(crate) checks: BTreeMap<String, Check>,
    pub(crate) rubrics: BTreeMap<String, Rubric>,
    pub(crate) grades: BTreeMap<String, Grade>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Check {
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
    pub(crate) calculation: String,
    pub(crate) scale: f64,
    pub(crate) criteria: Vec<Criterion>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Grade {
    pub(crate) calculation: String,
    pub(crate) scale: f64,
    pub(crate) rubrics: Vec<String>,
    pub(crate) weights: Vec<f64>,
    pub(crate) not_delivered_mark: Option<f64>,
}

pub(super) fn compile(assessment: &Value, nodes: &[Node]) -> Result<Evaluation> {
    for key in ["extern", "marks"] {
        unsupported_unless_empty(assessment, "", key, false)?;
    }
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
    let mut rubrics = BTreeMap::new();
    let mut grades = BTreeMap::new();
    let empty = Mapping::new();
    for (name, value) in section(assessment, "checks", &empty)? {
        let (name, path) = register(name, "checks", &mut ids)?;
        keys(
            value,
            &path,
            &[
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
        operation(value, "decode", "none", &path)?;
        operation(value, "match", "all", &path)?;
        let tests = references(value, "tests", &path, |id| {
            nodes
                .iter()
                .any(|node| node.id == id && node.operation == "bash/run")
        })?;
        let parameters = value
            .get("parameters")
            .cloned()
            .unwrap_or_else(|| Value::Mapping(Mapping::new()));
        let field = format!("{path}.parameters");
        let kind = value
            .get("operation")
            .map(|value| string(value, &format!("{path}.operation")))
            .transpose()?
            .unwrap_or("exit_code");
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
            _ => {
                return Err(format!(
                    "{path}.operation: unsupported check operation {kind:?}"
                ));
            }
        };
        checks.insert(name, Check { tests, predicate });
    }
    for (name, value) in section(assessment, "rubrics", &empty)? {
        let (name, path) = register(name, "rubrics", &mut ids)?;
        keys(
            value,
            &path,
            &[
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
            if !checks.contains_key(input) || !seen.insert(input) {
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
        let references = references(value, "rubrics", &path, |id| rubrics.contains_key(id))?;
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

fn references(
    value: &Value,
    key: &str,
    field: &str,
    exists: impl Fn(&str) -> bool,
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
    if references.is_empty() {
        return Err(format!("{field}: expected at least one reference"));
    }
    Ok(references)
}
