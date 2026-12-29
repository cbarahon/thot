//! Compile a selected group, installed contracts and assessment into a frozen run plan.
//! Author: Carlos; created 2026-12-12; last edited by Codex on 2026-12-15.

pub(crate) mod evaluation;
mod external;
mod inputs;
pub mod reevaluation;
mod workflow;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    time::Duration,
};

use serde::Serialize;
use serde_json::Value as JsonValue;
use serde_yaml::Value;
use thot_core::{
    on_demand::{
        self, Document, Installation, RelativePath, Result,
        frozen::{Binding, Delivery, DeliveryKind, FrozenPlan, Node, SavedPlan, Source, Student},
        validate_effective,
    },
    sandbox_contracts::planning::{
        InstallationCatalog, Operation, ParameterKind, Platform, RiskCondition,
    },
    sandbox_contracts::{
        ProviderKind,
        provider::{
            FrozenPreparationScript, GuestNetwork, ImageRequest, ImageSource,
            ProviderConfiguration, ProviderSettings, ResolvedImage,
        },
    },
    sandbox_protocol::{MAX_NATIVE_MODULE_BYTES, MAX_NATIVE_PLAN_BYTES},
};

use thot_core::run_files::FileReference;
pub(crate) use thot_core::run_files::{evaluation_plan_snapshot, execution_plan_digest};

use evaluation::Evaluation;

/// Content of the files named in a plan, by their location in the run.
type PlanFiles = BTreeMap<RelativePath, Vec<u8>>;

#[derive(Debug, Serialize)]
pub struct CompiledPlan {
    digest: String,
    evaluation_digest: String,
    plan: Plan,
    #[serde(skip)]
    files: PlanFiles,
    #[serde(skip)]
    notes: Vec<String>,
}

/// Candidate evaluation compiled against contracts frozen in an existing run.
#[derive(Debug, Serialize)]
pub struct ReevaluationCandidate {
    digest: String,
    evaluation_digest: String,
    plan: JsonValue,
}

impl CompiledPlan {
    /// Resolve the shared and provider-specific runtime configuration from the frozen plan.
    ///
    /// # Parameters
    /// - `self`: compiled immutable plan holding the selected profile and effective settings.
    /// - `catalog`: folder with the installed programs.
    /// - `files`: folder that contains the files of the plan.
    pub fn provider_configuration(
        &self,
        catalog: &Path,
        files: &Path,
    ) -> Result<ProviderConfiguration> {
        provider_configuration(&self.saved()?.plan, catalog, files)
    }
    /// Return the plan as it is read again from a run.
    pub fn saved(&self) -> Result<SavedPlan> {
        SavedPlan::new(serde_json::to_value(self).map_err(|error| error.to_string())?)
    }
    /// Write the project's programs and scripts used by the plan in a new private folder.
    ///
    /// # Parameters
    /// - `directory`: folder to create. The same relative locations are used later in the run.
    pub fn stage_files(&self, directory: &Path) -> Result<()> {
        for (file, content) in &self.files {
            let path = file.resolve(directory);
            let folder = path.parent().ok_or("a file of the plan has no folder")?;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)
                .and_then(|()| {
                    fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(0o600)
                        .open(&path)
                })
                .and_then(|mut saved| saved.write_all(content))
                .map_err(|error| format!("{}: {error}", path.display()))?;
        }
        Ok(())
    }
    /// Platform of the run.
    pub fn provider_kind(&self) -> Result<ProviderKind> {
        self.plan
            .profile
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| "profile kind missing".to_owned())
            .and_then(|kind| ProviderKind::from_id(kind).map_err(|error| error.to_string()))
    }
    /// Image asked for: in the settings, or else in the platform profile.
    pub fn image_request(&self) -> ImageRequest<'_> {
        let platform = &self.plan.settings["platform"];
        let profile = &self.plan.profile["image"];
        if let Some(url) = platform["image_url"].as_str() {
            return ImageRequest {
                url: Some(url),
                sha512: platform["image_sha512"].as_str(),
                version: None,
            };
        }
        ImageRequest {
            url: profile["url"].as_str(),
            sha512: profile["sha512"].as_str(),
            version: profile["release"].as_str(),
        }
    }
    /// Save the image of the run in the plan, which changes its digest.
    ///
    /// # Parameters
    /// - `image`: result of `SandboxProvider::resolve_image`.
    pub fn set_image(&mut self, image: ResolvedImage) -> Result<()> {
        self.plan.image = Some(image);
        let plan = serde_json::to_value(&self.plan).map_err(|error| error.to_string())?;
        self.digest = execution_plan_digest(&plan)?;
        Ok(())
    }
    /// Packages that Thot adds for the internal tests of the assessment.
    pub fn test_packages(&self) -> &BTreeSet<String> {
        &self.plan.test_packages
    }
    /// Time allowed to prepare the platform, which includes downloading its image.
    pub fn preparation_timeout(&self) -> Duration {
        let seconds = &self.plan.settings["platform"]["preparation"]["timeout_seconds"];
        Duration::from_secs(seconds.as_u64().unwrap_or_default())
    }
    /// Every package that the tests need on a platform that does not prepare its own system.
    pub fn needed_packages(&self) -> BTreeSet<String> {
        let packages = &self.plan.settings["platform"]["preparation"]["packages"];
        packages
            .as_sequence()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .chain(self.plan.test_packages.iter().cloned())
            .collect()
    }
    /// What the professor should know about these tests on this platform.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    /// Return the digest of the independently frozen evaluation rules.
    ///
    /// # Parameters
    /// - `self`: compiled plan containing execution and evaluation phases.
    pub fn evaluation_digest(&self) -> &str {
        &self.evaluation_digest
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
    /// Return the longest time that one student can take, for `thot run --plan`.
    ///
    /// Every attempt may have to start the VM again, and has the full time of the test. The
    /// seconds needed to copy files, save results and remove the VM are not included.
    pub fn longest_student_time(&self) -> Duration {
        let boot = self.plan.settings["runtime"]["guest_boot_timeout_seconds"]
            .as_u64()
            .filter(|_| self.provider_kind().is_ok_and(ProviderKind::uses_image))
            .unwrap_or_default();
        Duration::from_secs(
            self.plan
                .nodes
                .iter()
                .map(|node| {
                    let boot = if node.operation == "delivery/release" {
                        0
                    } else {
                        boot
                    };
                    let attempts = u64::from(node.settings.retries) + 1;
                    attempts * (boot + node.settings.timeout_seconds)
                })
                .sum(),
        )
    }
}

#[derive(Debug, Serialize)]
struct Plan {
    schema_version: &'static str,
    snapshots: BTreeMap<String, Value>,
    environment: BTreeMap<String, String>,
    project_id: String,
    project_name: String,
    assessment_name: String,
    group: String,
    /// Students chosen for this run, in roster order. Absent for the whole class.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    selection: Vec<String>,
    platform_id: String,
    profile_id: String,
    profile: Value,
    settings: Value,
    guest_network: GuestNetwork,
    platform: Platform,
    operations: BTreeMap<String, Operation>,
    preparation_scripts: Vec<FrozenPreparationScript>,
    /// Packages that the internal tests need and the configuration does not list.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    test_packages: BTreeSet<String>,
    /// Image chosen for the run. Absent until [`CompiledPlan::set_image`].
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<ResolvedImage>,
    risks: BTreeSet<String>,
    sources: BTreeMap<String, Source>,
    students: Vec<Student>,
    deliveries: BTreeMap<String, Delivery>,
    nodes: Vec<Node>,
    evaluation: Evaluation,
    origins: BTreeMap<&'static str, BTreeMap<String, RelativePath>>,
}

/// Validate generated roster and assignment data without requiring an installed catalog.
pub fn validate_candidate(directory: &Path, instance: &Value, assessment: &Value) -> Result<()> {
    let deliveries = inputs::deliveries(assessment)?;
    inputs::read_students(instance, directory, &deliveries)?;
    Ok(())
}

/// Compile the selected project into a provider-qualified immutable plan.
///
/// # Parameters
/// - `path`: project directory or a path below it.
/// - `explicit`: whether `path` was explicitly selected by the caller.
/// - `group`: optional group ID when the project has multiple groups.
/// - `students`: IDs of the students to run; empty means the whole class.
/// - `install`: locations of installed defaults, profiles, native assets, and catalogs.
pub fn compile(
    path: &Path,
    explicit: bool,
    group: Option<&str>,
    students: &[String],
    install: &Installation,
) -> Result<CompiledPlan> {
    compile_candidate(path, explicit, group, students, install, None)
}

pub fn compile_candidate(
    path: &Path,
    explicit: bool,
    group: Option<&str>,
    students: &[String],
    install: &Installation,
    candidate: Option<serde_yaml::Value>,
) -> Result<CompiledPlan> {
    let source = on_demand::resolve_candidate(path, explicit, group, install, candidate)?;
    let catalog = InstallationCatalog::load(&install.catalog)?;
    compile_resolved(source, students, &catalog, install)
}

/// Compile and validate a run before allocation, authorization, or provisioning.
///
/// # Parameters
/// - `path`: project directory or a path below it.
/// - `explicit`: whether `path` was explicitly selected by the caller.
/// - `group`: optional group ID when the project has multiple groups.
/// - `students`: IDs of the students to run; empty means the whole class.
/// - `install`: locations of installed defaults, profiles, native assets, and catalogs.
pub fn prepare_run(
    path: &Path,
    explicit: bool,
    group: Option<&str>,
    students: &[String],
    install: &Installation,
) -> Result<CompiledPlan> {
    compile(path, explicit, group, students, install)
}

/// Compile the current evaluation definition against a terminal run's frozen contracts.
///
/// This path deliberately does not load the installed provider catalog or resolve binaries.
/// It validates the current project workflow and student inputs using the operation contracts
/// saved with the run, then replaces only those candidate fields used for compatibility and
/// evaluation. Execution assets and provider binaries are not needed to reassess saved evidence.
///
/// # Parameters
/// - `path`: project directory or a path below it.
/// - `explicit`: whether `path` was explicitly selected by the caller.
/// - `group`: optional group ID when the project has multiple groups.
/// - `install`: locations of reference defaults and settings used by project resolution.
/// - `frozen`: validated saved run envelope containing its original plan and operation contracts.
pub fn prepare_reevaluation(
    path: &Path,
    explicit: bool,
    group: Option<&str>,
    install: &Installation,
    frozen: &SavedPlan,
) -> Result<ReevaluationCandidate> {
    let source = on_demand::resolve_candidate(path, explicit, group, install, None)?;
    let frozen_plan = &frozen.document()["plan"];
    let provider_id = frozen.plan.profile.kind.as_str();
    if source.profile.value["kind"].as_str() != Some(provider_id) {
        return Err("current project provider differs from the terminal run; use thot run to change providers".into());
    }
    let deliveries = inputs::deliveries(&source.assessment.value)?;
    let (students, sources) = inputs::students(&source, &deliveries)?;
    // A run of some students is graded for those that are still in the roster.
    let selected = &frozen.plan.selection;
    let students = students
        .into_iter()
        .filter(|student| selected.is_empty() || selected.contains(&student.student_id))
        .collect::<Vec<_>>();
    let nodes = workflow::compile(
        &source.assessment,
        &source.settings,
        &deliveries,
        &frozen.plan.operations,
        provider_id,
    )
    .map_err(|error| {
        // The run saved only the operations that it used, so a new test can stop here.
        reevaluation::tests_without_results(
            frozen_plan,
            &source.assessment.value["platforms"][0]["tests"],
        )
        .require_compatible()
        .err()
        .unwrap_or(error)
    })?;
    let evaluation = evaluation::compile(&source.assessment.value, &nodes)?;

    let mut plan = frozen_plan.clone();
    plan["project_id"] = serde_json::to_value(
        source.project.value["project_id"]
            .as_str()
            .ok_or("project_id is missing")?,
    )
    .map_err(|error| error.to_string())?;
    plan["group"] = serde_json::Value::String(source.group);
    plan["snapshots"]["project"] =
        serde_json::to_value(source.project.value).map_err(|error| error.to_string())?;
    plan["snapshots"]["instance"] =
        serde_json::to_value(source.instance.value).map_err(|error| error.to_string())?;
    plan["snapshots"]["assessment"] =
        serde_json::to_value(source.assessment.value).map_err(|error| error.to_string())?;
    plan["students"] = serde_json::to_value(students).map_err(|error| error.to_string())?;
    plan["sources"] = serde_json::to_value(sources).map_err(|error| error.to_string())?;
    plan["deliveries"] = serde_json::to_value(deliveries).map_err(|error| error.to_string())?;
    plan["nodes"] = serde_json::to_value(nodes).map_err(|error| error.to_string())?;
    plan["evaluation"] = serde_json::to_value(evaluation).map_err(|error| error.to_string())?;

    let envelope = serde_json::json!({"schema_version": frozen.document()["schema_version"], "digest": frozen.digest(), "plan": plan});
    let evaluation_digest = evaluation_plan_snapshot(&envelope)?.digest;
    let plan = envelope["plan"].clone();
    Ok(ReevaluationCandidate {
        digest: frozen.digest().to_owned(),
        evaluation_digest,
        plan,
    })
}

/// Compile an already-resolved project against installed provider and operation contracts.
///
/// # Parameters
/// - `source`: project documents and effective settings with provenance.
/// - `wanted`: IDs of the students to run; empty means the whole class.
/// - `catalog`: validated installed platform and operation catalog.
/// - `install`: installed folders, used to find preparation scripts and to describe origins.
fn compile_resolved(
    mut source: on_demand::ResolvedProject,
    wanted: &[String],
    catalog: &InstallationCatalog,
    install: &Installation,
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
    let provider_id = source.profile.value["kind"]
        .as_str()
        .ok_or("profile kind missing")?;
    let provider_kind = ProviderKind::from_id(provider_id).map_err(|error| error.to_string())?;
    let platform = catalog.platforms.get(provider_id).ok_or_else(|| {
        format!("platforms[0].profile: provider {provider_id} is not installed or qualified")
    })?;
    require_compatible_tests(&source.assessment, catalog, provider_id)?;
    let deliveries = inputs::deliveries(&source.assessment.value)?;
    let (students, sources) = inputs::students(&source, &deliveries)?;
    let students = inputs::select_students(students, wanted)?;
    let selection = if wanted.is_empty() {
        Vec::new()
    } else {
        students
            .iter()
            .map(|student| student.student_id.clone())
            .collect()
    };

    let mut operations_for_provider: BTreeMap<_, _> = catalog
        .operations
        .keys()
        .filter_map(|operation_id| {
            catalog
                .resolve_operation(operation_id, provider_kind)
                .ok()
                .map(|operation| (operation_id.clone(), operation))
        })
        .collect();
    let (external, mut files) =
        external::compile(&source.assessment.value, &source.root, provider_id)?;
    operations_for_provider.extend(external);
    let mut nodes = workflow::compile(
        &source.assessment,
        &source.settings,
        &deliveries,
        &operations_for_provider,
        provider_id,
    )?;
    validate_operation_requirements(
        provider_kind,
        &nodes,
        &operations_for_provider,
        &source.settings,
    )?;
    let guest_network = resolve_guest_network(provider_kind, &nodes, &source.settings)?;
    let evaluation = evaluation::compile(&source.assessment.value, &nodes)?;
    validate_effective(&source.settings, &source.profile)?;
    let (preparation_scripts, script_files) =
        resolve_scripts(&source.root, install, &source.settings)?;
    for node in &mut nodes {
        node.origins = install
            .saved_origins(&source.root, std::mem::take(&mut node.origins))?
            .into_iter()
            .map(|(field, origin)| (field, origin.as_str().into()))
            .collect();
    }
    if provider_kind.uses_image()
        && !source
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
                operations_for_provider[&node.operation].clone(),
            )
        })
        .collect();
    let listed = [
        &source.profile.value["template_packages"],
        &source.settings.value["platform"]["preparation"]["packages"],
    ];
    let test_packages = required_packages(&nodes, &operations, provider_kind.package_system())
        .into_iter()
        .filter(|package| {
            !listed
                .iter()
                .filter_map(|packages| packages.as_sequence())
                .flatten()
                .any(|listed| listed.as_str() == Some(package))
        })
        .collect();
    // Programs that no test uses are not saved with the run.
    let used: BTreeSet<_> = operations
        .values()
        .filter_map(|operation| Some(&operation.project_executable.as_ref()?.file))
        .collect();
    files.retain(|file, _| used.contains(file));
    if files.values().map(Vec::len).sum::<usize>() as u64 > MAX_NATIVE_PLAN_BYTES {
        return Err(format!(
            "extern: the programs used by the tests are larger than {} MiB in total",
            MAX_NATIVE_PLAN_BYTES / 1024 / 1024
        ));
    }
    files.extend(script_files);
    let risks = platform
        .risks
        .iter()
        .chain(operations.values().flat_map(|operation| &operation.risks))
        .filter(|risk| match risk.when {
            // The local platform shows its own warning, which includes the network.
            RiskCondition::StudentNetworkAllowed => {
                guest_network != GuestNetwork::Host
                    && source.settings.value["platform"]["network"]["student_tests"].as_str()
                        == Some("allow")
            }
            RiskCondition::StudentInternetAllowed => guest_network == GuestNetwork::UserNat,
            RiskCondition::GuestCredentialsAllowed => {
                source.settings.value["platform"]["guest_credentials"].as_bool() == Some(true)
                    && source.settings.value["host"]["allow_guest_credentials"].as_bool()
                        == Some(true)
            }
        })
        .map(|risk| risk.id.clone())
        .chain((guest_network == GuestNetwork::UserNat).then(|| "student-internet".to_owned()))
        .collect::<BTreeSet<_>>();
    let mut origins = BTreeMap::new();
    for (name, document) in [
        ("project", &source.project),
        ("instance", &source.instance),
        ("assessment", &source.assessment),
        ("profile", &source.profile),
        ("settings", &source.settings),
    ] {
        origins.insert(
            name,
            install.saved_origins(&source.root, document.origins.clone())?,
        );
    }
    let notes = operations
        .keys()
        .filter_map(|id| {
            Some(format!(
                "{id}: {}",
                catalog.operations.get(id)?.notes.get(provider_kind.id())?
            ))
        })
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
        project_id: project_id.to_owned(),
        project_name,
        assessment_name,
        group: source.group,
        selection,
        platform_id: platform_id.to_owned(),
        profile_id: source.profile_id,
        profile: source.profile.value,
        settings: source.settings.value,
        guest_network,
        platform: platform.clone(),
        operations,
        preparation_scripts,
        test_packages,
        image: None,
        risks,
        sources,
        students,
        deliveries,
        nodes,
        evaluation,
        origins,
    };
    let canonical = serde_json::to_value(&plan).map_err(|error| error.to_string())?;
    let digest = execution_plan_digest(&canonical)?;
    let evaluation_digest = evaluation_plan_snapshot(&canonical)?.digest;
    Ok(CompiledPlan {
        digest,
        evaluation_digest,
        plan,
        files,
        notes,
    })
}

/// Refuse the tests that cannot work on the platform, with the reason.
fn require_compatible_tests(
    assessment: &Document,
    catalog: &InstallationCatalog,
    provider: &str,
) -> Result<()> {
    let tests = assessment.value["platforms"][0]["tests"].as_sequence();
    for (index, test) in tests.into_iter().flatten().enumerate() {
        let Some(operation) = test["test"].as_str() else {
            continue;
        };
        if let Some(reason) = catalog
            .operations
            .get(operation)
            .and_then(|operation| operation.incompatible.get(provider))
        {
            return Err(format!(
                "{}: {operation} does not work on {provider}: {reason}",
                assessment.location(&format!("platforms[0].tests[{index}].test"))
            ));
        }
    }
    Ok(())
}

/// Resolve preparation scripts, verify their pins, and describe them for the plan.
///
/// Project-authored files must remain below `definition/`; installed built-ins
/// are resolved below the supplied native asset directory. Symlink components
/// and digest mismatches are rejected before the run can allocate resources.
///
/// # Parameters
/// - `root`: canonical project directory.
/// - `install`: installed folders; the native one contains the built-in scripts.
/// - `settings`: effective settings document with origin information.
///
/// # Returns
/// The scripts, and the content of the files that they refer to.
fn resolve_scripts(
    root: &Path,
    install: &Installation,
    settings: &Document,
) -> Result<(Vec<FrozenPreparationScript>, PlanFiles)> {
    let declared = settings.value["platform"]["preparation"]["scripts"]
        .as_sequence()
        .ok_or("platform.preparation.scripts must resolve to a list")?;
    let mut result = Vec::with_capacity(declared.len());
    let mut files = PlanFiles::new();
    for (index, script) in declared.iter().enumerate() {
        let location = format!("platform.preparation.scripts[{index}]");
        let origin = settings
            .origins
            .get(&format!("{location}.path"))
            .cloned()
            .unwrap_or_default();
        let relative = script["path"]
            .as_str()
            .ok_or_else(|| format!("{}: path is required", settings.location(&location)))?;
        let (base, relative_path) = if let Some(path) = relative.strip_prefix("builtin/") {
            (install.native.as_path(), Path::new("builtin").join(path))
        } else {
            if origin
                .canonicalize()
                .ok()
                .and_then(|path| path.strip_prefix(root).ok().map(Path::to_path_buf))
                .is_none()
            {
                return Err(format!(
                    "{}: non-project layers may reference only builtin scripts",
                    settings.location(&format!("{location}.path"))
                ));
            }
            if !relative.starts_with("definition/") {
                return Err(format!(
                    "{}: project scripts must be below definition/",
                    settings.location(&format!("{location}.path"))
                ));
            }
            (root, PathBuf::from(relative))
        };
        if relative_path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(format!(
                "{}: script path is not confined",
                settings.location(&format!("{location}.path"))
            ));
        }
        let base = base
            .canonicalize()
            .map_err(|error| format!("{}: {error}", base.display()))?;
        let target = base.join(&relative_path);
        let mut current = base.clone();
        for component in relative_path.components() {
            if let Component::Normal(part) = component {
                current.push(part);
                let metadata = fs::symlink_metadata(&current)
                    .map_err(|error| format!("{}: {error}", current.display()))?;
                if metadata.file_type().is_symlink() {
                    return Err(format!(
                        "{}: symlinks are not allowed in script paths",
                        settings.location(&format!("{location}.path"))
                    ));
                }
            }
        }
        let metadata =
            fs::metadata(&target).map_err(|error| format!("{}: {error}", target.display()))?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(format!(
                "{}: expected a private regular script file",
                target.display()
            ));
        }
        if metadata.len() > MAX_NATIVE_MODULE_BYTES {
            return Err(format!(
                "{}: a script can have at most {} MiB",
                target.display(),
                MAX_NATIVE_MODULE_BYTES / 1024 / 1024
            ));
        }
        let bytes = fs::read(&target).map_err(|error| format!("{}: {error}", target.display()))?;
        let name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("script name is not UTF-8")?;
        // The number keeps apart two scripts with the same name.
        let saved = RelativePath::try_from(format!("files/preparation/{}-{name}", index + 1))?;
        let content = FileReference::new(saved.clone(), &bytes);
        files.insert(saved, bytes);
        if let Some(expected) = script["sha256"].as_str()
            && expected != content.sha256
        {
            return Err(format!(
                "{}: SHA-256 does not match the declared script pin",
                settings.location(&format!("{location}.sha256"))
            ));
        }
        let timeout_seconds = script["timeout_seconds"].as_u64().unwrap_or(180) as u32;
        let saved_origin = install
            .saved_origins(
                root,
                BTreeMap::from([(
                    location.clone(),
                    settings
                        .origins
                        .get(&format!("{location}.path"))
                        .cloned()
                        .unwrap_or_else(|| target.clone()),
                )]),
            )?
            .remove(&location)
            .expect("one origin was given");
        result.push(FrozenPreparationScript {
            path: relative.to_owned(),
            timeout_seconds,
            content,
            origin: saved_origin,
        });
    }
    Ok((result, files))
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

fn is_network_operation(operation: &str) -> bool {
    matches!(
        operation,
        "network/nmap"
            | "ssh/get_host_info"
            | "http/request"
            | "http/collect"
            | "rest/request"
            | "rest/collect"
            | "rest/request_from_result"
    )
}

/// Choose the network of the tests.
fn resolve_guest_network(
    kind: ProviderKind,
    nodes: &[Node],
    settings: &Document,
) -> Result<GuestNetwork> {
    if kind == ProviderKind::Local {
        return Ok(GuestNetwork::Host);
    }
    let policy = settings.value["platform"]["network"]["student_tests"]
        .as_str()
        .unwrap_or("deny");
    let has_network_operation = nodes
        .iter()
        .any(|node| is_network_operation(&node.operation));
    let default = settings.value["platform"]["network"]["default"].as_str();
    match policy {
        "deny" if has_network_operation => Err(format!(
            "{}: this workflow requires networking; set student_tests to internet or allow with a named isolated network",
            settings.location("platform.network.student_tests")
        )),
        "deny" => Ok(GuestNetwork::Disabled),
        "internet" => {
            if has_network_operation
                && nodes.iter().any(|node| {
                    matches!(
                        node.operation.as_str(),
                        "network/nmap" | "ssh/get_host_info"
                    )
                })
            {
                return Err(format!(
                    "{}: network/nmap and ssh/get_host_info require an isolated lab and cannot use student_tests: internet",
                    settings.location("platform.network.student_tests")
                ));
            }
            if default.is_some_and(|name| name != "disconnected") {
                return Err(format!(
                    "{}: student_tests: internet cannot be combined with a named platform.network.default; set it to disconnected",
                    settings.location("platform.network.default")
                ));
            }
            if !settings.value["host"]["allow_internet"]
                .as_bool()
                .unwrap_or(true)
            {
                return Err(format!(
                    "{}: Internet access is disabled by host policy",
                    settings.location("host.allow_internet")
                ));
            }
            Ok(GuestNetwork::UserNat)
        }
        "allow" if has_network_operation => match default {
            Some(name) if name != "disconnected" => {
                Ok(GuestNetwork::Isolated { name: name.into() })
            }
            _ => Err(format!(
                "{}: network operations require an approved named network or student_tests: internet",
                settings.location("platform.network")
            )),
        },
        "allow" => Ok(GuestNetwork::Disabled),
        _ => Err(format!(
            "{}: unsupported student network policy",
            settings.location("platform.network.student_tests")
        )),
    }
}

/// Check the network policy and the settings that the selected tests need.
///
/// # Parameters
/// - `kind`: platform of the run.
/// - `nodes`: compiled workflow nodes with provider-resolved operation IDs.
/// - `operations`: contracts of the operations available on the platform.
/// - `settings`: effective project and platform settings.
fn validate_operation_requirements(
    kind: ProviderKind,
    nodes: &[Node],
    operations: &BTreeMap<String, Operation>,
    settings: &Document,
) -> Result<()> {
    resolve_guest_network(kind, nodes, settings)?;
    for node in nodes {
        for path in &operations[&node.operation].required_settings {
            let value = path
                .split('.')
                .fold(&settings.value, |value, key| &value[key]);
            if value.as_bool() != Some(true) {
                return Err(format!(
                    "{}: {} needs {path}: true",
                    settings.location(path),
                    node.operation
                ));
            }
        }
    }
    Ok(())
}

/// List the packages that the internal tests of a workflow need in the guest.
///
/// # Parameters
/// - `nodes`: compiled workflow nodes.
/// - `catalog`: contracts of the operations that the nodes use.
/// - `system`: `alpine` or `debian`.
fn required_packages(
    nodes: &[Node],
    catalog: &BTreeMap<String, Operation>,
    system: &str,
) -> BTreeSet<String> {
    nodes
        .iter()
        .filter_map(|node| catalog.get(&node.operation)?.packages.get(system))
        .flatten()
        .cloned()
        .collect()
}

#[cfg(test)]
pub(crate) mod tests;

/// Verify that directory inputs used by a frozen plan fit the supported execution path.
///
/// Directory delivery currently means a local directory copied through the transfer
/// channel and extracted for an operation that declares a directory parameter.
pub(crate) fn require_dispatchable_interfaces(plan: &FrozenPlan) -> Result<()> {
    for node in &plan.nodes {
        for (parameter, binding) in &node.parameters {
            let Binding::DirectoryDelivery(delivery) = binding else {
                continue;
            };
            if plan.settings.platform.input_mode != "transfer" {
                return Err(format!(
                    "directory delivery {delivery:?} requires transfer input mode"
                ));
            }
            if plan
                .deliveries
                .get(delivery)
                .is_none_or(|role| role.kind != DeliveryKind::Directory)
            {
                return Err(format!(
                    "directory delivery binding {delivery:?} does not name a directory role"
                ));
            }
            if plan
                .operation(node)?
                .parameters
                .get(parameter)
                .is_none_or(|parameter| parameter.kind != ParameterKind::Directory)
            {
                return Err(format!(
                    "directory delivery binding {delivery:?} requires an operation directory parameter"
                ));
            }
            for student in &plan.students {
                let Some(assignment) = student.assignments.get(delivery) else {
                    continue;
                };
                if !matches!(
                    plan.sources.get(&assignment.source),
                    Some(Source::Local { .. })
                ) {
                    return Err(format!(
                        "directory delivery {delivery:?} currently requires a local source"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// List the files that a saved plan refers to.
pub(crate) fn plan_files(plan: &FrozenPlan) -> Result<Vec<&FileReference>> {
    let programs = plan
        .operations
        .values()
        .filter_map(|operation| operation.project_executable.as_ref());
    let scripts = plan
        .preparation_scripts
        .iter()
        .map(|script| &script.content);
    programs
        .chain(scripts)
        .map(|reference| {
            if !reference.file.as_str().starts_with("files/") {
                return Err(format!(
                    "{}: a file of the plan must be below files/",
                    reference.file.as_str()
                ));
            }
            Ok(reference)
        })
        .collect()
}

/// Read the image that a saved plan uses.
///
/// Plans saved before images were chosen for each run have it in their profile.
pub(crate) fn saved_image(plan: &FrozenPlan) -> Result<ResolvedImage> {
    if let Some(image) = &plan.image {
        return Ok(image.clone());
    }
    let image = &plan.profile.image;
    match (&image.url, &image.sha512, &image.release) {
        (Some(url), Some(sha512), Some(version)) => Ok(ResolvedImage {
            url: url.clone(),
            version: version.clone(),
            sha512: sha512.clone(),
            source: ImageSource::ProjectUrl,
            notice: None,
        }),
        _ => Err("the plan has no image".into()),
    }
}

/// Return the guest network of a plan, after checking that it agrees with the settings.
fn saved_guest_network(plan: &FrozenPlan) -> Result<GuestNetwork> {
    let network = &plan.settings.platform.network;
    let policy = network.student_tests.as_deref();
    let named = network
        .default
        .as_deref()
        .filter(|name| *name != "disconnected");
    let uses_network = plan
        .nodes
        .iter()
        .any(|node| is_network_operation(&node.operation));
    let Some(saved) = &plan.guest_network else {
        // Historical plans predate the frozen field. Reconstruct only their legacy
        // disconnected or named isolated behavior from the frozen settings.
        return match policy {
            Some("internet") => Err(
                "historical plan has an Internet request but no frozen guest network mode".into(),
            ),
            Some("allow") if uses_network => named
                .map(|name| GuestNetwork::Isolated { name: name.into() })
                .ok_or_else(|| {
                    "historical network workflow has no configured isolated network".into()
                }),
            _ => Ok(GuestNetwork::Disabled),
        };
    };
    let local = plan.profile.kind == ProviderKind::Local.id();
    if local != (*saved == GuestNetwork::Host) {
        return Err("the network in the plan does not belong to its platform".into());
    }
    match (saved, policy.unwrap_or("deny")) {
        (GuestNetwork::Host, "allow" | "internet") => {}
        (GuestNetwork::UserNat, "internet") => {
            if named.is_some()
                || plan.settings.host.allow_internet == Some(false)
                || plan.nodes.iter().any(|node| {
                    matches!(
                        node.operation.as_str(),
                        "network/nmap" | "ssh/get_host_info"
                    )
                })
            {
                return Err(
                    "frozen Internet network mode conflicts with settings or workflow".into(),
                );
            }
        }
        (GuestNetwork::Isolated { name }, "allow") => {
            if network.default.as_ref() != Some(name) || !uses_network {
                return Err(
                    "frozen isolated network mode conflicts with settings or workflow".into(),
                );
            }
        }
        (GuestNetwork::Disabled, "deny" | "allow") if !uses_network => {}
        _ => return Err("frozen guest network mode conflicts with settings".into()),
    }
    Ok(saved.clone())
}

/// Build provider configuration from a frozen plan or verified recovery snapshot.
///
/// # Parameters
/// - `plan`: immutable plan containing the selected profile and settings.
/// - `catalog`: folder with the installed programs. It is never read from the saved plan.
/// - `files`: folder that contains the files named in the plan, normally the run.
pub fn provider_configuration(
    plan: &FrozenPlan,
    catalog: &Path,
    files: &Path,
) -> Result<ProviderConfiguration> {
    require_dispatchable_interfaces(plan)?;
    let guest_network = saved_guest_network(plan)?;
    let settings = &plan.settings;
    let platform = &settings.platform;
    let kind = ProviderKind::from_id(&plan.profile.kind).map_err(|error| error.to_string())?;
    let image = kind.uses_image().then(|| saved_image(plan)).transpose()?;
    let provider_settings = match kind {
        ProviderKind::Local => ProviderSettings::Local,
        ProviderKind::KvmAlpine => ProviderSettings::Alpine { no_kvmapf: true },
        ProviderKind::KvmDebian => ProviderSettings::Debian {
            nested_libvirt: true,
        },
        _ => {
            return Err(format!(
                "provider {} has no qualified configuration",
                plan.profile.kind
            ));
        }
    };
    Ok(ProviderConfiguration {
        kind,
        provider_settings,
        image,
        cpus: platform.resources.cpus,
        memory_mib: platform.resources.memory_mib,
        disk_gib: platform.resources.disk_gib,
        packages: [
            &plan.profile.template_packages,
            &platform.preparation.packages,
            &plan.test_packages,
        ]
        .into_iter()
        .flatten()
        .cloned()
        .collect(),
        agent: catalog.join(&plan.platform.agent.package),
        agent_sha256: plan.platform.agent.sha256.clone(),
        build: plan.platform.provider.build.clone(),
        host_timeout_seconds: settings.runtime.host_command_timeout_seconds,
        preparation_timeout_seconds: platform.preparation.timeout_seconds,
        guest_boot_timeout_seconds: settings.runtime.guest_boot_timeout_seconds,
        guest_network,
        firmware: plan
            .profile
            .firmware
            .clone()
            .unwrap_or_else(|| "bios".into()),
        input_mode: platform.input_mode.clone(),
        allow_sharing: settings.host.allow_sharing,
        network_mappings: platform.network.mappings.clone(),
        preparation_scripts: plan.preparation_scripts.clone(),
        files: files.to_owned(),
    })
}
