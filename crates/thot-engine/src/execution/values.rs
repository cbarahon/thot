//! Values of the parameters of a test: those of the student and those found by earlier tests.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use thot_core::{
    on_demand::frozen::{Binding, ResultSelector, Student},
    sandbox_contracts::planning::{Cardinality, Operation, Parameter, ParameterKind},
};

use super::Result;

/// Parameters of a test, by name.
pub(crate) type Bindings = BTreeMap<String, Binding>;

/// Put the values of a student in the parameters that ask for them.
///
/// # Parameters
/// - `bindings`: parameters of the test in the plan.
/// - `operation`: contract of the operation, which can have default values.
/// - `student`: student of the plan.
pub fn student_bindings(
    bindings: &Bindings,
    operation: &Operation,
    student: &Student,
) -> Result<Bindings> {
    let mut resolved = bindings.clone();
    for (name, binding) in bindings {
        let Binding::StudentProperty(key) = binding else {
            continue;
        };
        let spec = parameter(operation, name)?;
        let Some(raw) = student.properties.get(key) else {
            if let Some(default) = &spec.default {
                resolved.insert(name.clone(), default_binding(spec, default));
            } else if spec.required {
                return Err(format!("missing student input {key} for {name}"));
            } else {
                resolved.remove(name);
            }
            continue;
        };
        if spec.max_bytes.is_some_and(|max| raw.len() as u64 > max) {
            return Err(format!("invalid student input {key} for {name}"));
        }
        resolved.insert(name.clone(), Binding::Text(vec![raw.clone()]));
    }
    Ok(resolved)
}

fn default_binding(spec: &Parameter, default: &Value) -> Binding {
    match default {
        Value::String(text) if spec.kind == ParameterKind::Text => {
            Binding::Text(vec![text.clone()])
        }
        // One value for a parameter that accepts several.
        value
            if spec.kind == ParameterKind::Text
                && spec.cardinality == Cardinality::Many
                && !value.is_array() =>
        {
            Binding::List(vec![value.clone()])
        }
        value => Binding::Json(value.clone()),
    }
}

fn parameter<'a>(operation: &'a Operation, name: &str) -> Result<&'a Parameter> {
    operation
        .parameters
        .get(name)
        .ok_or_else(|| format!("{}: unknown parameter {name}", operation.id))
}

/// Parameters of a test after adding the values found in earlier tests.
#[derive(Debug, Default)]
pub(super) struct ResolvedBindings {
    pub(super) parameters: Bindings,
    /// Parameters that accept one value but received several.
    pub(super) repeated: BTreeSet<String>,
    /// One sentence for each parameter without a value.
    pub(super) missing: Vec<String>,
}

/// Longest text that earlier tests can pass to one test. The guest accepts 128 KiB in total.
const MAX_SELECTED_BYTES: usize = 64 * 1024;

/// Add the values found in earlier tests. How those tests ended does not matter.
///
/// All values found are passed. Without a usable value the parameter is left out, and the
/// test decides what to do.
///
/// # Parameters
/// - `bindings`: parameters of the test, with the values of the student.
/// - `operation`: resolved operation contract containing parameter types and bounds.
/// - `observations`: saved results of the earlier tests of the same student.
pub(super) fn resolve_result_bindings(
    bindings: &Bindings,
    operation: &Operation,
    observations: &BTreeMap<String, Value>,
) -> Result<ResolvedBindings> {
    let mut resolved = ResolvedBindings {
        parameters: bindings.clone(),
        repeated: BTreeSet::new(),
        missing: Vec::new(),
    };
    let mut available_bytes = MAX_SELECTED_BYTES;
    for (name, binding) in bindings {
        let Binding::FromResult(selector) = binding else {
            continue;
        };
        let test = &selector.test;
        let spec = parameter(operation, name)?;
        let limit = spec.max_bytes.unwrap_or(u64::MAX);
        let found = selected_texts(selector, observations.get(test))?;
        let bytes: usize = found
            .iter()
            .map(|value| value.len() + name.len() + 32)
            .sum();
        let unusable = bytes > available_bytes
            || found
                .iter()
                .any(|value| value.contains('\0') || value.len() as u64 > limit);
        if found.is_empty() || unusable {
            resolved.parameters.remove(name);
            resolved.missing.push(if unusable {
                format!("the value for {name} found in test {test} cannot be passed")
            } else {
                format!("test {test} produced no value for {name}")
            });
            continue;
        }
        available_bytes -= bytes;
        if found.len() > 1 && spec.cardinality != Cardinality::Many {
            resolved.repeated.insert(name.clone());
        }
        resolved
            .parameters
            .insert(name.clone(), Binding::Text(found));
    }
    Ok(resolved)
}

/// Return the values that one selector finds in the result of an earlier test.
///
/// # Parameters
/// - `selector`: field of the result, and part of it to take.
/// - `observation`: saved result of the source test, if there is one.
fn selected_texts(selector: &ResultSelector, observation: Option<&Value>) -> Result<Vec<String>> {
    let field = selector.field.as_str();
    let path = field
        .strip_prefix("$.")
        .ok_or("result field path is invalid")?;
    let Some(value) = observation
        .and_then(|observation| {
            path.split('.')
                .try_fold(observation, |value, component| value.get(component))
        })
        .filter(|value| !value.is_null())
    else {
        return Ok(Vec::new());
    };
    if let Some(pattern) = &selector.regex {
        let expression = regex::Regex::new(pattern).map_err(|error| error.to_string())?;
        let group = selector.group.unwrap_or(0) as usize;
        return Ok(expression
            .captures_iter(&selector_value_text(value))
            .filter_map(|captures| Some(captures.get(group)?.as_str().to_owned()))
            .collect());
    }
    let parsed;
    let document = match value.as_str().filter(|_| field == "$.stdout") {
        None => value,
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(document) => {
                parsed = document;
                &parsed
            }
            Err(_) => return Ok(Vec::new()),
        },
    };
    let jsonpath = selector
        .jsonpath
        .as_deref()
        .ok_or("result JSONPath missing")?;
    Ok(select_values(document, jsonpath)?
        .iter()
        .map(selector_value_text)
        .collect())
}

/// Write a JSON value as the text of a command argument.
fn selector_value_text(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        value => value.to_string(),
    }
}

/// Parse and apply a supported JSONPath filter to return matching inventory rows.
///
/// # Parameters
/// - `document`: parsed structured output selected from a committed observation.
/// - `path`: validated JSONPath expression containing equality filters.
fn matching_rows<'a>(document: &'a Value, path: &str) -> Result<Vec<&'a Value>> {
    let (root, suffix) = path
        .strip_prefix("$.")
        .and_then(|path| path.split_once("[?(@."))
        .ok_or("unsupported result JSONPath root")?;
    let (filter, suffix) = suffix
        .split_once(")]")
        .ok_or("malformed result JSONPath filter")?;
    let _ = suffix
        .strip_prefix('.')
        .filter(|property| !property.is_empty())
        .ok_or("malformed result JSONPath property")?;
    let Some(rows) = document[root].as_array() else {
        return Ok(Vec::new());
    };
    let mut conditions = Vec::new();
    for condition in filter.split(" && ") {
        let condition = condition.strip_prefix("@.").unwrap_or(condition);
        let (key, literal) = condition
            .split_once(" == ")
            .ok_or("malformed result JSONPath condition")?;
        let expected = serde_json::from_str::<Value>(literal)
            .map_err(|_| "malformed result JSONPath literal")?;
        conditions.push((key.to_owned(), expected));
    }
    Ok(rows
        .iter()
        .filter(|row| {
            conditions.iter().all(|(key, expected)| {
                row.get(key.as_str())
                    .is_some_and(|actual| actual == expected)
            })
        })
        .collect())
}

/// Return all selected property values for one JSONPath filter.
///
/// # Parameters
/// - `document`: parsed structured output selected from a committed observation.
/// - `path`: validated JSONPath expression containing equality filters.
fn select_values(document: &Value, path: &str) -> Result<Vec<Value>> {
    if !path.contains("[?(") {
        let path = path.strip_prefix("$.").ok_or("invalid result path")?;
        let mut current = document;
        let mut index = 0;
        while index < path.len() {
            let start = index;
            while index < path.len()
                && (path.as_bytes()[index].is_ascii_alphanumeric()
                    || path.as_bytes()[index] == b'_')
            {
                index += 1;
            }
            if start == index {
                return Err("invalid result path".into());
            }
            current = match current.get(&path[start..index]) {
                Some(value) => value,
                None => return Ok(Vec::new()),
            };
            while index < path.len() && path.as_bytes()[index] == b'[' {
                index += 1;
                let start = index;
                while index < path.len() && path.as_bytes()[index].is_ascii_digit() {
                    index += 1;
                }
                if start == index || index >= path.len() || path.as_bytes()[index] != b']' {
                    return Err("invalid result array index".into());
                }
                let item = path[start..index]
                    .parse::<usize>()
                    .map_err(|_| "invalid result array index")?;
                index += 1;
                current = match current.as_array().and_then(|values| values.get(item)) {
                    Some(value) => value,
                    None => return Ok(Vec::new()),
                };
            }
            if index < path.len() {
                if path.as_bytes()[index] != b'.' {
                    return Err("invalid result path".into());
                }
                index += 1;
            }
        }
        let value = Some(current);
        return Ok(value.into_iter().cloned().collect());
    }
    let property = result_property(path)?;
    Ok(matching_rows(document, path)?
        .into_iter()
        .filter_map(|row| row.get(&property).cloned())
        .collect())
}

/// Return the output property selected by a validated JSONPath expression.
///
/// # Parameters
/// - `path`: validated JSONPath expression containing an equality filter.
fn result_property(path: &str) -> Result<String> {
    path.rsplit_once("].")
        .map(|(_, property)| property.to_owned())
        .ok_or_else(|| "malformed result JSONPath property".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_plan::{bindings, operation, student};
    use serde_json::json;

    /// Resolve a unique complete disk identity pair from one earlier committed inventory row.
    #[test]
    fn result_bindings_are_passed_as_text_without_typed_conversion() {
        let binding = |property: &str| {
            json!({"from_result":{
                "test":"inventory",
                "field":"$.stdout",
                "jsonpath":format!("$.partitions[?(@.os_hint == \"arch\")].{property}")
            }})
        };
        let wanted = bindings(json!({
            "disk_id":binding("disk_id"),
            "partition_number":binding("partition_number")
        }));
        let operation = operation(
            "test/probe",
            json!({"parameters":{
                "disk_id":{"kind":"text"},
                "partition_number":{"kind":"integer","minimum":1,"maximum":128}
            }}),
        );
        let observations = BTreeMap::from([(
            "inventory".into(),
            json!({
                "outcome":"completed", "exit_code":0, "stdout":r#"{"partitions":[{"os_hint":"arch","disk_id":"disk-0","partition_number":3}]}"#, "stdout_truncated":false
            }),
        )]);

        let resolved = json!(
            resolve_result_bindings(&wanted, &operation, &observations)
                .unwrap()
                .parameters
        );

        assert_eq!(resolved["disk_id"], json!({"text":["disk-0"]}));
        assert_eq!(resolved["partition_number"], json!({"text":["3"]}));
    }

    #[test]
    fn regex_result_selector_returns_capture_text_and_preserves_leading_zeroes() {
        let binding = bindings(json!({"count":{"from_result":{
            "test":"probe", "field":"$.stdout", "regex":"partition=([0-9]+)", "group":1
        }}}));
        let operation = operation(
            "test/probe",
            json!({"parameters":{"count":{"kind":"integer","cardinality":"one"}}}),
        );
        let observations = BTreeMap::from([(
            "probe".into(),
            json!({
                "outcome":"completed", "exit_code":0, "stdout":"found partition=007 and partition=009", "stdout_truncated":false
            }),
        )]);
        let several = resolve_result_bindings(&binding, &operation, &observations).unwrap();
        assert_eq!(
            json!(several.parameters)["count"],
            json!({"text":["007","009"]})
        );
        assert!(several.repeated.contains("count"));
        let binding = bindings(json!({"count":{"from_result":{
            "test":"probe", "field":"$.stdout", "regex":"partition=([0-9]+)", "group":1
        }}}));
        let observations = BTreeMap::from([(
            "probe".into(),
            json!({
                "outcome":"completed", "exit_code":0, "stdout":"found partition=007", "stdout_truncated":false
            }),
        )]);
        assert_eq!(
            json!(
                resolve_result_bindings(&binding, &operation, &observations)
                    .unwrap()
                    .parameters
            )["count"],
            json!({"text":["007"]})
        );
    }

    #[test]
    fn repeated_result_selector_preserves_match_order_as_text() {
        let binding = bindings(json!({"values":{"from_result":{
            "test":"probe", "field":"$.stdout", "jsonpath":"$.items[?(@.ok == true)].value"
        }}}));
        let operation = operation(
            "test/probe",
            json!({"parameters":{"values":{"kind":"integer","cardinality":"many"}}}),
        );
        let observations = BTreeMap::from([(
            "probe".into(),
            json!({
                "outcome":"completed", "exit_code":0, "stdout":"{\"items\":[{\"ok\":true,\"value\":\"007\"},{\"ok\":true,\"value\":8}]}", "stdout_truncated":false
            }),
        )]);
        assert_eq!(
            json!(
                resolve_result_bindings(&binding, &operation, &observations)
                    .unwrap()
                    .parameters
            )["values"],
            json!({"text":["007", "8"]})
        );
    }

    #[test]
    fn rest_result_bindings_select_indexed_json_values_and_reject_dot_segments() {
        let binding = bindings(json!({"result_value":{"from_result":{
            "test":"catalog","field":"$.stdout","jsonpath":"$.json.items[0].id"
        }}}));
        let rest = operation(
            "rest/request_from_result",
            json!({"parameters":{"result_value":{"kind":"text"}}}),
        );
        let observations = BTreeMap::from([(
            "catalog".into(),
            json!({
                "outcome":"completed","exit_code":0,"stdout":r#"{"json":{"items":[{"id":"watch-1"}]}}"#,"stdout_truncated":false
            }),
        )]);
        let resolved = json!(
            resolve_result_bindings(&binding, &rest, &observations)
                .unwrap()
                .parameters
        );
        assert_eq!(resolved["result_value"], json!({"text":["watch-1"]}));
        let rest = operation(
            "rest/request_from_result",
            json!({"parameters":{"result_value":{"kind":"text"}}}),
        );
        let dot_segment = bindings(json!({"result_value":{"from_result":{
            "test":"catalog","field":"$.stdout","jsonpath":"$.json.items[0].dot"
        }}}));
        let dot_observation = BTreeMap::from([(
            "catalog".into(),
            json!({
                "outcome":"completed","exit_code":0,"stdout":r#"{"json":{"items":[{"dot":".."}]}}"#,"stdout_truncated":false
            }),
        )]);
        assert_eq!(
            json!(
                resolve_result_bindings(&dot_segment, &rest, &dot_observation)
                    .unwrap()
                    .parameters
            )["result_value"],
            json!({"text":[".."]})
        );
    }

    #[test]
    fn unusable_output_leaves_the_value_out_and_names_its_test() {
        let wanted = bindings(json!({"disk_id":{"from_result":{
            "test":"inventory", "field":"$.stdout",
            "jsonpath":"$.partitions[?(@.os_hint == \"alpine\")].disk_id"
        }}}));
        let operation = operation(
            "test/probe",
            json!({"parameters":{"disk_id":{"kind":"text","max_bytes":8}}}),
        );
        let missing = "test inventory produced no value for disk_id";
        for (stdout, expected) in [
            (r#"{"partitions":[]}"#, missing),
            (r#"{"partitions":3}"#, missing),
            (r#"{"partitions":[{"os_hint":"alpine"}]}"#, missing),
            (r#"{"partitions":[{"os_hint":"alp"#, missing),
            (
                r#"{"partitions":[{"os_hint":"alpine","disk_id":"longer than allowed"}]}"#,
                "the value for disk_id found in test inventory cannot be passed",
            ),
        ] {
            let observations = BTreeMap::from([(
                "inventory".into(),
                json!({"outcome":"completed","exit_code":4,"stdout":stdout}),
            )]);
            let resolved = resolve_result_bindings(&wanted, &operation, &observations).unwrap();
            assert_eq!(json!(resolved.parameters), json!({}));
            assert_eq!(resolved.missing, [expected], "{stdout}");
        }
    }

    #[test]
    fn standalone_student_inputs_remain_text_until_the_test_parses_them() {
        let wanted = bindings(
            json!({"base_url":{"student_property":"api"},"limit":{"student_property":"n"},"flag":{"student_property":"b"}}),
        );
        let limited = operation(
            "test/probe",
            json!({"interface":"single_v1","parameters":{"base_url":{"kind":"text","required":true},"limit":{"kind":"integer","minimum":1,"maximum":10},"flag":{"kind":"boolean"}}}),
        );
        let ana = student(json!({"api":"https://demo.example.invalid/prod","n":"007","b":"false"}));
        let resolved = json!(student_bindings(&wanted, &limited, &ana).unwrap());
        assert_eq!(resolved["limit"]["text"][0], "007");
        assert_eq!(resolved["flag"]["text"][0], "false");
        assert_eq!(
            resolved["base_url"]["text"][0],
            "https://demo.example.invalid/prod"
        );
        for (field, value) in [("api", "ftp://example.invalid"), ("n", "11"), ("b", "no")] {
            let mut invalid = ana.clone();
            invalid.properties.insert(field.into(), value.into());
            assert!(student_bindings(&wanted, &limited, &invalid).is_ok());
        }
        let mut ana = ana;
        ana.properties
            .insert("api".into(), "  malformed URL/  ".into());
        assert_eq!(
            json!(student_bindings(&wanted, &limited, &ana).unwrap())["base_url"]["text"][0],
            "  malformed URL/  "
        );
        ana.properties.remove("api");
        assert!(
            student_bindings(&wanted, &limited, &ana)
                .unwrap_err()
                .contains("missing student input api")
        );

        let optional = bindings(json!({"url":{"student_property":"optional_url"}}));
        let optional_url = operation(
            "test/probe",
            json!({"parameters":{"url":{"kind":"text","required":false}}}),
        );
        assert_eq!(
            json!(student_bindings(&optional, &optional_url, &student(json!({}))).unwrap()),
            json!({})
        );
    }
}
