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
    Text(Vec<String>),
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Requirement {
    Test(String),
    Delivery(String),
}

pub(super) fn compile(
    document: &Document,
    settings: &Document,
    deliveries: &BTreeMap<String, Delivery>,
    catalog: &BTreeMap<String, Operation>,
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
            format!("{field}.test: unsupported or uninstalled operation {name:?}")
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
            let binding = match (parameter.kind, parameter.cardinality) {
                (ParameterKind::DeliveryId, Cardinality::One) => {
                    Binding::DeliveryId(delivery(value, &field, deliveries)?.to_owned())
                }
                (ParameterKind::File, Cardinality::One) => {
                    keys(value, &field, &["delivery"])?;
                    Binding::FileDelivery(
                        delivery(&value["delivery"], &format!("{field}.delivery"), deliveries)?
                            .to_owned(),
                    )
                }
                (ParameterKind::Text, Cardinality::Many) => Binding::Text(
                    list(value, &field)?
                        .iter()
                        .enumerate()
                        .map(|(index, argument)| text(argument, &format!("{field}[{index}]")))
                        .collect::<Result<_>>()?,
                ),
                _ => return Err(format!("{field}: unsupported parameter contract")),
            };
            parameters.insert(key.to_owned(), binding);
        }
        for (key, spec) in &contract.parameters {
            if spec.required && !parameters.contains_key(key) {
                return Err(format!("{params_path}.{key}: required parameter"));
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
