//! Compile a selected group, installed contracts and assessment into a frozen run plan.

pub(crate) mod evaluation;
mod inputs;
mod workflow;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::Serialize;
use serde_yaml::Value;
use sha2::{Digest, Sha256};
use thot_core::{
    on_demand::{self, Document, Installation, Result, validate_effective},
    sandbox_contracts::planning::{InstallationCatalog, Operation, Platform, RiskCondition},
};

use evaluation::Evaluation;
use inputs::{Delivery, Student};
use workflow::Node;

#[derive(Debug, Serialize)]
pub struct CompiledPlan {
    digest: String,
    plan: Plan,
}

impl CompiledPlan {
    pub fn alpine_configuration(
        &self,
    ) -> Result<thot_core::sandbox_contracts::provider::AlpineConfiguration> {
        configuration_from_value(&serde_json::to_value(self).map_err(|e| e.to_string())?["plan"])
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn project_name(&self) -> &str {
        &self.plan.project_name
    }
    pub fn group(&self) -> &str {
        &self.plan.group
    }
    pub fn node_count(&self) -> usize {
        self.plan.nodes.len()
    }
    pub fn student_count(&self) -> usize {
        self.plan.students.len()
    }
}

#[derive(Debug, Serialize)]
struct Plan {
    schema_version: &'static str,
    snapshots: BTreeMap<String, Value>,
    environment: BTreeMap<String, String>,
    project_root: PathBuf,
    catalog_root: PathBuf,
    project_id: String,
    project_name: String,
    assessment_name: String,
    group: String,
    platform_id: String,
    profile_id: String,
    profile: Value,
    settings: Value,
    platform: Platform,
    operations: BTreeMap<String, Operation>,
    risks: BTreeSet<String>,
    sources: BTreeMap<String, Value>,
    students: Vec<Student>,
    deliveries: BTreeMap<String, Delivery>,
    nodes: Vec<Node>,
    evaluation: Evaluation,
    origins: BTreeMap<&'static str, BTreeMap<String, PathBuf>>,
}

pub fn compile(
    path: &Path,
    explicit: bool,
    group: Option<&str>,
    install: &Installation,
) -> Result<CompiledPlan> {
    let source = on_demand::resolve(path, explicit, group, install)?;
    let catalog = InstallationCatalog::load(&install.catalog)?;
    compile_resolved(source, &catalog, &install.catalog)
}

/// The engine's entry point before run allocation, authorization or provisioning.
pub fn prepare_run(
    path: &Path,
    explicit: bool,
    group: Option<&str>,
    install: &Installation,
) -> Result<CompiledPlan> {
    compile(path, explicit, group, install)
}

fn compile_resolved(
    mut source: on_demand::ResolvedProject,
    catalog: &InstallationCatalog,
    catalog_directory: &Path,
) -> Result<CompiledPlan> {
    let project = &source.project;
    let project_id = id(
        &project.value["project_id"],
        &project.location("project_id"),
    )?;
    let project_name = label_or(project, "name", project_id)?;
    let assessment_name = label_or(&source.assessment, "name", &project_name)?;
    let entry = &source.assessment.value["platforms"][0];
    let platform_id = id(&entry["id"], "platforms[0].id")?;
    let platform = catalog
        .platforms
        .get("kvm-alpine")
        .ok_or("platforms[0].profile: kvm-alpine missing from installed platform catalog")?;
    let deliveries = inputs::deliveries(&source.assessment.value)?;
    let students = inputs::students(&source, &deliveries)?;
    let mut sources = BTreeMap::new();
    if let Some(definitions) = source.instance.value["sources"].as_mapping() {
        for (name, value) in definitions {
            let mut value = value.clone();
            if value.get("path").is_none() {
                value["path"] = Value::from("deliveries");
            }
            sources.insert(name.as_str().unwrap().to_owned(), value);
        }
    }

    let nodes = workflow::compile(
        &source.assessment,
        &source.settings,
        &deliveries,
        &catalog.operations,
    )?;
    let evaluation = evaluation::compile(&source.assessment.value, &nodes)?;
    validate_effective(&source.settings, &source.profile)?;
    if !source
        .profile
        .value
        .as_mapping()
        .unwrap()
        .contains_key("firmware")
    {
        source.profile.value["firmware"] = Value::from("bios");
        source
            .profile
            .origins
            .insert("firmware".to_owned(), "<reference defaults>".into());
    }
    let operations: BTreeMap<_, _> = nodes
        .iter()
        .map(|node| {
            (
                node.operation.clone(),
                catalog.operations[&node.operation].clone(),
            )
        })
        .collect();
    let risks = platform
        .risks
        .iter()
        .chain(operations.values().flat_map(|operation| &operation.risks))
        .filter(|risk| match risk.when {
            RiskCondition::StudentNetworkAllowed => {
                source.settings.value["platform"]["network"]["student_tests"].as_str()
                    == Some("allow")
            }
        })
        .map(|risk| risk.id.clone())
        .collect();
    let plan = Plan {
        schema_version: "thot.plan/v1",
        snapshots: BTreeMap::from([
            ("project".into(), source.project.value.clone()),
            ("instance".into(), source.instance.value.clone()),
            ("assessment".into(), source.assessment.value.clone()),
        ]),
        environment: BTreeMap::from([
            ("os".into(), std::env::consts::OS.into()),
            ("architecture".into(), std::env::consts::ARCH.into()),
            ("engine_build".into(), env!("CARGO_PKG_VERSION").into()),
        ]),
        project_root: source.root,
        catalog_root: catalog_directory
            .canonicalize()
            .map_err(|error| error.to_string())?,
        project_id: project_id.to_owned(),
        project_name,
        assessment_name,
        group: source.group,
        platform_id: platform_id.to_owned(),
        profile_id: source.profile_id,
        profile: source.profile.value,
        settings: source.settings.value,
        platform: platform.clone(),
        operations,
        risks,
        sources,
        students,
        deliveries,
        nodes,
        evaluation,
        origins: BTreeMap::from([
            ("project", source.project.origins),
            ("instance", source.instance.origins),
            ("assessment", source.assessment.origins),
            ("profile", source.profile.origins),
            ("settings", source.settings.origins),
        ]),
    };
    let canonical = serde_json::to_value(&plan).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec(&canonical).map_err(|error| error.to_string())?;
    Ok(CompiledPlan {
        digest: format!("{:x}", Sha256::digest(bytes)),
        plan,
    })
}

fn id<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    let id = on_demand::string(value, field)?;
    on_demand::validate_id(id, field)?;
    Ok(id)
}

fn label_or(doc: &Document, key: &str, fallback: &str) -> Result<String> {
    if let Some(value) = doc.value.get(key) {
        on_demand::validate_label(value, &doc.location(key))?;
        return Ok(value.as_str().unwrap().to_owned());
    }
    Ok(fallback.to_owned())
}

fn unsupported_unless_empty(value: &Value, parent: &str, key: &str, sequence: bool) -> Result<()> {
    if let Some(value) = value.get(key) {
        let field = if parent.is_empty() {
            key.to_owned()
        } else {
            format!("{parent}.{key}")
        };
        let empty = if sequence {
            on_demand::list(value, &field)?.is_empty()
        } else {
            on_demand::map(value, &field)?.is_empty()
        };
        if !empty {
            return Err(format!(
                "{field}: unsupported in the Bash assessment workflow"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;

pub fn configuration_from_value(
    plan: &serde_json::Value,
) -> Result<thot_core::sandbox_contracts::provider::AlpineConfiguration> {
    let profile = &plan["profile"];
    let settings = &plan["settings"];
    let image = &profile["image"];
    let resources = &settings["platform"]["resources"];
    let mut packages: Vec<String> = profile
        .get("template_packages")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    packages.extend(
        settings["platform"]["preparation"]["packages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned()),
    );
    Ok(
        thot_core::sandbox_contracts::provider::AlpineConfiguration {
            image_url: image["url"].as_str().unwrap().into(),
            image_sha512: image["sha512"].as_str().unwrap().into(),
            release: image["release"].as_str().unwrap().into(),
            cpus: resources["cpus"].as_u64().unwrap() as u32,
            memory_mib: resources["memory_mib"].as_u64().unwrap() as u32,
            disk_gib: resources["disk_gib"].as_u64().unwrap() as u32,
            packages,
            agent: PathBuf::from(
                plan["catalog_root"]
                    .as_str()
                    .ok_or("frozen catalog root missing")?,
            )
            .join(
                plan["platform"]["agent"]["package"]
                    .as_str()
                    .ok_or("frozen agent package missing")?,
            ),
            agent_sha256: plan["platform"]["agent"]["sha256"]
                .as_str()
                .ok_or("frozen agent identity missing")?
                .into(),
            build: plan["platform"]["provider"]["build"]
                .as_str()
                .ok_or("frozen build missing")?
                .into(),
            host_timeout_seconds: settings["runtime"]["host_command_timeout_seconds"]
                .as_u64()
                .unwrap() as u32,
            preparation_timeout_seconds: settings["platform"]["preparation"]["timeout_seconds"]
                .as_u64()
                .unwrap() as u32,
            guest_boot_timeout_seconds: settings["runtime"]["guest_boot_timeout_seconds"]
                .as_u64()
                .unwrap() as u32,
            student_network: settings["platform"]["network"]["student_tests"].as_str()
                == Some("allow"),
        },
    )
}
