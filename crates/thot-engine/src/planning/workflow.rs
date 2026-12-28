//! Purpose: Compile workflow nodes into typed, provider-resolved executable operations.
//! Author: Carlos; created 2026-12-12; last edited by Codex on 2026-12-16.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use serde::Serialize;
use serde_yaml::Value;
use thot_core::{
    on_demand::{Document, Result, keys, list, map, standalone, string, validate_test_settings},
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    flags: Vec<String>,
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
    Json(serde_json::Value),
    List(Vec<serde_json::Value>),
    FromResult(ResultSelector),
    StudentProperty(String),
}

#[derive(Debug, Serialize)]
struct ResultSelector {
    test: String,
    field: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    jsonpath: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    regex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    group: Option<u32>,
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
        "flags",
        "requires",
        "filter_jsonpath",
        "filter_grep",
    ]
    .into_iter()
    .chain(test_fields)
    .collect();
    let mut ids = BTreeSet::<&str>::new();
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
        let flags: Vec<String> = test
            .get("flags")
            .map(|value| serde_yaml::from_value(value.clone()))
            .transpose()
            .map_err(|error| format!("{field}.flags: {error}"))?
            .unwrap_or_default();
        standalone::validate_flags(&flags)?;
        if flags.iter().any(|flag| !contract.flags.contains(flag)) {
            return Err(format!("{field}.flags: undeclared switch"));
        }
        let params_path = format!("{field}.parameters");
        let mut parameters = BTreeMap::new();
        for (key, value) in map(&test["parameters"], &params_path)? {
            let raw_key = string(key, &params_path)?;
            let key = if name == "network/nmap" && raw_key == "exclude-ports" {
                "exclude_ports"
            } else {
                raw_key
            };
            let field = format!("{params_path}.{raw_key}");
            let parameter = contract
                .parameters
                .get(key)
                .ok_or_else(|| format!("{field}: unknown parameter"))?;
            let binding = bind(value, parameter, &field, deliveries)?;
            if parameters.insert(key.to_owned(), binding).is_some() {
                return Err(format!(
                    "{params_path}: exclude_ports and exclude-ports cannot both be set"
                ));
            }
        }
        for (key, spec) in &contract.parameters {
            if contract.interface.is_some()
                && name == "network/nmap"
                && key == "top_ports"
                && parameters.contains_key("ports")
                && !parameters.contains_key(key)
            {
                continue;
            }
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
        let uses_committed_results = matches!(
            name,
            "stats/regex_extract" | "stats/yaml_extract" | "aggr/select" | "aggr/join"
        );
        if uses_committed_results && parameters.contains_key("results_file") {
            return Err(format!(
                "{params_path}.results_file: this engine-generated input cannot be assigned by the assessment"
            ));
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
                && !ids.contains(selector.test.as_str())
            {
                return Err(format!(
                    "{params_path}.{name}.from_result.test: source {} must be an earlier test",
                    selector.test
                ));
            }
        }
        if uses_committed_results {
            let Binding::Text(selectors) = parameters
                .get("tests")
                .ok_or("data operation selectors missing")?
            else {
                return Err(format!("{params_path}.tests: expected repeated test IDs"));
            };
            let mut distinct = BTreeSet::new();
            if selectors.is_empty()
                || selectors.iter().any(|selector| {
                    selector.is_empty() || selector.contains(',') || !distinct.insert(selector)
                })
            {
                return Err(format!(
                    "{params_path}.tests: selectors must be distinct, nonempty IDs supplied as repeated values"
                ));
            }
            for selector in selectors {
                let matched = ids
                    .iter()
                    .filter(|candidate| {
                        *candidate == selector
                            || candidate
                                .strip_prefix(selector)
                                .and_then(|tail| tail.strip_prefix('_'))
                                .is_some_and(|digits| {
                                    digits.len() >= 2
                                        && digits.bytes().all(|byte| byte.is_ascii_digit())
                                })
                    })
                    .collect::<Vec<_>>();
                if matched.is_empty() || matched.iter().any(|source| !tested.contains(*source)) {
                    return Err(format!(
                        "{params_path}.tests: selector {selector:?} must identify earlier required same-platform tests"
                    ));
                }
            }
        }
        if name == "import/csv"
            && parameters.contains_key("external_id") == parameters.contains_key("delivery_name")
        {
            return Err(format!(
                "{params_path}: import/csv requires exactly one of external_id or delivery_name"
            ));
        }
        if let Some(interface) = contract.interface {
            for binding in parameters.values() {
                if let Binding::FileDelivery(delivery) | Binding::DirectoryDelivery(delivery) =
                    binding
                {
                    if matches!(binding, Binding::DirectoryDelivery(_))
                        && settings.value["platform"]["input_mode"] == "share"
                    {
                        return Err(format!(
                            "{params_path}: directory deliveries require transfer input mode"
                        ));
                    }
                    let share = settings.value["platform"]["input_mode"] == "share";
                    let staged = if share {
                        available.contains(delivery.as_str())
                    } else {
                        transfers
                            .get(delivery)
                            .is_some_and(|node| tested.contains(node))
                    };
                    if !staged {
                        return Err(format!(
                            "{params_path}: file delivery {delivery:?} requires an earlier transfer or shared availability gate"
                        ));
                    }
                }
            }
            validate_standalone_bindings(interface, contract, &flags, &parameters, &params_path)?;
        }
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
            _ if matches!(contract.implementation.as_str(), "native" | "external") => {}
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
            flags,
            requires,
            settings: effective.value,
            origins: effective.origins,
        });
    }
    reject_unrestorable_retries(&nodes)?;
    Ok(nodes)
}

/// Reject retries that would remove an imported VM which is still needed.
///
/// A retry starts a new platform VM, and the VM imported by an earlier test is inside the old
/// one. An acquisition is different: its retry keeps the platform VM.
///
/// # Parameters
/// - `nodes`: compiled tests in execution order.
fn reject_unrestorable_retries(nodes: &[Node]) -> Result<()> {
    const IMPORT: &str = "libvirt/import_ova";
    let Some(first) = nodes.iter().position(|node| node.operation == IMPORT) else {
        return Ok(());
    };
    let uses_import = |node: &Node| {
        node.operation != IMPORT
            && (node.operation.starts_with("libvirt/")
                || node.parameters.contains_key("imported_vm"))
    };
    for (index, node) in nodes.iter().enumerate().skip(first + 1) {
        let retries = node.settings["retries"].as_u64().unwrap_or(0);
        if retries == 0
            || node.operation == "delivery/acquire"
            || !nodes[index..].iter().any(uses_import)
        {
            continue;
        }
        let import = nodes[..index]
            .iter()
            .rfind(|node| node.operation == IMPORT)
            .map_or("", |node| &node.id);
        let origin = node
            .origins
            .get("retries")
            .map(|file| format!(" The value {retries} comes from {}.", file.display()))
            .unwrap_or_default();
        return Err(format!(
            "platforms[0].tests[{index}] ({}): retries must be 0 because a retry removes the VM \
             imported by {import:?}.{origin}",
            node.id
        ));
    }
    Ok(())
}

fn validate_standalone_bindings(
    interface: standalone::Interface,
    contract: &Operation,
    flags: &[String],
    bindings: &BTreeMap<String, Binding>,
    field: &str,
) -> Result<()> {
    if contract.id == "import/csv"
        && bindings.contains_key("delivery_name") == bindings.contains_key("external_id")
    {
        return Err(format!("{field}: specify exactly one CSV row selector"));
    }
    if contract.id == "network/nmap"
        && bindings.contains_key("ports")
        && bindings.contains_key("top_ports")
    {
        return Err(format!(
            "{field}: ports and top_ports are mutually exclusive"
        ));
    }
    let source_count = ["disk_path", "ova", "imported_vm"]
        .iter()
        .filter(|name| bindings.contains_key(**name))
        .count();
    if matches!(
        contract.id.as_str(),
        "ova/inspect_disks" | "libguestfs/linux_rootfs_info" | "libguestfs/windows_system_info"
    ) && source_count != 1
    {
        return Err(format!("{field}: expected exactly one disk source"));
    }
    let resolved: BTreeMap<_, _> = bindings
        .iter()
        .map(|(name, binding)| {
            let many = contract.parameters[name].cardinality == Cardinality::Many;
            let value = match binding {
                Binding::Text(values) if many => serde_json::json!(values),
                Binding::Text(values) => serde_json::json!(values[0]),
                Binding::Scalar(value) => serde_json::json!(value),
                Binding::Json(value) => value.clone(),
                Binding::List(values) => serde_json::json!(values),
                Binding::Integer(value) => serde_json::json!(value),
                Binding::Boolean(value) => serde_json::json!(value),
                Binding::FileDelivery(_)
                | Binding::DirectoryDelivery(_)
                | Binding::DeliveryId(_)
                | Binding::FromResult(_) => serde_json::Value::Null,
                Binding::StudentProperty(_) => {
                    let spec = &contract.parameters[name];
                    let sample = match spec.kind {
                        ParameterKind::Integer => serde_json::json!(spec.minimum.unwrap_or(0)),
                        ParameterKind::Boolean => serde_json::json!(false),
                        _ => serde_json::json!("x"),
                    };
                    if many {
                        serde_json::json!([sample])
                    } else {
                        sample
                    }
                }
            };
            (name.as_str(), (value, many))
        })
        .collect();
    for (name, (value, many)) in &resolved {
        if let Some(max) = contract.parameters[*name].max_bytes {
            let exceeds = |value: &serde_json::Value| {
                value
                    .as_str()
                    .map_or_else(|| value.to_string().len(), str::len) as u64
                    > max
            };
            if !value.is_null()
                && if *many {
                    value
                        .as_array()
                        .is_some_and(|values| values.iter().any(exceeds))
                } else {
                    exceeds(value)
                }
            {
                return Err(format!("{field}.{name}: value exceeds declared byte limit"));
            }
        }
    }
    standalone::argv(
        interface,
        &contract.id,
        flags,
        resolved
            .iter()
            .map(|(name, (value, many))| (*name, (value, *many)))
            .collect(),
        (!contract.output_specs.is_empty() || !contract.standalone_outputs.is_empty())
            .then_some("/work/output"),
    )
    .map_err(|error| format!("{field}: {error}"))?;
    Ok(())
}

use thot_core::on_demand::student::student_property_selector;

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
    if let Some(raw) = value.as_str().filter(|s| s.starts_with("$.student.")) {
        let selector = student_property_selector(raw)
            .ok_or_else(|| format!("{field}: invalid student property selector"))?;
        if spec.kind == ParameterKind::DeliveryId {
            return Err(format!(
                "{field}: selectors cannot provide engine-owned delivery IDs"
            ));
        }
        return Ok(Binding::StudentProperty(selector));
    }
    if let Some(selector) = value.get("from_result") {
        keys(value, field, &["from_result"])?;
        return bind_result(selector, spec, field);
    }
    if spec.cardinality == Cardinality::Many && spec.kind != ParameterKind::Text {
        let mut item_spec = spec.clone();
        item_spec.cardinality = Cardinality::One;
        return list(value, field)?
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let item_field = format!("{field}[{index}]");
                match bind(item, &item_spec, &item_field, deliveries)? {
                    Binding::Integer(value) => Ok(serde_json::json!(value)),
                    Binding::Boolean(value) => Ok(serde_json::json!(value)),
                    Binding::Scalar(value) => {
                        serde_json::to_value(value).map_err(|error| error.to_string())
                    }
                    Binding::Json(value) => Ok(value),
                    _ => Err(format!("{item_field}: expected a literal list item")),
                }
            })
            .collect::<Result<_>>()
            .map(Binding::List);
    }
    match (spec.kind, spec.cardinality) {
        (ParameterKind::DeliveryId, Cardinality::One) => Ok(Binding::DeliveryId(
            delivery(value, field, deliveries)?.to_owned(),
        )),
        (ParameterKind::File, Cardinality::One) | (ParameterKind::Directory, Cardinality::One) => {
            keys(value, field, &["delivery"])?;
            let delivery =
                delivery(&value["delivery"], &format!("{field}.delivery"), deliveries)?.to_owned();
            match (spec.kind, deliveries[&delivery].kind) {
                (ParameterKind::File, "file") => Ok(Binding::FileDelivery(delivery)),
                (ParameterKind::Directory, "directory") => Ok(Binding::DirectoryDelivery(delivery)),
                _ => Err(format!(
                    "{field}: delivery kind does not match the parameter"
                )),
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
        (ParameterKind::Json, Cardinality::One) => serde_json::to_value(value)
            .map(Binding::Json)
            .map_err(|error| format!("{field}: {error}")),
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
    if spec.kind == ParameterKind::DeliveryId {
        return Err(format!(
            "{field}: selectors cannot provide engine-owned delivery IDs"
        ));
    }
    let path = format!("{field}.from_result");
    if value.get("on_missing").is_some() {
        return Err(format!(
            "{path}.on_missing: no longer supported; delete this line. When there is no value, the test runs without this parameter"
        ));
    }
    keys(
        value,
        &path,
        &["test", "field", "jsonpath", "regex", "group"],
    )?;
    let test = id(&value["test"], &format!("{path}.test"))?.to_owned();
    let field_path = string(&value["field"], &format!("{path}.field"))?;
    validate_field_path(field_path, &format!("{path}.field"))?;
    let (jsonpath, regex, group) = match (value.get("jsonpath"), value.get("regex")) {
        (Some(jsonpath), None) => {
            let jsonpath = string(jsonpath, &format!("{path}.jsonpath"))?;
            if jsonpath.contains("[?(") {
                validate_result_jsonpath(jsonpath, &format!("{path}.jsonpath"))?;
            } else {
                validate_field_path(jsonpath, &format!("{path}.jsonpath"))?;
            }
            (Some(jsonpath.to_owned()), None, None)
        }
        (None, Some(regex)) => {
            let regex = string(regex, &format!("{path}.regex"))?;
            let expression =
                regex::Regex::new(regex).map_err(|error| format!("{path}.regex: {error}"))?;
            let group = value
                .get("group")
                .map(|group| {
                    group
                        .as_u64()
                        .and_then(|index| u32::try_from(index).ok())
                        .ok_or_else(|| format!("{path}.group: expected a nonnegative integer"))
                })
                .transpose()?;
            if group.is_some_and(|group| group as usize >= expression.captures_len()) {
                return Err(format!(
                    "{path}.group: capture group is not present in regex"
                ));
            }
            (None, Some(regex.to_owned()), group)
        }
        _ => {
            return Err(format!("{path}: specify exactly one of jsonpath or regex"));
        }
    };
    if value.get("group").is_some() && regex.is_none() {
        return Err(format!("{path}.group: only valid with regex"));
    }
    Ok(Binding::FromResult(ResultSelector {
        test,
        field: field_path.into(),
        jsonpath,
        regex,
        group,
    }))
}

/// Validate a dotted path used to select a field from a committed observation.
///
/// # Parameters
/// - `path`: authored object path, rooted at `$`.
/// - `field`: YAML path used to report invalid input.
fn validate_field_path(path: &str, field: &str) -> Result<()> {
    let valid = path.strip_prefix("$.").is_some_and(|path| {
        let bytes = path.as_bytes();
        let mut index = 0;
        let mut need_name = true;
        while index < bytes.len() {
            if need_name {
                let start = index;
                while index < bytes.len()
                    && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
                {
                    index += 1;
                }
                if start == index {
                    return false;
                }
                need_name = false;
            } else if bytes[index] == b'.' {
                index += 1;
                need_name = true;
            } else if bytes[index] == b'[' {
                index += 1;
                let start = index;
                while index < bytes.len() && bytes[index].is_ascii_digit() {
                    index += 1;
                }
                if start == index || index >= bytes.len() || bytes[index] != b']' {
                    return false;
                }
                index += 1;
            } else {
                return false;
            }
        }
        !need_name
    });
    if !valid {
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
    use std::path::Path;

    pub(super) fn requirement_node(operation: &str) -> Node {
        Node {
            id: "network-test".into(),
            name: None,
            description: None,
            filter_jsonpath: None,
            filter_grep: None,
            operation: operation.into(),
            parameters: BTreeMap::new(),
            flags: Vec::new(),
            requires: Vec::new(),
            settings: Value::Null,
            origins: BTreeMap::new(),
        }
    }

    fn requirement_documents(
        network: &str,
        packages: &str,
        credentials: bool,
    ) -> (Document, Document) {
        let profile = serde_yaml::from_str::<Value>(&format!(
            "template_packages: [{packages}]\nsettings: {{platform: {{preparation: {{packages: []}}}}}}\n"
        )).unwrap();
        let settings = serde_yaml::from_str::<Value>(&format!(
            "platform:\n  network: {{student_tests: {network}, default: lab}}\n  guest_credentials: {credentials}\n  preparation: {{packages: []}}\nhost: {{allow_guest_credentials: {credentials}}}\n"
        )).unwrap();
        (
            Document::new(profile, Path::new("profile.yaml")),
            Document::new(settings, Path::new("settings.yaml")),
        )
    }

    #[test]
    fn network_requirements_fail_closed_on_policy_packages_and_credentials() {
        let nmap = requirement_node("network/nmap");
        let (profile, settings) = requirement_documents("deny", "nmap", false);
        assert!(
            super::super::validate_operation_requirements(
                std::slice::from_ref(&nmap),
                &profile,
                &settings
            )
            .unwrap_err()
            .contains("requires networking")
        );
        let rest = requirement_node("rest/request");
        assert!(
            super::super::validate_operation_requirements(
                std::slice::from_ref(&rest),
                &profile,
                &settings
            )
            .unwrap_err()
            .contains("requires networking")
        );
        let http = requirement_node("http/request");
        assert!(
            super::super::validate_operation_requirements(
                std::slice::from_ref(&http),
                &profile,
                &settings
            )
            .unwrap_err()
            .contains("requires networking")
        );

        let (profile, settings) = requirement_documents("allow", "", false);
        assert!(
            super::super::validate_operation_requirements(
                std::slice::from_ref(&nmap),
                &profile,
                &settings
            )
            .unwrap_err()
            .contains("requires nmap")
        );

        let ssh = requirement_node("ssh/get_host_info");
        let (profile, settings) = requirement_documents("allow", "openssh-client", false);
        assert!(
            super::super::validate_operation_requirements(
                std::slice::from_ref(&ssh),
                &profile,
                &settings
            )
            .unwrap_err()
            .contains("host and platform approval")
        );

        let (profile, settings) = requirement_documents("allow", "nmap", true);
        assert!(
            super::super::validate_operation_requirements(
                std::slice::from_ref(&nmap),
                &profile,
                &settings
            )
            .is_ok()
        );

        let http = requirement_node("http/request");
        let (profile, mut settings) = requirement_documents("internet", "", false);
        settings.value["platform"]["network"]["default"] = Value::String("disconnected".into());
        assert!(
            super::super::validate_operation_requirements(
                std::slice::from_ref(&http),
                &profile,
                &settings
            )
            .is_ok()
        );
        assert_eq!(
            super::super::resolve_guest_network(std::slice::from_ref(&http), &settings).unwrap(),
            thot_core::sandbox_contracts::provider::GuestNetwork::UserNat
        );
        let bash = requirement_node("bash/run");
        assert_eq!(
            super::super::resolve_guest_network(std::slice::from_ref(&bash), &settings).unwrap(),
            thot_core::sandbox_contracts::provider::GuestNetwork::UserNat
        );
        assert!(
            super::super::resolve_guest_network(std::slice::from_ref(&nmap), &settings)
                .unwrap_err()
                .contains("isolated lab")
        );
        settings.value["platform"]["network"]["default"] = Value::String("lab".into());
        assert!(
            super::super::resolve_guest_network(std::slice::from_ref(&http), &settings)
                .unwrap_err()
                .contains("cannot be combined")
        );
    }

    /// Validate JSONPath and regex selectors without imposing the target parameter's type.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn result_selector_is_untyped_and_accepts_jsonpath_or_regex() {
        let integer = thot_core::sandbox_contracts::planning::Parameter {
            kind: ParameterKind::Integer,
            cardinality: Cardinality::One,
            required: true,
            default: None,
            minimum: Some(1),
            maximum: Some(128),
            max_bytes: None,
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

        let regex: Value = serde_yaml::from_str(
            "{from_result: {test: inventory, field: '$.stdout', regex: 'partition=([0-9]+)', group: 1}}",
        )
        .unwrap();
        assert!(matches!(
            bind_result(&regex["from_result"], &integer, "parameters.regex").unwrap(),
            Binding::FromResult(_)
        ));
        let invalid_group: Value = serde_yaml::from_str(
            "{from_result: {test: inventory, field: '$.stdout', regex: 'partition=([0-9]+)', group: 2}}",
        )
        .unwrap();
        assert!(bind_result(&invalid_group["from_result"], &integer, "parameters.regex").is_err());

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
}

#[cfg(test)]
mod student_selector_tests {
    use super::*;

    #[test]
    fn resolves_simple_and_bracketed_student_property_selectors() {
        assert_eq!(
            student_property_selector("$.student.properties.web_ip").as_deref(),
            Some("web_ip")
        );
        assert_eq!(
            student_property_selector("$.student.web_ip").as_deref(),
            Some("web_ip")
        );
        assert_eq!(
            student_property_selector("$.student.properties['API.URL']").as_deref(),
            Some("API.URL")
        );
        assert_eq!(
            student_property_selector("$.student.properties['Expected status']").as_deref(),
            Some("Expected status")
        );
        assert_eq!(student_property_selector("$.student.name"), None);
    }

    #[test]
    fn student_selectors_are_allowed_for_expression_and_cli_parameters() {
        let spec = thot_core::sandbox_contracts::planning::Parameter {
            kind: ParameterKind::Text,
            cardinality: Cardinality::One,
            required: true,
            default: None,
            minimum: None,
            maximum: None,
            max_bytes: None,
        };
        for name in ["regex", "jsonpath", "args"] {
            let value: Value = serde_yaml::from_str("'$.student.properties.input'").unwrap();
            assert!(matches!(
                bind(
                    &value,
                    &spec,
                    &format!("parameters.{name}"),
                    &BTreeMap::new()
                )
                .unwrap(),
                Binding::StudentProperty(ref property) if property == "input"
            ));
        }
    }
}

#[cfg(test)]
mod retry_tests {
    use super::{result_binding_tests::requirement_node, *};

    /// Tests of a workflow that imports a VM, uses it and ends with a test that does not.
    fn import_workflow() -> Vec<Node> {
        let mut nodes: Vec<_> = [
            "libvirt/import_ova",
            "delivery/acquire",
            "stats/yaml_extract",
            "libvirt/start_vm",
            "network/nmap",
        ]
        .into_iter()
        .map(requirement_node)
        .collect();
        for (node, id) in
            nodes
                .iter_mut()
                .zip(["import_vm", "get_file", "read", "check_boot", "scan"])
        {
            node.id = id.into();
            node.settings = serde_yaml::from_str("retries: 0").unwrap();
        }
        nodes
    }

    #[test]
    fn inherited_retry_after_import_is_rejected_with_its_origin() {
        for (index, id) in [(2, "read"), (3, "check_boot")] {
            let mut nodes = import_workflow();
            nodes[index].settings = serde_yaml::from_str("retries: 2").unwrap();
            nodes[index]
                .origins
                .insert("retries".into(), "/course/project.yaml".into());
            assert_eq!(
                reject_unrestorable_retries(&nodes).unwrap_err(),
                format!(
                    "platforms[0].tests[{index}] ({id}): retries must be 0 because a retry \
                     removes the VM imported by \"import_vm\". The value 2 comes from \
                     /course/project.yaml."
                )
            );
        }
    }

    /// The import itself can be repeated, and so can a test when nothing needs the VM any more.
    #[test]
    fn acquire_retry_after_import_is_allowed() {
        let mut nodes = import_workflow();
        for index in [0, 1, 4] {
            nodes[index].settings = serde_yaml::from_str("retries: 2").unwrap();
        }
        assert_eq!(reject_unrestorable_retries(&nodes), Ok(()));
    }
}
