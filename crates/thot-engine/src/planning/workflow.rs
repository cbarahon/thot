//! Purpose: Compile workflow nodes into typed, provider-resolved executable operations.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.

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
        for filter in ["filter_jsonpath", "filter_grep"] {
            if test.get(filter).is_some() {
                return Err(format!(
                    "{field}.{filter}: observation filters are unsupported"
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
