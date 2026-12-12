//! Shared declarations for resolving project test parameters against a student context.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    Any,
    Text,
    Url,
    Account,
    File,
    Directory,
    Query,
    Integer,
    Boolean,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cardinality {
    One,
    Many,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterSpec {
    pub kind: InputKind,
    #[serde(default = "default_one")]
    pub cardinality: Cardinality,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
}

fn default_one() -> Cardinality {
    Cardinality::One
}

#[derive(Debug, Clone, PartialEq)]
pub enum Binding {
    Literal(Value),
    StudentQuery { expression: String },
    PriorResult(ResultBinding),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResultBinding {
    pub test: String,
    pub field: String,
    #[serde(flatten)]
    pub extractor: ResultExtractor,
    pub on_missing: MissingResultPolicy,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "extractor", rename_all = "snake_case")]
pub enum ResultExtractor {
    Direct,
    JsonPath { jsonpath: String },
    Regex { regex: String, group: usize },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingResultPolicy {
    #[default]
    Review,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoundValue {
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoundTest {
    pub test_id: String,
    pub operation: String,
    pub parameters: std::collections::BTreeMap<String, BoundValue>,
}
