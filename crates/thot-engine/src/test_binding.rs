//! Compile and resolve typed sandbox test parameters.
use crate::sandbox_requirements::ObservationRecord;
use serde::Deserialize;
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

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct BoundParameterProjection {
    pub parameter: String,
    pub selector: String,
    pub value: serde_json::Value,
    pub origin: Option<String>,
}

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
#[error("test `{test_id}` parameter `{parameter}`: {message}")]
pub struct BindingError {
    pub test_id: String,
    pub parameter: String,
    pub source_test: Option<String>,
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
    if let Some(result) = value
        .as_object()
        .and_then(|object| object.get("from_result"))
    {
        if value.as_object().is_some_and(|object| object.len() != 1) {
            return Err("from_result must be the only binding key".into());
        }
        if matches!(spec.kind, InputKind::File | InputKind::Directory) {
            return Err("from_result cannot supply a file or directory".into());
        }
        return parse_result_binding(result).map(Binding::PriorResult);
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

const MAX_EXPRESSION_BYTES: usize = 4096;
const MAX_RESULT_BYTES: usize = 64 * 1024;
const MAX_MATCHES: usize = 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultBindingFields {
    test: String,
    field: String,
    jsonpath: Option<String>,
    regex: Option<String>,
    group: Option<usize>,
    #[serde(default)]
    on_missing: MissingResultPolicy,
}

fn result_path(expression: &str) -> Result<JsonPath, String> {
    if expression.len() > MAX_EXPRESSION_BYTES {
        return Err("result JSONPath exceeds the expression limit".into());
    }
    JsonPath::parse(expression).map_err(|error| format!("invalid result JSONPath: {error}"))
}

fn result_regex(expression: &str) -> Result<regex::Regex, String> {
    if expression.len() > MAX_EXPRESSION_BYTES {
        return Err("result regex exceeds the expression limit".into());
    }
    regex::RegexBuilder::new(expression)
        .size_limit(1024 * 1024)
        .build()
        .map_err(|error| format!("invalid result regex: {error}"))
}

fn parse_result_binding(value: &Value) -> Result<ResultBinding, String> {
    let fields = ResultBindingFields::deserialize(value).map_err(|e| e.to_string())?;
    if fields.test.trim().is_empty() {
        return Err("from_result requires a source test ID".into());
    }
    result_path(&fields.field)?;
    let extractor = match (fields.jsonpath, fields.regex, fields.group) {
        (None, None, None) => ResultExtractor::Direct,
        (Some(jsonpath), None, None) => {
            result_path(&jsonpath)?;
            ResultExtractor::JsonPath { jsonpath }
        }
        (None, Some(regex), group) => {
            let group = group.unwrap_or_default();
            if group >= result_regex(&regex)?.captures_len() {
                return Err("result regex group does not exist".into());
            }
            ResultExtractor::Regex { regex, group }
        }
        _ => return Err("from_result accepts one extractor, with group only for regex".into()),
    };
    Ok(ResultBinding {
        test: fields.test,
        field: fields.field,
        extractor,
        on_missing: fields.on_missing,
    })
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
    compile_platform_tests(tests, schema, |test, operation| {
        if test.builtin.is_none() {
            return Ok(None);
        }
        operations.get(operation).map(Some).ok_or_else(|| {
            format!(
                "test `{}` references unknown operation `{operation}`",
                test.id
            )
        })
    })
}

/// Resolve contracts by test ID while retaining untyped tests as valid sources.
pub fn compile_platform_tests<'a>(
    tests: &[SandboxTest],
    schema: &str,
    specs_for: impl Fn(
        &SandboxTest,
        &str,
    ) -> Result<Option<&'a BTreeMap<String, ParameterSpec>>, String>,
) -> Result<Vec<TestTemplate>, String> {
    let mut compiled = Vec::new();
    for (index, test) in tests.iter().enumerate() {
        let operation = test.builtin.as_deref().unwrap_or_default();
        let Some(specs) = specs_for(test, operation)? else {
            if schema == "thot.dev/v4" {
                for (name, value) in &test.parameters {
                    if value.get("from_result").is_some() {
                        return Err(format!(
                            "test `{}` parameter `{name}`: from_result requires a declared parameter",
                            test.id
                        ));
                    }
                }
            }
            continue;
        };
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
            if let Binding::PriorResult(source) = &binding
                && !tests[..index]
                    .iter()
                    .any(|earlier| earlier.id == source.test)
            {
                return Err(format!(
                    "test `{}` parameter `{name}`: source test `{}` must be earlier on the same platform",
                    test.id, source.test
                ));
            }
            parameters.insert(name.clone(), binding);
        }
        if schema == "thot.dev/v4" {
            for (name, spec) in specs {
                let value = match parameters.get(name) {
                    Some(Binding::StudentQuery { .. } | Binding::PriorResult(_)) => continue,
                    Some(Binding::Literal(value)) => value,
                    None => match &spec.default {
                        Some(value) => value,
                        None if spec.required => {
                            return Err(format!(
                                "test `{}` parameter `{name}` is required",
                                test.id
                            ));
                        }
                        None => continue,
                    },
                };
                let values = match value {
                    Value::Array(values) if spec.cardinality == Cardinality::Many => values,
                    value => std::slice::from_ref(value),
                };
                for value in values {
                    validate_value(value, spec).map_err(|error| {
                        format!("test `{}` parameter `{name}`: {error}", test.id)
                    })?;
                }
            }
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
    let bound = bind_available_inputs(template, properties, origins)?;
    match resolve_result_inputs(template, bound, &[])? {
        BindingResolution::Ready(bound) => Ok(bound),
        BindingResolution::Skip { parameter, .. } => {
            Err(err(template, &parameter, "binding skipped"))
        }
    }
}

pub fn bind_available_inputs(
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
            Binding::PriorResult(_) => continue,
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
                    continue;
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
        let value = assemble_value(values, spec).map_err(|message| err(template, name, message))?;
        result.insert(name.clone(), BoundValue { value, origin });
    }
    Ok(BoundTest {
        test_id: template.id.clone(),
        operation: template.operation.clone(),
        parameters: result,
    })
}

fn assemble_value(values: Vec<Value>, spec: &ParameterSpec) -> Result<Value, String> {
    if spec.cardinality == Cardinality::One && values.len() != 1 {
        return Err(format!(
            "scalar parameter requires exactly one match, found {}",
            values.len()
        ));
    }
    if spec.cardinality == Cardinality::One
        && let Some(Value::Array(items)) = values.first()
        && spec.kind != InputKind::Any
    {
        return Err(format!(
            "scalar parameter requires exactly one value, found a list of {}",
            items.len()
        ));
    }
    for value in &values {
        validate_value(value, spec)?;
    }
    Ok(if spec.cardinality == Cardinality::Many {
        Value::Array(values)
    } else {
        values.into_iter().next().unwrap_or(Value::Null)
    })
}

#[derive(Debug, PartialEq)]
pub enum BindingResolution {
    Ready(BoundTest),
    Skip {
        parameter: String,
        source_test: String,
    },
}

pub fn resolve_result_inputs(
    template: &TestTemplate,
    mut bound: BoundTest,
    prior: &[ObservationRecord],
) -> Result<BindingResolution, BindingError> {
    let mut skip = None;
    for (name, binding) in &template.parameters {
        let Binding::PriorResult(source) = binding else {
            continue;
        };
        let source_error = |message: &str| {
            let mut error = err(
                template,
                name,
                format!("source test `{}`: {message}", source.test),
            );
            error.source_test = Some(source.test.clone());
            error
        };
        let spec = &template.specs[name];
        let (values, matched) =
            select_result_values(source, spec, prior).map_err(|message| source_error(&message))?;
        if !matched {
            if source.on_missing == MissingResultPolicy::Skip {
                skip.get_or_insert_with(|| BindingResolution::Skip {
                    parameter: name.clone(),
                    source_test: source.test.clone(),
                });
                continue;
            }
            return Err(source_error("binding matched no values"));
        }
        let value = assemble_value(values, spec).map_err(|_| {
            source_error("matches do not satisfy the destination type, cardinality or size limit")
        })?;
        bound.parameters.insert(
            name.clone(),
            BoundValue {
                value,
                origin: Some(format!(
                    "result of `{}` field `{}` ({})",
                    source.test,
                    source.field,
                    extractor_description(&source.extractor)
                )),
            },
        );
    }
    Ok(skip.unwrap_or(BindingResolution::Ready(bound)))
}

fn extractor_description(extractor: &ResultExtractor) -> String {
    match extractor {
        ResultExtractor::Direct => "direct".into(),
        ResultExtractor::JsonPath { jsonpath } => format!("JSONPath {jsonpath}"),
        ResultExtractor::Regex { regex, group } => format!("regex {regex} group {group}"),
    }
}

fn select_result_values(
    source: &ResultBinding,
    spec: &ParameterSpec,
    prior: &[ObservationRecord],
) -> Result<(Vec<Value>, bool), String> {
    use thot_core::sandbox_protocol::ExecutionStatus;

    let field_path = result_path(&source.field)?;
    let mut records = prior
        .iter()
        .filter(|record| record.test_id == source.test)
        .peekable();
    if records.peek().is_none() {
        return Err("no completed observation is available".into());
    }
    let mut values = Vec::new();
    let mut matched = false;
    let mut selected_bytes = 0;
    for record in records {
        if record.execution_status != Some(ExecutionStatus::Completed)
            || record.observation["pending"] == true
        {
            return Err("no completed observation is available".into());
        }
        if record.observation["truncated"] == true {
            return Err("observation output was truncated".into());
        }
        for field in field_path.query(&record.observation).all() {
            if serde_json::to_vec(field)
                .map_err(|_| "result field cannot be encoded")?
                .len()
                > MAX_RESULT_BYTES
            {
                return Err("result field exceeds the extraction limit".into());
            }
            let mut append = |value: &Value| {
                matched = true;
                let items = match value {
                    Value::Array(items) if spec.cardinality == Cardinality::Many => {
                        items.as_slice()
                    }
                    _ => std::slice::from_ref(value),
                };
                if values.len() + items.len() > MAX_MATCHES {
                    return Err("result binding exceeds the match limit".to_owned());
                }
                selected_bytes += serde_json::to_vec(value)
                    .map_err(|_| "result selection cannot be encoded")?
                    .len();
                if selected_bytes > MAX_RESULT_BYTES {
                    return Err("result binding exceeds the extraction limit".to_owned());
                }
                values.extend(items.iter().cloned());
                Ok(())
            };
            match &source.extractor {
                ResultExtractor::Direct => append(field)?,
                ResultExtractor::JsonPath { jsonpath } => {
                    let text = field
                        .as_str()
                        .ok_or("JSONPath extractor requires a text field")?;
                    if text.trim().is_empty() {
                        return Err("result field is empty".into());
                    }
                    let document =
                        thot_test_logic::properties::parse_document(field, "result field")
                            .map_err(|_| "result field is malformed JSON or YAML")?;
                    for value in result_path(jsonpath)?.query(&document).all() {
                        append(value)?;
                    }
                }
                ResultExtractor::Regex { regex, group } => {
                    let text = field
                        .as_str()
                        .ok_or("regex extractor requires a text field")?;
                    for captures in result_regex(regex)?.captures_iter(text) {
                        let Some(value) = captures.get(*group) else {
                            continue;
                        };
                        let value = if spec.kind == InputKind::Integer {
                            Value::from(
                                value
                                    .as_str()
                                    .parse::<i64>()
                                    .map_err(|_| "regex capture is not an integer")?,
                            )
                        } else {
                            Value::from(value.as_str())
                        };
                        append(&value)?;
                    }
                }
            }
        }
    }
    if spec.kind == InputKind::Query
        && values.iter().any(|value| {
            value
                .as_str()
                .is_none_or(|expression| result_path(expression).is_err())
        })
    {
        return Err("result binding produced an invalid destination JSONPath".into());
    }
    Ok((values, matched))
}

/// Capture selected values for instructor-side attempt evidence.
/// Literal test parameters are intentionally omitted from the projection.
pub fn binding_projection(
    template: &TestTemplate,
    bound: &BoundTest,
) -> Vec<BoundParameterProjection> {
    template
        .parameters
        .iter()
        .filter_map(|(name, binding)| {
            let selector = match binding {
                Binding::StudentQuery { expression } => expression.clone(),
                Binding::PriorResult(source) => source.field.clone(),
                Binding::Literal(_) => return None,
            };
            let value = bound.parameters.get(name)?;
            Some(BoundParameterProjection {
                parameter: name.clone(),
                selector,
                value: value.value.clone(),
                origin: value.origin.clone(),
            })
        })
        .collect()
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
        source_test: None,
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
    fn completed(stdout: &str, stderr: &str) -> ObservationRecord {
        ObservationRecord {
            test_id: "probe".into(),
            repetition: 1,
            execution_status: Some(thot_core::sandbox_protocol::ExecutionStatus::Completed),
            observation: serde_json::json!({"stdout": stdout, "stderr": stderr, "exit_code": 7}),
        }
    }

    fn resolve(
        template: &TestTemplate,
        records: &[ObservationRecord],
    ) -> Result<BindingResolution, BindingError> {
        let bound = bind_available_inputs(template, &Map::new(), &BTreeMap::new()).unwrap();
        assert!(bound.parameters.is_empty());
        resolve_result_inputs(template, bound, records)
    }

    #[test]
    fn binds_typed_result_fields_and_diagnostic_captures_after_nonzero_exit() {
        let source = [completed("{}", "partition=12")];
        for (binding, expected) in [
            (
                serde_json::json!({"test":"probe", "field":"$.exit_code"}),
                7,
            ),
            (
                serde_json::json!({"test":"probe", "field":"$.stderr", "regex":"partition=([0-9]+)", "group":1}),
                12,
            ),
        ] {
            let t = template(
                serde_json::json!({"from_result":binding}),
                Cardinality::One,
                InputKind::Integer,
            );
            let BindingResolution::Ready(bound) = resolve(&t, &source).unwrap() else {
                panic!("expected bound result")
            };
            assert_eq!(bound.parameters["value"].value, expected);
            let projection = binding_projection(&t, &bound).pop().unwrap();
            assert!(projection.origin.unwrap().contains("probe"));
            assert!(bind_test(&t, &Map::new(), &BTreeMap::new()).is_err());
        }
    }

    #[test]
    fn decodes_json_and_yaml_and_keeps_match_order() {
        let expression = serde_json::json!({"from_result":{"test":"probe", "field":"$.stdout", "jsonpath":"$.partitions[*].number"}});
        let many = template(expression.clone(), Cardinality::Many, InputKind::Integer);
        let one = template(expression, Cardinality::One, InputKind::Integer);
        for stdout in [
            r#"{"partitions":[{"number":4},{"number":2}]}"#,
            "partitions:
- number: 4
- number: 2
",
        ] {
            let source = [completed(stdout, "")];
            let BindingResolution::Ready(bound) = resolve(&many, &source).unwrap() else {
                panic!("expected bound result")
            };
            assert_eq!(bound.parameters["value"].value, serde_json::json!([4, 2]));
            assert!(
                resolve(&one, &source)
                    .unwrap_err()
                    .message
                    .contains("cardinality")
            );
        }
    }

    #[test]
    fn only_a_valid_zero_match_can_skip() {
        let mut expression = serde_json::json!({"from_result":{"test":"probe", "field":"$.stdout", "jsonpath":"$.missing"}});
        let review = template(expression.clone(), Cardinality::One, InputKind::Text);
        let source = [completed("{}", "")];
        assert!(
            resolve(&review, &source)
                .unwrap_err()
                .message
                .contains("matched no values")
        );
        expression["from_result"]["on_missing"] = "skip".into();
        let skip = template(expression, Cardinality::One, InputKind::Text);
        assert!(
            matches!(resolve(&skip, &source), Ok(BindingResolution::Skip { source_test, parameter }) if source_test == "probe" && parameter == "value")
        );
        assert!(resolve(&skip, &[]).is_err());
        let error = resolve(&skip, &[completed("{secret: [", "")]).unwrap_err();
        assert!(error.message.contains("malformed"));
        assert!(!error.message.contains("secret"));
        let mut truncated = completed("{}", "");
        truncated.observation["truncated"] = true.into();
        assert!(
            resolve(&skip, &[truncated])
                .unwrap_err()
                .message
                .contains("truncated")
        );
        let mut unavailable = completed("{}", "");
        unavailable.execution_status = None;
        assert!(resolve(&skip, &[unavailable]).is_err());
    }

    #[test]
    fn enforces_result_type_and_size_without_echoing_source_values() {
        let binding = serde_json::json!({"from_result":{"test":"probe", "field":"$.stderr", "regex":"value=(.+)", "group":1}});
        let integer = template(binding.clone(), Cardinality::One, InputKind::Integer);
        let source = [completed("", "value=internal-token")];
        let error = resolve(&integer, &source).unwrap_err();
        assert!(error.message.contains("not an integer"));
        assert!(!error.message.contains("internal-token"));
        let mut text = template(binding, Cardinality::One, InputKind::Text);
        text.specs.get_mut("value").unwrap().max_bytes = Some(3);
        assert!(
            resolve(&text, &source)
                .unwrap_err()
                .message
                .contains("size limit")
        );
    }

    #[test]
    fn checks_binding_shape_types_and_legacy_literal_escape() {
        let deferred = |source| serde_json::json!({"from_result":source});
        let integer = spec(InputKind::Integer, Cardinality::One);
        for source in [
            serde_json::json!({"test":"probe","field":"$.stdout","regex":"(","group":0}),
            serde_json::json!({"test":"probe","field":"$.stdout","regex":"(a)","group":2}),
            serde_json::json!({"test":"probe","field":"$.stdout","regex":"a","jsonpath":"$"}),
            serde_json::json!({"test":"probe","field":"$["}),
            serde_json::json!({"test":"probe","field":"$.stdout","extra":true}),
            serde_json::json!({"test":"probe","field":"$.stdout","group":0}),
        ] {
            assert!(parse_binding(&deferred(source), &integer, "thot.dev/v4").is_err());
        }
        let value = deferred(serde_json::json!({"test":"probe","field":"$.stdout"}));
        for kind in [InputKind::File, InputKind::Directory] {
            assert!(parse_binding(&value, &spec(kind, Cardinality::One), "thot.dev/v4").is_err());
        }
        assert_eq!(
            parse_binding(&value, &integer, "thot.dev/v3").unwrap(),
            Binding::Literal(value.clone())
        );
        assert_eq!(
            parse_binding(
                &serde_json::json!({"literal":value}),
                &integer,
                "thot.dev/v4"
            )
            .unwrap(),
            Binding::Literal(value)
        );
    }

    #[test]
    fn allows_untyped_earlier_sources_and_rejects_forward_or_external_sources() {
        let source: SandboxTest = serde_yaml::from_str(
            "id: probe\naction: exec\nargv: ['true']\ntimeout_seconds: 1\nexpect_exit_code: 0",
        )
        .unwrap();
        let mut consumer = source.clone();
        consumer.id = "consumer".into();
        consumer.builtin = Some("demo/check".into());
        consumer.parameters.insert(
            "value".into(),
            serde_json::json!({"from_result":{"test":"probe","field":"$.exit_code"}}),
        );
        let contracts = BTreeMap::from([(
            "demo/check".into(),
            BTreeMap::from([("value".into(), spec(InputKind::Integer, Cardinality::One))]),
        )]);
        assert!(
            compile_tests(
                &[source.clone(), consumer.clone()],
                "thot.dev/v4",
                &contracts
            )
            .is_ok()
        );
        assert!(
            compile_tests(&[consumer.clone(), source], "thot.dev/v4", &contracts)
                .unwrap_err()
                .contains("earlier")
        );
        assert!(
            compile_tests(&[consumer], "thot.dev/v4", &contracts)
                .unwrap_err()
                .contains("same platform")
        );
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
    fn omits_missing_selectors_and_rejects_ambiguous_scalar_matches() {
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
            !bind_test(&missing, &properties, &origins)
                .unwrap()
                .parameters
                .contains_key("value")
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
