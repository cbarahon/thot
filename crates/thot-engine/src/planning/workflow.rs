//! Purpose: Compile workflow nodes into typed, provider-resolved executable operations.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-14.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use serde::Serialize;
use serde_yaml::Value;
use thot_core::{
    on_demand::{Document, Result, keys, list, map, string, validate_test_settings},
    sandbox_contracts::planning::{Cardinality, Operation, ParameterKind},
};

use super::{id, inputs::Delivery};

#[derive(Debug, Serialize)]
pub(super) struct Node {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter_jsonpath: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter_grep: Option<String>,
    pub operation: String,
    parameters: BTreeMap<String, Binding>,
    requires: Vec<Requirement>,
    pub(super) settings: Value,
    pub(super) origins: BTreeMap<String, PathBuf>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Binding {
    DeliveryId(String),
    FileDelivery(String),
    DirectoryDelivery(String),
    Text(Vec<String>),
    Integer(i64),
    Boolean(bool),
    Scalar(Value),
    FromResult(ResultSelector),
}

#[derive(Debug, Serialize)]
struct ResultSelector {
    test: String,
    field: String,
    jsonpath: String,
    on_missing: MissingResult,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum MissingResult {
    Error,
    Skip,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Requirement {
    Test(String),
    Delivery(String),
}

/// Compile ordered assessment nodes against provider-resolved operation contracts.
///
/// # Parameters
/// - `document`: assessment document containing the selected platform and tests.
/// - `settings`: effective settings for the selected platform.
/// - `deliveries`: declared logical deliveries available to node bindings.
/// - `catalog`: operation contracts selected for the chosen provider.
/// - `provider_id`: provider ID used in unsupported-operation diagnostics.
pub(super) fn compile(
    document: &Document,
    settings: &Document,
    deliveries: &BTreeMap<String, Delivery>,
    catalog: &BTreeMap<String, Operation>,
    provider_id: &str,
) -> Result<Vec<Node>> {
    let tests = document.select("platforms").select_index(0).select("tests");
    let sequence = list(&tests.value, "platforms[0].tests")?;
    if sequence.is_empty() {
        return Err("platforms[0].tests: expected at least one node".into());
    }
    let test_fields = ["timeout_seconds", "retries", "stdout_bytes", "stderr_bytes"];
    let allowed: Vec<_> = [
        "id",
        "name",
        "description",
        "test",
        "parameters",
        "requires",
        "filter_jsonpath",
        "filter_grep",
    ]
    .into_iter()
    .chain(test_fields)
    .collect();
    let mut ids = BTreeSet::new();
    let mut acquired = BTreeSet::new();
    let mut released = BTreeSet::new();
    let mut transfers = BTreeMap::new();
    let mut nodes = Vec::new();
    for (index, test) in sequence.iter().enumerate() {
        let field = format!("platforms[0].tests[{index}]");
        keys(test, &field, &allowed)?;
        let test_id = id(&test["id"], &format!("{field}.id"))?;
        if ids.contains(test_id) {
            return Err(format!("{field}.id: duplicate test ID {test_id:?}"));
        }
        let name = string(&test["test"], &format!("{field}.test"))?;
        let contract = catalog.get(name).ok_or_else(|| {
            format!("{field}.test: operation {name:?} is unsupported, uninstalled, or incompatible with provider {provider_id}")
        })?;
        let params_path = format!("{field}.parameters");
        let mut parameters = BTreeMap::new();
        for (key, value) in map(&test["parameters"], &params_path)? {
            let key = string(key, &params_path)?;
            let field = format!("{params_path}.{key}");
            let parameter = contract
                .parameters
                .get(key)
                .ok_or_else(|| format!("{field}: unknown parameter"))?;
            let binding = bind(value, parameter, &field, deliveries)?;
            parameters.insert(key.to_owned(), binding);
        }
        for (key, spec) in &contract.parameters {
            if spec.required && !parameters.contains_key(key) {
                if let Some(default) = &spec.default {
                    parameters.insert(
                        key.clone(),
                        bind_json_default(
                            default,
                            spec,
                            &format!("{params_path}.{key}"),
                            deliveries,
                        )?,
                    );
                } else {
                    return Err(format!("{params_path}.{key}: required parameter"));
                }
            } else if !parameters.contains_key(key)
                && let Some(default) = &spec.default
            {
                parameters.insert(
                    key.clone(),
                    bind_json_default(default, spec, &format!("{params_path}.{key}"), deliveries)?,
                );
            }
        }
        let mut tested = BTreeSet::new();
        let mut available = BTreeSet::new();
        let mut requires = Vec::new();
        for (index, item) in test
            .get("requires")
            .map(|value| list(value, &format!("{field}.requires")))
            .transpose()?
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let field = format!("{field}.requires[{index}]");
            if let Some(test) = item.as_str() {
                if !ids.contains(test) || !tested.insert(test) {
                    return Err(format!(
                        "{field}: expected a distinct earlier same-platform test, got {test:?}"
                    ));
                }
                requires.push(Requirement::Test(test.to_owned()));
            } else {
                keys(item, &field, &["delivery"])?;
                let delivery =
                    delivery(&item["delivery"], &format!("{field}.delivery"), deliveries)?;
                if released.contains(delivery) {
                    return Err(format!(
                        "{field}.delivery: delivery {delivery:?} was already released"
                    ));
                }
                if !acquired.contains(delivery) || !available.insert(delivery) {
                    return Err(format!(
                        "{field}.delivery: expected a distinct earlier acquisition for {delivery:?}"
                    ));
                }
                requires.push(Requirement::Delivery(delivery.to_owned()));
            }
        }
        for (name, binding) in &parameters {
            if let Binding::FromResult(selector) = binding
                && !tested.contains(selector.test.as_str())
            {
                return Err(format!(
                    "{params_path}.{name}.from_result.test: source {} must be an earlier required test",
                    selector.test
                ));
            }
        }
        validate_result_pairs(&parameters, &params_path, test_id)?;
        if let Some(pattern) = test.get("filter_grep") {
            let pattern = string(pattern, &format!("{field}.filter_grep"))?;
            regex::Regex::new(pattern).map_err(|error| format!("{field}.filter_grep: {error}"))?;
        }
        if let Some(path) = test.get("filter_jsonpath") {
            let path = string(path, &format!("{field}.filter_jsonpath"))?;
            if !path.starts_with("$.") {
                return Err(format!(
                    "{field}.filter_jsonpath: expected a path beginning with $."
                ));
            }
        }
        for binding in parameters.values() {
            let delivery = match binding {
                Binding::DeliveryId(delivery)
                | Binding::FileDelivery(delivery)
                | Binding::DirectoryDelivery(delivery) => Some(delivery.as_str()),
                _ => None,
            };
            if delivery.is_some_and(|delivery| released.contains(delivery)) {
                return Err(format!("{field}: a delivery binding is used after release"));
            }
        }
        match name {
            "delivery/acquire" => {
                let Binding::DeliveryId(delivery) = &parameters["delivery"] else {
                    unreachable!()
                };
                if !acquired.insert(delivery.clone()) {
                    return Err(format!(
                        "{params_path}.delivery: duplicate acquisition for {delivery:?}"
                    ));
                }
            }
            "delivery/transfer" => {
                let Binding::DeliveryId(delivery) = &parameters["delivery"] else {
                    unreachable!()
                };
                if !available.contains(delivery.as_str()) {
                    return Err(format!(
                        "{field}.requires: transfer requires availability of {delivery:?}"
                    ));
                }
                if transfers.insert(delivery.clone(), test_id).is_some() {
                    return Err(format!(
                        "{params_path}.delivery: duplicate transfer for {delivery:?}"
                    ));
                }
            }
            "delivery/release" => {
                if index + 1 != sequence.len() {
                    return Err(format!(
                        "{field}: delivery release must be the final workflow node"
                    ));
                }
                let Binding::DeliveryId(delivery) = &parameters["delivery"] else {
                    unreachable!()
                };
                if !available.contains(delivery.as_str()) {
                    return Err(format!(
                        "{field}.requires: release requires earlier delivery availability for {delivery:?}"
                    ));
                }
                let input_mode = settings.value["platform"]["input_mode"]
                    .as_str()
                    .unwrap_or("transfer");
                if input_mode == "transfer" && !transfers.contains_key(delivery) {
                    return Err(format!(
                        "{field}: transfer mode must complete a transfer before release of {delivery:?}"
                    ));
                }
                if input_mode == "share" && transfers.contains_key(delivery) {
                    return Err(format!(
                        "{field}: share mode cannot combine a transfer with release of {delivery:?}"
                    ));
                }
                if !released.insert(delivery.clone()) {
                    return Err(format!(
                        "{params_path}.delivery: duplicate release for {delivery:?}"
                    ));
                }
            }
            "bash/run" => {
                let Binding::FileDelivery(delivery) = &parameters["script"] else {
                    unreachable!()
                };
                if !transfers
                    .get(delivery)
                    .is_some_and(|transfer| tested.contains(transfer))
                {
                    return Err(format!(
                        "{field}.requires: script requires the earlier transfer for {delivery:?}"
                    ));
                }
            }
            _ if contract.implementation == "native" => {}
            _ => return Err(format!("{field}.test: unsupported operation {name}")),
        }
        let raw_node = tests.select_index(index);
        let mut effective = settings.select("test");
        let mut overlay = Document::default();
        for key in test_fields {
            if test.get(key).is_some() {
                overlay.merge(raw_node.select(key).under_key(key));
            }
        }
        validate_test_settings(&overlay).map_err(|error| format!("{field}: {error}"))?;
        effective.merge(overlay);
        ids.insert(test_id);
        nodes.push(Node {
            id: test_id.to_owned(),
            name: test
                .get("name")
                .map(|value| string(value, &format!("{field}.name")).map(str::to_owned))
                .transpose()?,
            description: test
                .get("description")
                .map(|value| string(value, &format!("{field}.description")).map(str::to_owned))
                .transpose()?,
            filter_jsonpath: test
                .get("filter_jsonpath")
                .map(|value| string(value, &format!("{field}.filter_jsonpath")).map(str::to_owned))
                .transpose()?,
            filter_grep: test
                .get("filter_grep")
                .map(|value| string(value, &format!("{field}.filter_grep")).map(str::to_owned))
                .transpose()?,
            operation: name.to_owned(),
            parameters,
            requires,
            settings: effective.value,
            origins: effective.origins,
        });
    }
    Ok(nodes)
}

/// Convert an authored parameter value into its typed frozen binding.
///
/// # Parameters
/// - `value`: authored YAML parameter value.
/// - `spec`: installed parameter kind, cardinality, and range.
/// - `field`: parameter path used for diagnostics.
/// - `deliveries`: declared logical delivery IDs.
fn bind(
    value: &Value,
    spec: &thot_core::sandbox_contracts::planning::Parameter,
    field: &str,
    deliveries: &BTreeMap<String, Delivery>,
) -> Result<Binding> {
    if let Some(selector) = value.get("from_result") {
        return bind_result(selector, spec, field);
    }
    match (spec.kind, spec.cardinality) {
        (ParameterKind::DeliveryId, Cardinality::One) => Ok(Binding::DeliveryId(
            delivery(value, field, deliveries)?.to_owned(),
        )),
        (ParameterKind::File, Cardinality::One) | (ParameterKind::Directory, Cardinality::One) => {
            keys(value, field, &["delivery"])?;
            let delivery =
                delivery(&value["delivery"], &format!("{field}.delivery"), deliveries)?.to_owned();
            if spec.kind == ParameterKind::File {
                Ok(Binding::FileDelivery(delivery))
            } else {
                Ok(Binding::DirectoryDelivery(delivery))
            }
        }
        (ParameterKind::Text, Cardinality::Many) => Ok(Binding::Text(
            list(value, field)?
                .iter()
                .enumerate()
                .map(|(index, item)| text(item, &format!("{field}[{index}]")))
                .collect::<Result<_>>()?,
        )),
        (ParameterKind::Text, Cardinality::One) => Ok(Binding::Text(vec![text(value, field)?])),
        (ParameterKind::Integer, Cardinality::One) => {
            let number = value
                .as_i64()
                .or_else(|| value.as_u64().and_then(|number| i64::try_from(number).ok()))
                .ok_or_else(|| format!("{field}: expected an integer scalar"))?;
            if spec.minimum.is_some_and(|minimum| number < minimum)
                || spec.maximum.is_some_and(|maximum| number > maximum)
            {
                return Err(format!(
                    "{field}: integer is outside the installed parameter bounds"
                ));
            }
            Ok(Binding::Integer(number))
        }
        (ParameterKind::Boolean, Cardinality::One) => value
            .as_bool()
            .map(Binding::Boolean)
            .ok_or_else(|| format!("{field}: expected a Boolean scalar")),
        (ParameterKind::Scalar, Cardinality::One) => {
            if !value.is_string() && !value.is_bool() && !value.is_number() {
                return Err(format!("{field}: expected a scalar value"));
            }
            Ok(Binding::Scalar(value.clone()))
        }
        _ => Err(format!("{field}: unsupported kind/cardinality combination")),
    }
}

/// Validate and freeze a deferred scalar binding from an earlier node's committed output.
///
/// # Parameters
/// - `value`: authored `from_result` selector mapping.
/// - `spec`: installed parameter kind and cardinality contract.
/// - `field`: parameter path used for validation diagnostics.
fn bind_result(
    value: &Value,
    spec: &thot_core::sandbox_contracts::planning::Parameter,
    field: &str,
) -> Result<Binding> {
    if !matches!(
        (spec.kind, spec.cardinality),
        (
            ParameterKind::Text | ParameterKind::Integer,
            Cardinality::One
        )
    ) {
        return Err(format!(
            "{field}: result bindings require a single text or integer parameter"
        ));
    }
    let path = format!("{field}.from_result");
    keys(value, &path, &["test", "field", "jsonpath", "on_missing"])?;
    let test = id(&value["test"], &format!("{path}.test"))?.to_owned();
    let field_path = string(&value["field"], &format!("{path}.field"))?;
    validate_field_path(field_path, &format!("{path}.field"))?;
    let jsonpath = string(&value["jsonpath"], &format!("{path}.jsonpath"))?;
    validate_result_jsonpath(jsonpath, &format!("{path}.jsonpath"))?;
    let on_missing = match value.get("on_missing").and_then(Value::as_str) {
        None | Some("error") => MissingResult::Error,
        Some("skip") => MissingResult::Skip,
        Some(_) => return Err(format!("{path}.on_missing: expected error or skip")),
    };
    Ok(Binding::FromResult(ResultSelector {
        test,
        field: field_path.into(),
        jsonpath: jsonpath.into(),
        on_missing,
    }))
}

/// Validate a dotted path used to select a field from a committed observation.
///
/// # Parameters
/// - `path`: authored object path, rooted at `$`.
/// - `field`: YAML path used to report invalid input.
fn validate_field_path(path: &str, field: &str) -> Result<()> {
    if !path.starts_with("$.")
        || path[2..].is_empty()
        || path[2..].split('.').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
    {
        return Err(format!("{field}: expected a dotted observation field path"));
    }
    Ok(())
}

/// Validate the supported JSONPath subset used for inventory-derived scalar bindings.
///
/// # Parameters
/// - `path`: authored JSONPath expression.
/// - `field`: YAML path used to report invalid input.
fn validate_result_jsonpath(path: &str, field: &str) -> Result<()> {
    if !path.starts_with("$.")
        || path.contains('\0')
        || path.len() > 4096
        || !path.contains("[?(@.")
        || !path.contains("].")
    {
        return Err(format!("{field}: unsupported result JSONPath expression"));
    }
    let filter = path
        .split_once("[?(@.")
        .and_then(|(_, suffix)| suffix.split_once(")]").map(|(filter, _)| filter));
    let Some(filter) = filter else {
        return Err(format!("{field}: malformed result JSONPath filter"));
    };
    for condition in filter.split(" && ") {
        let condition = condition.strip_prefix("@.").unwrap_or(condition);
        let Some((key, literal)) = condition.split_once(" == ") else {
            return Err(format!("{field}: malformed result JSONPath condition"));
        };
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            || serde_json::from_str::<String>(literal).is_err()
        {
            return Err(format!("{field}: invalid result JSONPath condition"));
        }
    }
    let (prefix, property) = path
        .rsplit_once("].")
        .ok_or_else(|| format!("{field}: malformed result JSONPath property"))?;
    if property.is_empty()
        || !property
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        || !prefix.starts_with("$.")
    {
        return Err(format!("{field}: invalid result JSONPath property"));
    }
    Ok(())
}

/// Ensure deferred disk identity fields select properties from the same unique inventory row.
///
/// # Parameters
/// - `parameters`: frozen node bindings indexed by parameter name.
/// - `path`: parameter map path used for diagnostics.
fn validate_result_pairs(
    parameters: &BTreeMap<String, Binding>,
    path: &str,
    node_id: &str,
) -> Result<()> {
    let disk_id = parameters.get("disk_id");
    let partition_number = parameters.get("partition_number");
    let has_result_pair = matches!(disk_id, Some(Binding::FromResult(_)))
        || matches!(partition_number, Some(Binding::FromResult(_)));
    if !has_result_pair {
        return Ok(());
    }
    let (Some(Binding::FromResult(disk_id)), Some(Binding::FromResult(partition_number))) =
        (disk_id, partition_number)
    else {
        return Err(format!(
            "{path}: disk_id and partition_number must both use result bindings"
        ));
    };
    let same_row = disk_id.test == partition_number.test
        && disk_id.field == partition_number.field
        && disk_id.on_missing == partition_number.on_missing
        && result_filter(&disk_id.jsonpath) == result_filter(&partition_number.jsonpath);
    if !same_row {
        return Err(format!(
            "{path}: disk_id and partition_number must select the same inventory row"
        ));
    }
    if disk_id.on_missing == MissingResult::Skip
        && (node_id != "alpine-root"
            || disk_id.test != "inventory"
            || disk_id.field != "$.stdout"
            || !disk_id.jsonpath.contains("@.os_hint == \"alpine\""))
    {
        return Err(format!(
            "{path}: skip is reserved for the optional Alpine inventory probe"
        ));
    }
    Ok(())
}

/// Return the row filter shared by result selectors, excluding their selected property.
///
/// # Parameters
/// - `path`: validated JSONPath expression.
fn result_filter(path: &str) -> &str {
    path.rsplit_once("].").map_or(path, |(filter, _)| filter)
}

/// Convert a JSON catalog default through the same typing rules as an authored value.
///
/// # Parameters
/// - `value`: installed JSON default.
/// - `spec`: installed parameter kind, cardinality, and bounds.
/// - `field`: parameter path used for diagnostics.
/// - `deliveries`: declared logical delivery IDs.
fn bind_json_default(
    value: &serde_json::Value,
    spec: &thot_core::sandbox_contracts::planning::Parameter,
    field: &str,
    deliveries: &BTreeMap<String, Delivery>,
) -> Result<Binding> {
    let value: Value =
        serde_yaml::from_str(&serde_json::to_string(value).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    bind(&value, spec, field, deliveries)
}

fn delivery<'a>(
    value: &'a Value,
    field: &str,
    deliveries: &BTreeMap<String, Delivery>,
) -> Result<&'a str> {
    let name = id(value, field)?;
    if !deliveries.contains_key(name) {
        return Err(format!("{field}: unknown logical delivery {name:?}"));
    }
    Ok(name)
}

fn text(value: &Value, field: &str) -> Result<String> {
    let value = if value.is_mapping() {
        keys(value, field, &["literal"])?;
        &value["literal"]
    } else {
        if value
            .as_str()
            .is_some_and(|value| value.starts_with("$.student"))
        {
            return Err(format!("{field}: selectors are unsupported"));
        }
        value
    };
    let value = match value {
        Value::String(value) => value.clone(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) if value.as_f64().is_some_and(f64::is_finite) => value.to_string(),
        _ => return Err(format!("{field}: expected a literal scalar")),
    };
    if value.contains('\0') || value.len() > 65_536 {
        return Err(format!("{field}: invalid literal argument"));
    }
    Ok(value)
}

#[cfg(test)]
mod result_binding_tests {
    use super::*;

    /// Validate typed result selectors and reject malformed paths and unsupported kinds.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn result_selector_is_typed_and_accepts_the_activity_filter_shape() {
        let integer = thot_core::sandbox_contracts::planning::Parameter {
            kind: ParameterKind::Integer,
            cardinality: Cardinality::One,
            required: true,
            default: None,
            minimum: Some(1),
            maximum: Some(128),
        };
        let selector: Value = serde_yaml::from_str(
            "{from_result: {test: inventory, field: '$.stdout', jsonpath: '$.partitions[?(@.os_hint == \"arch\")].partition_number'}}",
        )
        .unwrap();
        let binding = bind_result(
            &selector["from_result"],
            &integer,
            "parameters.partition_number",
        )
        .unwrap();
        assert!(matches!(binding, Binding::FromResult(_)));

        let invalid: Value = serde_yaml::from_str(
            "{from_result: {test: inventory, field: '$.stdout', jsonpath: '$.partitions[*].partition_number'}}",
        )
        .unwrap();
        assert!(
            bind_result(
                &invalid["from_result"],
                &integer,
                "parameters.partition_number"
            )
            .is_err()
        );
    }

    /// Require result-derived disk and partition values to name one common inventory row.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn disk_identity_pair_must_share_its_source_filter_and_missing_policy() {
        let selector = |property: &str, filter: &str, missing: &str| {
            Binding::FromResult(ResultSelector {
                test: "inventory".into(),
                field: "$.stdout".into(),
                jsonpath: format!("$.partitions[?(@.os_hint == \"{filter}\")].{property}"),
                on_missing: if missing == "skip" {
                    MissingResult::Skip
                } else {
                    MissingResult::Error
                },
            })
        };
        let valid = BTreeMap::from([
            ("disk_id".into(), selector("disk_id", "arch", "error")),
            (
                "partition_number".into(),
                selector("partition_number", "arch", "error"),
            ),
        ]);
        assert!(validate_result_pairs(&valid, "parameters", "arch-root").is_ok());
        let mismatched = BTreeMap::from([
            ("disk_id".into(), selector("disk_id", "arch", "error")),
            (
                "partition_number".into(),
                selector("partition_number", "windows", "error"),
            ),
        ]);
        assert!(validate_result_pairs(&mismatched, "parameters", "arch-root").is_err());
    }
}
