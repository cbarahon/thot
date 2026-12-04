//! Compile and resolve typed sandbox test parameters.
use serde_json::{Map, Value};
use serde_json_path::JsonPath;
use std::collections::BTreeMap;
use thot_core::{sandbox_project::SandboxTest, test_binding::*};

#[derive(Debug, Clone)]
pub struct TestTemplate {
    pub id: String,
    pub operation: String,
    pub parameters: BTreeMap<String, Binding>,
    pub specs: BTreeMap<String, ParameterSpec>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BindingOutcome {
    Ready(BoundTest),
    MissingRequired(BindingError),
}

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
#[error("test `{test_id}` parameter `{parameter}`: {message}")]
pub struct BindingError {
    pub test_id: String,
    pub parameter: String,
    pub message: String,
}

/// Parse a parameter according to the schema compatibility rule. v2/v3 values
/// are always literals; v4 treats only a complete `$.student` selector as a query.
pub fn parse_binding(value: &Value, spec: &ParameterSpec, schema: &str) -> Result<Binding, String> {
    if schema != "thot.dev/v4" {
        return Ok(Binding::Literal(value.clone()));
    }
    if let Some(object) = value.as_object()
        && object.len() == 1
        && let Some(literal) = object.get("literal")
    {
        return Ok(Binding::Literal(literal.clone()));
    }
    let Some(expression) = value.as_str() else {
        return Ok(Binding::Literal(value.clone()));
    };
    if spec.kind != InputKind::Query && is_student_selector(expression) {
        JsonPath::parse(expression)
            .map_err(|error| format!("invalid student selector: {error}"))?;
        Ok(Binding::StudentQuery {
            expression: expression.into(),
        })
    } else {
        Ok(Binding::Literal(value.clone()))
    }
}

fn is_student_selector(value: &str) -> bool {
    value == "$.student"
        || value
            .strip_prefix("$.student")
            .is_some_and(|tail| tail.starts_with('.') || tail.starts_with('['))
}

/// Compile configured tests against an operation catalogue. Unknown parameters
/// and malformed selectors are rejected before sandbox provisioning.
pub fn compile_tests(
    tests: &[SandboxTest],
    schema: &str,
    operations: &BTreeMap<String, BTreeMap<String, ParameterSpec>>,
) -> Result<Vec<TestTemplate>, String> {
    let mut compiled = Vec::new();
    for test in tests {
        let Some(operation) = test.builtin.as_deref() else {
            continue;
        };
        let specs = operations.get(operation).ok_or_else(|| {
            format!(
                "test `{}` references unknown operation `{operation}`",
                test.id
            )
        })?;
        let mut parameters = BTreeMap::new();
        for (name, value) in &test.parameters {
            if !specs.contains_key(name) {
                return Err(format!(
                    "test `{}` supplies unknown parameter `{name}` for `{operation}`",
                    test.id
                ));
            }
            let binding =
                parse_binding(value, specs.get(name).expect("spec checked above"), schema)
                    .map_err(|error| format!("test `{}` parameter `{name}`: {error}", test.id))?;
            if specs[name].kind == InputKind::Query
                && let Binding::Literal(Value::String(expression)) = &binding
            {
                JsonPath::parse(expression).map_err(|error| {
                    format!(
                        "test `{}` parameter `{name}` has invalid JSONPath: {error}",
                        test.id
                    )
                })?;
            }
            parameters.insert(name.clone(), binding);
        }
        compiled.push(TestTemplate {
            id: test.id.clone(),
            operation: operation.into(),
            parameters,
            specs: specs.clone(),
        });
    }
    Ok(compiled)
}

/// Resolve one test against the joined `$.student` object and enforce its manifest.
pub fn bind_test(
    template: &TestTemplate,
    properties: &Map<String, Value>,
    origins: &BTreeMap<String, crate::student_context::PropertyOrigin>,
) -> Result<BoundTest, BindingError> {
    let root = Value::Object(Map::from_iter([(
        "student".into(),
        Value::Object(properties.clone()),
    )]));
    let mut result = BTreeMap::new();
    for (name, spec) in &template.specs {
        let Some(binding) = template.parameters.get(name) else {
            if let Some(default) = &spec.default {
                validate_value(default, spec).map_err(|message| err(template, name, message))?;
                result.insert(
                    name.clone(),
                    BoundValue {
                        value: default.clone(),
                        origin: Some("operation default".into()),
                    },
                );
            } else if spec.required {
                return Err(err(template, name, "required parameter is missing"));
            }
            continue;
        };
        let (values, origin) = match binding {
            Binding::Literal(value) => {
                if spec.cardinality == Cardinality::Many
                    && let Value::Array(values) = value
                {
                    (values.clone(), None)
                } else {
                    (vec![value.clone()], None)
                }
            }
            Binding::StudentQuery { expression } => {
                let path = JsonPath::parse(expression)
                    .map_err(|error| err(template, name, format!("invalid JSONPath: {error}")))?;
                let selected = path.query(&root).all();
                if selected.is_empty() {
                    if let Some(default) = &spec.default {
                        (vec![default.clone()], Some("operation default".into()))
                    } else if spec.required {
                        return Err(err(
                            template,
                            name,
                            format!("selector `{expression}` matched no student value"),
                        ));
                    } else {
                        continue;
                    }
                } else {
                    let mut values = Vec::new();
                    for value in selected {
                        if spec.cardinality == Cardinality::Many
                            && let Value::Array(items) = value
                        {
                            values.extend(items.iter().cloned());
                        } else {
                            values.push(value.clone());
                        }
                    }
                    let origin = selector_property(expression)
                        .and_then(|key| origins.get(key))
                        .map(|source| format!("{source:?}"));
                    (values, origin)
                }
            }
        };
        if spec.cardinality == Cardinality::One && values.len() != 1 {
            return Err(err(
                template,
                name,
                format!(
                    "scalar parameter requires exactly one match, found {}",
                    values.len()
                ),
            ));
        }
        for value in &values {
            validate_value(value, spec).map_err(|message| err(template, name, message))?;
        }
        let value = if spec.cardinality == Cardinality::Many {
            Value::Array(values)
        } else {
            values.into_iter().next().unwrap_or(Value::Null)
        };
        result.insert(name.clone(), BoundValue { value, origin });
    }
    Ok(BoundTest {
        test_id: template.id.clone(),
        operation: template.operation.clone(),
        parameters: result,
        specs: template.specs.clone(),
    })
}

/// Bind a task while keeping ordinary missing inputs distinct from invalid
/// selectors, ambiguous scalar matches, and type errors.
pub fn bind_task(
    template: &TestTemplate,
    properties: &Map<String, Value>,
    origins: &BTreeMap<String, crate::student_context::PropertyOrigin>,
) -> Result<BindingOutcome, BindingError> {
    match bind_test(template, properties, origins) {
        Ok(task) => Ok(BindingOutcome::Ready(task)),
        Err(error)
            if error.message.contains("required parameter is missing")
                || error.message.contains("matched no student value") =>
        {
            Ok(BindingOutcome::MissingRequired(error))
        }
        Err(error) => Err(error),
    }
}

/// Replace declared file and directory references with paths from a verified
/// guest exchange. Other parameter kinds pass through unchanged.
pub fn project_inputs(
    task: &BoundTest,
    guest_paths: &BTreeMap<String, String>,
) -> Result<thot_core::test_binding::GuestParameters, BindingError> {
    let mut parameters = BTreeMap::new();
    for (name, bound) in &task.parameters {
        let spec = task.specs.get(name);
        let value = if spec
            .is_some_and(|spec| matches!(spec.kind, InputKind::File | InputKind::Directory))
        {
            project_resource_value(&task.test_id, name, &bound.value, guest_paths)?
        } else {
            bound.value.clone()
        };
        parameters.insert(name.clone(), value);
    }
    Ok(thot_core::test_binding::GuestParameters {
        test_id: task.test_id.clone(),
        operation: task.operation.clone(),
        parameters,
    })
}

fn project_resource_value(
    test_id: &str,
    parameter: &str,
    value: &Value,
    guest_paths: &BTreeMap<String, String>,
) -> Result<Value, BindingError> {
    if let Value::Array(values) = value {
        return values
            .iter()
            .map(|value| project_resource_value(test_id, parameter, value, guest_paths))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array);
    }
    if let Some(locator) = value
        .get("locator")
        .and_then(Value::as_str)
        .or_else(|| value.as_str())
    {
        let path = guest_paths.get(locator).ok_or_else(|| BindingError {
            test_id: test_id.into(),
            parameter: parameter.into(),
            message: format!("resource {locator:?} has no verified guest path"),
        })?;
        return Ok(Value::String(path.clone()));
    }
    Err(BindingError {
        test_id: test_id.into(),
        parameter: parameter.into(),
        message: "file or directory binding is not a resource reference".into(),
    })
}

fn selector_property(expression: &str) -> Option<&str> {
    if let Some(tail) = expression.strip_prefix("$.student.") {
        return tail.split(['.', '[', ']']).next();
    }
    let tail = expression.strip_prefix("$.student[")?;
    if let Some(quoted) = tail.strip_prefix('\'') {
        return quoted.split('\'').next();
    }
    if let Some(quoted) = tail.strip_prefix('"') {
        return quoted.split('"').next();
    }
    tail.split([']', '.']).next()
}

fn err(template: &TestTemplate, parameter: &str, message: impl Into<String>) -> BindingError {
    BindingError {
        test_id: template.id.clone(),
        parameter: parameter.into(),
        message: message.into(),
    }
}

fn validate_value(value: &Value, spec: &ParameterSpec) -> Result<(), String> {
    let valid = match spec.kind {
        InputKind::Any => true,
        InputKind::Text
        | InputKind::Url
        | InputKind::Account
        | InputKind::Directory
        | InputKind::Query => value.is_string(),
        InputKind::File => {
            value.is_string() || value.get("locator").and_then(Value::as_str).is_some()
        }
        InputKind::Integer => value.as_i64().is_some(),
        InputKind::Boolean => value.is_boolean(),
    };
    if !valid {
        return Err(format!("expected {:?}, got {}", spec.kind, value));
    }
    if let Some(max) = spec.max_bytes {
        let bytes = value
            .get("size_bytes")
            .and_then(Value::as_u64)
            .or_else(|| value.as_str().map(|text| text.len() as u64))
            .unwrap_or_default();
        if bytes > max {
            return Err(format!("value exceeds {max} byte limit"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::student_context::PropertyOrigin;

    fn spec(kind: InputKind, cardinality: Cardinality) -> ParameterSpec {
        ParameterSpec {
            kind,
            cardinality,
            required: true,
            default: None,
            max_bytes: None,
        }
    }
    fn template(expression: Value, cardinality: Cardinality, kind: InputKind) -> TestTemplate {
        let value_spec = spec(kind, cardinality);
        TestTemplate {
            id: "t1".into(),
            operation: "demo/check".into(),
            parameters: BTreeMap::from([(
                "value".into(),
                parse_binding(&expression, &value_spec, "thot.dev/v4").unwrap(),
            )]),
            specs: BTreeMap::from([("value".into(), value_spec)]),
        }
    }
    fn props(values: Value) -> (Map<String, Value>, BTreeMap<String, PropertyOrigin>) {
        (
            Map::from_iter([("files".into(), values)]),
            BTreeMap::from([("files".into(), PropertyOrigin::Roster { row: Some(2) })]),
        )
    }
    #[test]
    fn binds_indexed_and_filtered_lists_in_selection_order() {
        let (properties, origins) = props(serde_json::json!([{"name":"a.pdf"},{"name":"b.pdf"}]));
        let t = template(
            "$.student.files[?@.name == 'b.pdf']".into(),
            Cardinality::Many,
            InputKind::Any,
        );
        assert_eq!(
            bind_test(&t, &properties, &origins).unwrap().parameters["value"].value,
            serde_json::json!([{"name":"b.pdf"}])
        );
    }
    #[test]
    fn rejects_missing_and_ambiguous_scalar_matches() {
        let (properties, origins) = props(serde_json::json!(["a", "b"]));
        let scalar = template(
            "$.student.files[*]".into(),
            Cardinality::One,
            InputKind::Text,
        );
        assert!(
            bind_test(&scalar, &properties, &origins)
                .unwrap_err()
                .message
                .contains("exactly one")
        );
        let missing = template("$.student.absent".into(), Cardinality::One, InputKind::Text);
        assert!(
            bind_test(&missing, &properties, &origins)
                .unwrap_err()
                .message
                .contains("matched no")
        );
    }

    #[test]
    fn indexed_selection_binds_one_item() {
        let (properties, origins) = props(serde_json::json!(["first", "second"]));
        let t = template(
            "$.student.files[1]".into(),
            Cardinality::One,
            InputKind::Text,
        );
        assert_eq!(
            bind_test(&t, &properties, &origins).unwrap().parameters["value"].value,
            "second"
        );
    }
    #[test]
    fn old_schema_keeps_jsonpath_as_literal_and_v4_supports_literal_escape() {
        let query = Value::String("$.student.name".into());
        let text_spec = spec(InputKind::Text, Cardinality::One);
        assert_eq!(
            parse_binding(&query, &text_spec, "thot.dev/v3").unwrap(),
            Binding::Literal(query.clone())
        );
        assert_eq!(
            parse_binding(
                &serde_json::json!({"literal":"$.student.name"}),
                &text_spec,
                "thot.dev/v4"
            )
            .unwrap(),
            Binding::Literal(query)
        );
        assert_eq!(
            parse_binding(
                &Value::String("$.student.name".into()),
                &spec(InputKind::Query, Cardinality::One),
                "thot.dev/v4"
            )
            .unwrap(),
            Binding::Literal(Value::String("$.student.name".into()))
        );
    }
    #[test]
    fn rejects_value_type_mismatch() {
        let (properties, origins) = props(Value::String("https://example.test".into()));
        let t = template(
            "$.student.files".into(),
            Cardinality::One,
            InputKind::Integer,
        );
        assert!(
            bind_test(&t, &properties, &origins)
                .unwrap_err()
                .message
                .contains("expected Integer")
        );
    }

    #[test]
    fn compile_rejects_unknown_parameters_and_accepts_declared_types() {
        let operation_specs = BTreeMap::from([(
            "demo/check".into(),
            BTreeMap::from([("value".into(), spec(InputKind::Text, Cardinality::One))]),
        )]);
        let mut test = SandboxTest {
            id: "t1".into(),
            action: "native".into(),
            requires: vec![],
            authoring_requirements: vec![],
            builtin: Some("demo/check".into()),
            parameters: serde_json::Map::from_iter([(
                "not_value".into(),
                Value::String("x".into()),
            )]),
            argv: vec![],
            deliverable_filter: None,
            timeout_seconds: 10,
            expect_exit_code: 0,
            expected_stdout: None,
            capture: vec![],
            comparison: None,
            module: None,
        };
        assert!(
            compile_tests(&[test.clone()], "thot.dev/v4", &operation_specs)
                .unwrap_err()
                .contains("unknown parameter")
        );
        test.parameters = serde_json::Map::from_iter([(
            "value".into(),
            Value::String("$.student.website".into()),
        )]);
        assert!(compile_tests(&[test], "thot.dev/v4", &operation_specs).is_ok());
    }
}
