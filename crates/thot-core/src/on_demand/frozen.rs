//! The plan of a run, as it is saved and read again.
//!
//! The planner writes these types and the engine reads them. The saved document also has
//! the rules, the origins and a copy of the project, which are not needed to execute it.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Result;
use crate::sandbox_contracts::{
    planning::{Operation, Platform},
    provider::{FrozenPreparationScript, GuestNetwork, ResolvedImage},
};

/// Operations with which the engine moves the submissions.
pub const ACQUIRE: &str = "delivery/acquire";
pub const TRANSFER: &str = "delivery/transfer";
pub const RELEASE: &str = "delivery/release";

/// What a run executes, for whom and where.
#[derive(Debug, Clone, Deserialize)]
pub struct FrozenPlan {
    pub project_id: String,
    pub group: String,
    /// Students chosen for this run. Empty means the whole class.
    #[serde(default)]
    pub selection: Vec<String>,
    pub platform_id: String,
    pub platform: Platform,
    pub profile: PlatformProfile,
    pub settings: RunSettings,
    /// Absent in plans that decided it only from the settings.
    #[serde(default)]
    pub guest_network: Option<GuestNetwork>,
    /// Absent until the image is chosen.
    #[serde(default)]
    pub image: Option<ResolvedImage>,
    /// Packages that Thot adds for its own tests.
    #[serde(default)]
    pub test_packages: Vec<String>,
    #[serde(default)]
    pub preparation_scripts: Vec<FrozenPreparationScript>,
    pub operations: BTreeMap<String, Operation>,
    pub risks: Vec<String>,
    #[serde(default)]
    pub sources: BTreeMap<String, Source>,
    pub students: Vec<Student>,
    #[serde(default)]
    pub deliveries: BTreeMap<String, Delivery>,
    /// Tests in the order in which they are executed.
    pub nodes: Vec<Node>,
}

/// Part of the platform profile that a run needs.
#[derive(Debug, Clone, Deserialize)]
pub struct PlatformProfile {
    pub kind: String,
    #[serde(default)]
    pub firmware: Option<String>,
    #[serde(default)]
    pub template_packages: Vec<String>,
    #[serde(default)]
    pub image: ProfileImage,
}

/// Image written in the platform profile, for plans without a chosen one.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ProfileImage {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha512: Option<String>,
    #[serde(default)]
    pub release: Option<String>,
}

/// Settings of the whole run.
#[derive(Debug, Clone, Deserialize)]
pub struct RunSettings {
    pub runtime: RuntimeSettings,
    pub delivery: DeliverySettings,
    pub platform: PlatformSettings,
    #[serde(default)]
    pub host: HostSettings,
    #[serde(default)]
    pub supervisor: SupervisorSettings,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuntimeSettings {
    pub host_command_timeout_seconds: u32,
    pub guest_boot_timeout_seconds: u32,
    pub transfer_timeout_seconds: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeliverySettings {
    pub max_bytes: u64,
    pub max_files: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlatformSettings {
    #[serde(default = "transfer_mode")]
    pub input_mode: String,
    pub resources: ResourceSettings,
    pub preparation: PreparationSettings,
    #[serde(default)]
    pub network: NetworkSettings,
}
fn transfer_mode() -> String {
    "transfer".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResourceSettings {
    pub cpus: u32,
    pub memory_mib: u32,
    pub disk_gib: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PreparationSettings {
    pub timeout_seconds: u32,
    #[serde(default)]
    pub packages: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NetworkSettings {
    #[serde(default)]
    pub student_tests: Option<String>,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub mappings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct HostSettings {
    #[serde(default)]
    pub allow_sharing: bool,
    #[serde(default)]
    pub allow_internet: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SupervisorSettings {
    #[serde(default)]
    pub restart_attempts: Option<u32>,
}

/// Where the submissions come from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    /// Local original tree confined to the selected instance.
    Local { path: String },
    /// Drive folder selected by its canonical HTTPS URL.
    #[serde(alias = "gdrive")]
    Drive { folder_url: String },
}

/// A submission that the assessment expects from every student.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub kind: DeliveryKind,
    pub required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryKind {
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Student {
    pub student_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, String>,
    pub assignments: BTreeMap<String, Assignment>,
    /// The student has results in the run but is not in the project any more.
    #[serde(default, skip_serializing_if = "is_false")]
    pub left_project: bool,
}
fn is_false(value: &bool) -> bool {
    !value
}

/// The file or folder of one student for one delivery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_directory: Option<String>,
    pub locator: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One test of the workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Parts of the output that the student file shows. Older runs have other names for stdout.
    #[serde(
        default,
        alias = "filter_grep",
        skip_serializing_if = "Option::is_none"
    )]
    pub stdout_grep: Option<String>,
    #[serde(
        default,
        alias = "filter_jsonpath",
        skip_serializing_if = "Option::is_none"
    )]
    pub stdout_jsonpath: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr_grep: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr_jsonpath: Option<String>,
    pub operation: String,
    pub parameters: BTreeMap<String, Binding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
    pub requires: Vec<Requirement>,
    pub settings: TestSettings,
    #[serde(default)]
    pub origins: BTreeMap<String, PathBuf>,
}

/// Limits of one test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestSettings {
    pub timeout_seconds: u64,
    pub retries: u32,
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
    /// Longest text of each output in the student file. Older runs do not have these limits.
    #[serde(default = "default_shown_bytes")]
    pub stdout_max_bytes: usize,
    #[serde(default = "default_shown_bytes")]
    pub stderr_max_bytes: usize,
}

fn default_shown_bytes() -> usize {
    1024
}

/// Where the value of a parameter comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Binding {
    DeliveryId(String),
    FileDelivery(String),
    DirectoryDelivery(String),
    Text(Vec<String>),
    Integer(i64),
    Boolean(bool),
    Scalar(Value),
    Json(Value),
    List(Vec<Value>),
    FromResult(ResultSelector),
    StudentProperty(String),
}

/// Values taken from the result of an earlier test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultSelector {
    pub test: String,
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jsonpath: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u32>,
}

/// What must have succeeded before a test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Requirement {
    Test(String),
    Delivery(String),
}

/// A saved plan with the document from which it was read.
///
/// The digest identifies the whole document, which has more than the engine reads. The plan
/// is reached with `saved.plan`.
#[derive(Debug, Clone)]
pub struct SavedPlan {
    document: Value,
    pub plan: Arc<FrozenPlan>,
}

impl SavedPlan {
    /// Read the plan of a document, without checking its digest.
    pub fn new(document: Value) -> Result<Self> {
        let plan = Arc::new(FrozenPlan::read(&document["plan"])?);
        Ok(Self { document, plan })
    }

    /// The document as it was saved, with `digest` and `plan`.
    pub fn document(&self) -> &Value {
        &self.document
    }

    /// Digest written in the document. Empty when there is none.
    pub fn digest(&self) -> &str {
        self.document["digest"].as_str().unwrap_or_default()
    }
}

impl FrozenPlan {
    /// Read the plan inside a saved document.
    ///
    /// # Parameters
    /// - `plan`: content of the `plan` field.
    pub fn read(plan: &Value) -> Result<Self> {
        Self::deserialize(plan).map_err(|error| format!("the saved plan is not valid: {error}"))
    }

    /// Contract of the operation that a test uses.
    pub fn operation(&self, node: &Node) -> Result<&Operation> {
        self.operations.get(&node.operation).ok_or_else(|| {
            format!(
                "test {}: the plan does not describe the operation {}",
                node.id, node.operation
            )
        })
    }

    pub fn node(&self, test: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == test)
    }
}

impl Node {
    /// Delivery that the test downloads, copies or releases.
    pub fn delivery(&self) -> Option<&str> {
        match self.parameters.get("delivery") {
            Some(Binding::DeliveryId(delivery)) => Some(delivery),
            _ => None,
        }
    }

    /// Deliveries whose file or folder the test receives.
    pub fn used_deliveries(&self) -> impl Iterator<Item = &str> {
        self.parameters
            .values()
            .filter_map(|binding| match binding {
                Binding::FileDelivery(delivery) | Binding::DirectoryDelivery(delivery) => {
                    Some(delivery.as_str())
                }
                _ => None,
            })
    }

    /// Earlier tests whose values the test receives with `from_result`.
    pub fn value_sources(&self) -> impl Iterator<Item = &str> {
        self.parameters
            .values()
            .filter_map(|binding| match binding {
                Binding::FromResult(selector) => Some(selector.test.as_str()),
                _ => None,
            })
    }

    /// Earlier tests named in `requires`. A delivery means its download.
    ///
    /// # Parameters
    /// - `nodes`: tests of the plan.
    pub fn required_tests<'a>(&'a self, nodes: &'a [Node]) -> impl Iterator<Item = &'a str> {
        self.requires
            .iter()
            .filter_map(move |requirement| match requirement {
                Requirement::Test(test) => Some(test.as_str()),
                Requirement::Delivery(delivery) => nodes
                    .iter()
                    .find(|node| node.operation == ACQUIRE && node.delivery() == Some(delivery))
                    .map(|node| node.id.as_str()),
            })
    }

    /// Every earlier test that can prevent this one from running.
    pub fn sources<'a>(&'a self, nodes: &'a [Node]) -> impl Iterator<Item = &'a str> {
        self.required_tests(nodes).chain(self.value_sources())
    }
}
