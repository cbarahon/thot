//! Versioned installation catalog contracts for the immutable planner.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io,
    os::unix::fs::PermissionsExt,
    path::Path,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::on_demand::{Result, validate_id};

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
    pub risks: Vec<Risk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub kind: ParameterKind,
    pub cardinality: Cardinality,
    pub required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParameterKind {
    DeliveryId,
    File,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cardinality {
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
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog<T> {
    schema_version: u32,
    entries: Vec<T>,
}

pub struct InstallationCatalog {
    pub platforms: BTreeMap<String, Platform>,
    pub operations: BTreeMap<String, Operation>,
}

impl InstallationCatalog {
    pub fn load(directory: &Path) -> Result<Self> {
        let platforms = read::<Platform>(directory, "platforms.json", |entry| &entry.id)?;
        let operations = read::<Operation>(directory, "tests.json", |entry| &entry.id)?;
        for platform in platforms.values() {
            if platform.id != "kvm-alpine" {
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
                || platform.agent.package != "thot-alpine-agent"
            {
                return Err(format!(
                    "catalog platforms.{}: incompatible executables",
                    platform.id
                ));
            }
        }
        let mut verified = BTreeMap::new();
        for operation in operations.values() {
            let platform = platforms.get(&operation.platform).ok_or_else(|| {
                format!(
                    "catalog tests.{}: missing platform {}",
                    operation.id, operation.platform
                )
            })?;
            if !platform.capabilities.contains(&operation.capability)
                || operation.abi != 1
                || operation.binary.build != platform.provider.build
            {
                return Err(format!(
                    "catalog tests.{}: incompatible capability, ABI or build",
                    operation.id
                ));
            }
            let (implementation, capability, package, parameters, outputs): (_, _, _, &[_], &[_]) =
                match operation.id.as_str() {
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
                    _ => {
                        return Err(format!(
                            "catalog tests.{}: unsupported operation",
                            operation.id
                        ));
                    }
                };
            let parameters = parameters
                .iter()
                .map(|(name, kind, cardinality)| {
                    (
                        name.to_string(),
                        Parameter {
                            kind: *kind,
                            cardinality: *cardinality,
                            required: true,
                        },
                    )
                })
                .collect();
            let outputs = outputs
                .iter()
                .map(|(name, kind)| (name.to_string(), kind.to_string()))
                .collect();
            if operation.implementation != implementation
                || operation.capability != capability
                || operation.binary.package != package
                || operation.parameters != parameters
                || operation.outputs != outputs
                || implementation == "engine" && operation.binary != platform.provider
            {
                return Err(format!(
                    "catalog tests.{}: incompatible implementation contract",
                    operation.id
                ));
            }
            validate_risks(&operation.risks)?;
            if let Some(previous) =
                verified.insert(operation.binary.package.clone(), &operation.binary)
            {
                if previous != &operation.binary {
                    return Err(format!(
                        "catalog tests.{}: conflicting binary identities",
                        operation.id
                    ));
                }
            } else {
                verify_binary(directory, &operation.binary)?;
            }
        }
        Ok(Self {
            platforms,
            operations,
        })
    }
}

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
