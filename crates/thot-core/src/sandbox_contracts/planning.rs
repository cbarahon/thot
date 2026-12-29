//! Versioned installation catalog contracts for the immutable planner.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-14.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io,
    os::unix::fs::PermissionsExt,
    path::Path,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    on_demand::{Result, standalone::Interface, validate_id},
    run_files::FileReference,
};

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binary {
    pub package: String,
    pub build: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Platform {
    pub id: String,
    pub provider: Binary,
    pub engine: Binary,
    pub agent: Binary,
    pub capabilities: BTreeSet<String>,
    pub risks: Vec<Risk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub id: String,
    pub implementation: String,
    pub platform: String,
    pub capability: String,
    pub abi: u32,
    pub binary: Binary,
    pub parameters: BTreeMap<String, Parameter>,
    pub outputs: BTreeMap<String, String>,
    #[serde(default)]
    pub output_specs: Vec<crate::native_test::OutputSpec>,
    pub risks: Vec<Risk>,
    /// Packages that the test needs in the guest, by system: `alpine` or `debian`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub packages: BTreeMap<String, BTreeSet<String>>,
    /// Settings that must be `true` before the test can be used.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub required_settings: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<Interface>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Program of the project, for an external test.
    pub project_executable: Option<FileReference>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub standalone_outputs: BTreeMap<String, crate::native_test::StandaloneOutput>,
}

impl Operation {
    /// Tell whether a test program does it in the guest. Thot does the other ones itself.
    pub fn is_program(&self) -> bool {
        matches!(self.implementation.as_str(), "native" | "external")
    }
}

/// A catalog implementation selected for one installed provider kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogImplementation {
    pub implementation: String,
    pub capability: String,
    pub abi: u32,
    pub binary: Binary,
}

/// Provider-independent operation contract with implementations keyed by provider ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogOperation {
    pub id: String,
    pub implementations: BTreeMap<String, CatalogImplementation>,
    pub parameters: BTreeMap<String, Parameter>,
    pub outputs: BTreeMap<String, String>,
    #[serde(default)]
    pub output_specs: Vec<crate::native_test::OutputSpec>,
    pub risks: Vec<Risk>,
    /// Packages that the test needs in the guest, by system: `alpine` or `debian`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub packages: BTreeMap<String, BTreeSet<String>>,
    /// Settings that must be `true` before the test can be used.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub required_settings: BTreeSet<String>,
    /// Platforms where the test cannot work, with the reason.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub incompatible: BTreeMap<String, String>,
    /// What the professor should know before using the test, by platform.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<Interface>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub kind: ParameterKind,
    #[serde(default)]
    pub cardinality: Cardinality,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub minimum: Option<i64>,
    #[serde(default)]
    pub maximum: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParameterKind {
    DeliveryId,
    File,
    Directory,
    #[serde(alias = "url", alias = "account")]
    Text,
    Scalar,
    #[serde(alias = "any", alias = "query")]
    Json,
    Integer,
    Boolean,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cardinality {
    #[default]
    One,
    Many,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Risk {
    pub id: String,
    pub when: RiskCondition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskCondition {
    StudentNetworkAllowed,
    StudentInternetAllowed,
    GuestCredentialsAllowed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog<T> {
    schema_version: u32,
    entries: Vec<T>,
}

pub struct InstallationCatalog {
    pub platforms: BTreeMap<String, Platform>,
    pub operations: BTreeMap<String, CatalogOperation>,
}

impl InstallationCatalog {
    /// Load and validate platform and operation catalogs against staged executable bytes.
    ///
    /// # Parameters
    /// - `directory`: installed catalog directory containing JSON documents and binaries.
    pub fn load(directory: &Path) -> Result<Self> {
        let platforms = read::<Platform>(directory, "platforms.json", |entry| &entry.id)?;
        let operations = read::<CatalogOperation>(directory, "tests.json", |entry| &entry.id)?;
        for platform in platforms.values() {
            let kind = crate::sandbox_contracts::ProviderKind::from_id(&platform.id)
                .map_err(|error| error.to_string())?;
            if kind == crate::sandbox_contracts::ProviderKind::Docker {
                return Err(format!(
                    "catalog platforms.{}: unsupported provider",
                    platform.id
                ));
            }
            validate_risks(&platform.risks)?;
            verify_binary(directory, &platform.provider)?;
            verify_binary(directory, &platform.agent)?;
            verify_binary(directory, &platform.engine)?;
            if platform.provider.package != "thot"
                || platform.engine.package != "thot-engine"
                || platform.engine.build != platform.provider.build
                || platform.agent.build != platform.provider.build
                || platform.agent.package
                    != match kind {
                        crate::sandbox_contracts::ProviderKind::KvmAlpine => "thot-alpine-agent",
                        crate::sandbox_contracts::ProviderKind::KvmDebian
                        | crate::sandbox_contracts::ProviderKind::Local => "thot-debian-agent",
                        _ => unreachable!(),
                    }
            {
                return Err(format!(
                    "catalog platforms.{}: incompatible executables",
                    platform.id
                ));
            }
        }
        let mut verified = BTreeMap::new();
        let standalone = standalone_contracts()?;
        for operation in operations.values() {
            if operation.interface.is_some() {
                let contract = standalone.get(&operation.id).ok_or_else(|| {
                    format!(
                        "catalog tests.{}: unknown standalone contract",
                        operation.id
                    )
                })?;
                contract.validate(operation, &platforms)?;
                for implementation in operation.implementations.values() {
                    verify_binary(directory, &implementation.binary)?;
                }
                continue;
            }
            if !operation.flags.is_empty() {
                return Err(format!(
                    "catalog tests.{}: SDK tests cannot declare switches",
                    operation.id
                ));
            }
            let (
                expected_implementation,
                expected_capability,
                expected_package,
                parameters,
                outputs,
            ): (_, _, _, &[_], &[_]) = match operation.id.as_str() {
                "delivery/acquire" => (
                    "engine",
                    "delivery.acquire/v1",
                    "thot",
                    &[("delivery", ParameterKind::DeliveryId, Cardinality::One)],
                    &[("availability", "delivery")],
                ),
                "delivery/transfer" => (
                    "engine",
                    "delivery.transfer/v1",
                    "thot",
                    &[("delivery", ParameterKind::DeliveryId, Cardinality::One)],
                    &[("staged_file", "file")],
                ),
                "delivery/release" => (
                    "engine",
                    "delivery.release/v1",
                    "thot",
                    &[("delivery", ParameterKind::DeliveryId, Cardinality::One)],
                    &[("released", "delivery")],
                ),
                "bash/run" => (
                    "native",
                    "module.native-args-context/v1",
                    "thot-test-bash",
                    &[
                        ("script", ParameterKind::File, Cardinality::One),
                        ("args", ParameterKind::Text, Cardinality::Many),
                    ],
                    &[
                        ("exit_code", "integer"),
                        ("stdout", "bytes"),
                        ("stderr", "bytes"),
                    ],
                ),
                "libvirt/import_ova" => (
                    "native",
                    "module.standalone-cli/v1",
                    "thot-test-libvirt",
                    &[
                        ("ova", ParameterKind::File, Cardinality::One),
                        ("name", ParameterKind::Text, Cardinality::One),
                        ("max_vcpus", ParameterKind::Integer, Cardinality::One),
                        ("max_memory_mib", ParameterKind::Integer, Cardinality::One),
                    ],
                    &[
                        ("exit_code", "integer"),
                        ("stdout", "bytes"),
                        ("stderr", "bytes"),
                    ],
                ),
                "libvirt/boot_capture" => (
                    "native",
                    "module.standalone-cli/v1",
                    "thot-test-libvirt",
                    &[
                        ("name", ParameterKind::Text, Cardinality::One),
                        ("boot_capture", ParameterKind::Boolean, Cardinality::One),
                        ("boot_option", ParameterKind::Integer, Cardinality::One),
                        (
                            "time_to_capture_ms",
                            ParameterKind::Integer,
                            Cardinality::One,
                        ),
                        (
                            "detection_timeout_ms",
                            ParameterKind::Integer,
                            Cardinality::One,
                        ),
                        (
                            "capture_interval_ms",
                            ParameterKind::Integer,
                            Cardinality::One,
                        ),
                        (
                            "diagnostic_frame_count",
                            ParameterKind::Integer,
                            Cardinality::One,
                        ),
                    ],
                    &[
                        ("exit_code", "integer"),
                        ("stdout", "bytes"),
                        ("stderr", "bytes"),
                    ],
                ),
                "libvirt/destroy_vm" => (
                    "native",
                    "module.standalone-cli/v1",
                    "thot-test-libvirt",
                    &[("name", ParameterKind::Text, Cardinality::One)],
                    &[
                        ("exit_code", "integer"),
                        ("stdout", "bytes"),
                        ("stderr", "bytes"),
                    ],
                ),
                "libvirt/start_vm" | "libvirt/stop_vm" => (
                    "native",
                    "module.standalone-cli/v1",
                    "thot-test-libvirt",
                    &[("name", ParameterKind::Text, Cardinality::One)],
                    &[
                        ("exit_code", "integer"),
                        ("stdout", "bytes"),
                        ("stderr", "bytes"),
                    ],
                ),
                "ova/inspect_disks" => (
                    "native",
                    "module.native-args-context/v1",
                    "thot-test-disk",
                    &[("imported_vm", ParameterKind::Text, Cardinality::One)],
                    &[
                        ("exit_code", "integer"),
                        ("stdout", "bytes"),
                        ("stderr", "bytes"),
                    ],
                ),
                "libguestfs/linux_rootfs_info" | "libguestfs/windows_system_info" => (
                    "native",
                    "module.native-args-context/v1",
                    "thot-test-disk",
                    &[
                        ("imported_vm", ParameterKind::Text, Cardinality::One),
                        ("disk_id", ParameterKind::Text, Cardinality::One),
                        ("partition_number", ParameterKind::Integer, Cardinality::One),
                    ],
                    &[
                        ("exit_code", "integer"),
                        ("stdout", "bytes"),
                        ("stderr", "bytes"),
                    ],
                ),
                _ => {
                    return Err(format!(
                        "catalog tests.{}: unsupported operation",
                        operation.id
                    ));
                }
            };
            let parameters: BTreeMap<String, Parameter> = parameters
                .iter()
                .map(|(name, kind, cardinality)| {
                    (
                        name.to_string(),
                        Parameter {
                            kind: *kind,
                            cardinality: *cardinality,
                            required: !matches!(
                                (operation.id.as_str(), *name),
                                (
                                    "libvirt/boot_capture",
                                    "boot_capture"
                                        | "boot_option"
                                        | "time_to_capture_ms"
                                        | "detection_timeout_ms"
                                        | "capture_interval_ms"
                                        | "diagnostic_frame_count"
                                ) | ("libvirt/import_ova", "max_vcpus" | "max_memory_mib")
                            ),
                            default: None,
                            minimum: None,
                            maximum: None,
                            max_bytes: None,
                        },
                    )
                })
                .collect();
            let outputs: BTreeMap<String, String> = outputs
                .iter()
                .map(|(name, kind)| (name.to_string(), kind.to_string()))
                .collect();
            if operation.parameters.keys().ne(parameters.keys())
                || operation.parameters.iter().any(|(name, actual)| {
                    let expected = &parameters[name];
                    actual.kind != expected.kind
                        || actual.cardinality != expected.cardinality
                        || actual.required != expected.required
                        || validate_parameter(actual).is_err()
                })
                || operation.outputs != outputs
            {
                return Err(format!(
                    "catalog tests.{}: incompatible implementation contract",
                    operation.id
                ));
            }
            if (!operation.output_specs.is_empty()
                && crate::native_test::validate_output_specs(&operation.output_specs).is_err())
                || (operation.id != "libvirt/boot_capture" && !operation.output_specs.is_empty())
                || (operation.id == "libvirt/boot_capture"
                    && !operation
                        .output_specs
                        .iter()
                        .any(|spec| spec.role == "capture_diagnostics" && spec.required))
            {
                return Err(format!(
                    "catalog tests.{}: invalid artifact declarations",
                    operation.id
                ));
            }
            validate_risks(&operation.risks)?;
            if operation.implementations.is_empty() {
                return Err(format!(
                    "catalog tests.{}: no provider implementations",
                    operation.id
                ));
            }
            for (platform_id, implementation) in &operation.implementations {
                let platform = platforms.get(platform_id).ok_or_else(|| {
                    format!(
                        "catalog tests.{}: missing platform {platform_id}",
                        operation.id
                    )
                })?;
                if !platform.capabilities.contains(&implementation.capability)
                    || implementation.abi != 1
                    || implementation.binary.build != platform.provider.build
                    || implementation.implementation != expected_implementation
                    || implementation.capability != expected_capability
                    || implementation.binary.package
                        != if expected_implementation == "engine" {
                            platform.provider.package.as_str()
                        } else {
                            expected_package
                        }
                {
                    return Err(format!(
                        "catalog tests.{}: incompatible implementation for {platform_id}",
                        operation.id
                    ));
                }
                if expected_implementation == "engine" && implementation.binary != platform.provider
                {
                    return Err(format!(
                        "catalog tests.{}: engine implementation does not match provider binary",
                        operation.id
                    ));
                }
                if let Some(previous) = verified.insert(
                    implementation.binary.package.clone(),
                    &implementation.binary,
                ) {
                    if previous != &implementation.binary {
                        return Err(format!(
                            "catalog tests.{}: conflicting binary identities",
                            operation.id
                        ));
                    }
                } else {
                    verify_binary(directory, &implementation.binary)?;
                }
            }
        }
        Ok(Self {
            platforms,
            operations,
        })
    }

    /// Resolve one operation to the implementation installed for a provider kind.
    ///
    /// # Parameters
    /// - `id`: stable operation ID from an assessment node.
    /// - `kind`: selected provider kind from the installed platform profile.
    pub fn resolve_operation(
        &self,
        id: &str,
        kind: crate::sandbox_contracts::ProviderKind,
    ) -> Result<Operation> {
        let declaration = self
            .operations
            .get(id)
            .ok_or_else(|| format!("unknown test operation {id}"))?;
        let selected =
            declaration.implementations.get(kind.id()).ok_or_else(|| {
                match declaration.incompatible.get(kind.id()) {
                    Some(reason) => format!("{id} does not work on {}: {reason}", kind.id()),
                    None => format!("test {id} is not available on provider {}", kind.id()),
                }
            })?;
        Ok(Operation {
            id: declaration.id.clone(),
            implementation: selected.implementation.clone(),
            platform: kind.id().into(),
            capability: selected.capability.clone(),
            abi: selected.abi,
            binary: selected.binary.clone(),
            parameters: declaration.parameters.clone(),
            outputs: declaration.outputs.clone(),
            output_specs: declaration.output_specs.clone(),
            risks: declaration.risks.clone(),
            packages: declaration.packages.clone(),
            required_settings: declaration.required_settings.clone(),
            interface: declaration.interface,
            flags: declaration.flags.clone(),
            project_executable: None,
            standalone_outputs: BTreeMap::new(),
        })
    }
}

/// Trusted schemas for standalone operations, including future provider implementations.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandaloneContract {
    pub package: String,
    pub providers: BTreeSet<String>,
    pub interface: Interface,
    pub capability: String,
    pub parameters: BTreeMap<String, Parameter>,
    pub output_specs: Vec<crate::native_test::OutputSpec>,
    pub risks: Vec<Risk>,
    /// Packages that the test needs in the guest, by system: `alpine` or `debian`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub packages: BTreeMap<String, BTreeSet<String>>,
    /// Settings that must be `true` before the test can be used.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub required_settings: BTreeSet<String>,
    /// Platforms where the test cannot work, with the reason.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub incompatible: BTreeMap<String, String>,
    /// What the professor should know before using the test, by platform.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: BTreeMap<String, String>,
    #[serde(default)]
    pub flags: Vec<String>,
}

pub fn standalone_contracts() -> Result<BTreeMap<String, StandaloneContract>> {
    serde_json::from_str(include_str!(
        "../../../../packaging/native-tests/contracts/standalone-v1.json"
    ))
    .map_err(|error| error.to_string())
}

impl StandaloneContract {
    fn validate(
        &self,
        operation: &CatalogOperation,
        platforms: &BTreeMap<String, Platform>,
    ) -> Result<()> {
        if operation.interface != Some(self.interface)
            || operation.parameters != self.parameters
            || operation.flags != self.flags
            || operation.output_specs != self.output_specs
            || operation.risks != self.risks
            || operation.packages != self.packages
            || operation.required_settings != self.required_settings
            || operation.incompatible != self.incompatible
            || operation.notes != self.notes
            || operation.outputs.len() != 3
            || ["exit_code", "stdout", "stderr"]
                .into_iter()
                .zip(["integer", "bytes", "bytes"])
                .any(|(name, kind)| {
                    operation
                        .outputs
                        .get(name)
                        .is_none_or(|value| value != kind)
                })
            || operation.implementations.is_empty()
        {
            return Err(format!(
                "catalog tests.{}: incompatible standalone contract",
                operation.id
            ));
        }
        crate::on_demand::standalone::validate_flags(&operation.flags)?;
        for (name, parameter) in &operation.parameters {
            crate::on_demand::standalone::validate_parameter_name(name)?;
            validate_parameter(parameter)?;
        }
        if !operation.output_specs.is_empty() {
            crate::native_test::validate_output_specs(&operation.output_specs)?;
        }
        for (id, implementation) in &operation.implementations {
            let platform = platforms
                .get(id)
                .ok_or_else(|| format!("unknown provider {id}"))?;
            if !self.providers.contains(id)
                || implementation.capability != self.capability
                || !platform.capabilities.contains(&self.capability)
                || implementation.implementation != "native"
                || implementation.abi != 1
                || implementation.binary.package != self.package
                || implementation.binary.build != platform.provider.build
            {
                return Err(format!(
                    "catalog tests.{}: incompatible standalone provider {id}",
                    operation.id
                ));
            }
        }
        Ok(())
    }
}

/// Read a versioned catalog file and reject duplicate entry identifiers.
///
/// # Parameters
/// - `dir`: directory containing the catalog document.
/// - `name`: catalog filename.
/// - `id`: function that returns each entry's stable identifier.
fn read<T: for<'a> Deserialize<'a>>(
    dir: &Path,
    name: &str,
    id: impl Fn(&T) -> &str,
) -> Result<BTreeMap<String, T>> {
    let path = dir.join(name);
    let load = || {
        let file = File::open(&path).map_err(|error| error.to_string())?;
        let catalog: Catalog<T> =
            serde_json::from_reader(file).map_err(|error| error.to_string())?;
        if catalog.schema_version != VERSION {
            return Err(format!(
                "unsupported catalog schema {}",
                catalog.schema_version
            ));
        }
        let mut entries = BTreeMap::new();
        for entry in catalog.entries {
            let key = id(&entry).to_owned();
            if entries.insert(key.clone(), entry).is_some() {
                return Err(format!("duplicate catalog ID {key}"));
            }
        }
        Ok(entries)
    };
    load().map_err(|error| format!("{}: {error}", path.display()))
}

/// Validate unique risk IDs in one platform or operation declaration.
///
/// # Parameters
/// - `risks`: risk declarations to validate.
fn validate_risks(risks: &[Risk]) -> Result<()> {
    let mut ids = BTreeSet::new();
    for risk in risks {
        validate_id(&risk.id, "catalog risk ID")?;
        if !ids.insert(&risk.id) {
            return Err(format!("duplicate catalog risk ID {}", risk.id));
        }
    }
    Ok(())
}

/// Validate parameter defaults and numeric bounds from the installed operation contract.
///
/// # Parameters
/// - `parameter`: catalog parameter declaration to validate.
pub fn validate_parameter(parameter: &Parameter) -> Result<()> {
    if parameter.max_bytes == Some(0) {
        return Err("parameter max_bytes must be positive".into());
    }
    if parameter.cardinality == Cardinality::Many
        && matches!(
            parameter.kind,
            ParameterKind::DeliveryId | ParameterKind::File | ParameterKind::Directory
        )
    {
        return Err("unsupported parameter kind/cardinality combination".into());
    }
    if parameter
        .minimum
        .zip(parameter.maximum)
        .is_some_and(|(minimum, maximum)| minimum > maximum)
    {
        return Err("parameter minimum exceeds maximum".into());
    }
    if (parameter.minimum.is_some() || parameter.maximum.is_some())
        && parameter.kind != ParameterKind::Integer
    {
        return Err("numeric bounds are valid only for integer parameters".into());
    }
    let Some(default) = &parameter.default else {
        return Ok(());
    };
    let valid_value = |value: &serde_json::Value| match parameter.kind {
        ParameterKind::Integer => value.as_i64().is_some_and(|n| {
            parameter.minimum.is_none_or(|minimum| n >= minimum)
                && parameter.maximum.is_none_or(|maximum| n <= maximum)
        }),
        ParameterKind::Boolean => value.is_boolean(),
        ParameterKind::Json => true,
        ParameterKind::Text => value.is_string(),
        ParameterKind::Scalar => value.is_string() || value.is_boolean() || value.is_number(),
        ParameterKind::DeliveryId | ParameterKind::File | ParameterKind::Directory => false,
    };
    let valid = match parameter.cardinality {
        Cardinality::One => valid_value(default),
        Cardinality::Many => default
            .as_array()
            .is_some_and(|values| values.iter().all(valid_value)),
    };
    if !valid {
        return Err("parameter default does not match its kind, cardinality, or bounds".into());
    }
    Ok(())
}

pub fn verify_binary(directory: &Path, binary: &Binary) -> Result<()> {
    validate_id(&binary.package, "catalog binary package")?;
    crate::sandbox_contracts::validate_sha256(&binary.sha256).map_err(|error| error.to_string())?;
    if binary.build != env!("CARGO_PKG_VERSION") {
        return Err(format!(
            "{}: installed build {} does not match planner {}",
            binary.package,
            binary.build,
            env!("CARGO_PKG_VERSION")
        ));
    }
    let path = directory.join(&binary.package);
    let verify = || {
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
            return Err("expected a regular executable".into());
        }
        let mut file = File::open(&path).map_err(|error| error.to_string())?;
        let mut digest = Sha256::new();
        io::copy(&mut file, &mut digest).map_err(|error| error.to_string())?;
        if format!("{:x}", digest.finalize()) != binary.sha256 {
            return Err("binary SHA-256 mismatch".into());
        }
        Ok(())
    };
    verify().map_err(|error: String| format!("{}: {error}", path.display()))
}
