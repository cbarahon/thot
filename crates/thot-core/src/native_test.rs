//! Argument and event ABI shared by native test programs and sandbox agents.
use crate::test_binding::{Cardinality, InputKind, ParameterSpec};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    io,
};
use thiserror::Error;

pub const VERSION: u32 = 2;
pub const CAPABILITY_VERSION: u16 = 2;
pub const CAPABILITY: &str = "module.native-args";
pub const MAX_CONTEXT_BYTES: usize = 1024 * 1024;
pub const MAX_ARGUMENT_BYTES: usize = 64 * 1024;
pub const MAX_EVENTS: usize = 4096;
pub type Operation = String;
pub type Parameters = BTreeMap<String, Value>;
pub type OperationSpecs = BTreeMap<String, BTreeMap<String, ParameterSpec>>;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AttemptKey {
    pub run_id: String,
    pub unit_id: String,
    pub platform_id: String,
    pub test_id: String,
    pub repetition: u32,
    pub attempt: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AttemptContext {
    pub schema_version: u32,
    pub key: AttemptKey,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prior_results: Vec<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub artifact_roles: BTreeMap<String, Vec<String>>,
}

impl AttemptContext {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != VERSION {
            return Err("unsupported native attempt context version");
        }
        let key = &self.key;
        for value in [&key.run_id, &key.unit_id, &key.platform_id, &key.test_id] {
            if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
                return Err("invalid native test identity");
            }
        }
        if key.repetition == 0 || key.attempt == 0 {
            return Err("native test repetition and attempt must start at one");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ArgumentError {
    #[error("invalid native arguments: {0}")]
    Invalid(String),
}

/// Encode the operation and named parameters as deterministic argv entries.
pub fn encode_args(
    operation: &str,
    parameters: &Parameters,
    operations: &OperationSpecs,
) -> Result<Vec<OsString>, ArgumentError> {
    let specs = operations
        .get(operation)
        .ok_or_else(|| invalid("unsupported operation"))?;
    check_argument(operation)?;
    let mut args = vec![OsString::from(operation)];
    let mut parameters = parameters.clone();
    for (name, spec) in specs {
        if !parameters.contains_key(name) {
            if let Some(default) = &spec.default {
                validate_value(default, spec)?;
                parameters.insert(name.clone(), default.clone());
            } else if spec.required {
                return Err(invalid(format!("missing required parameter `{name}`")));
            }
        }
    }
    if parameters.keys().any(|name| !specs.contains_key(name)) {
        return Err(invalid("unknown parameter"));
    }
    for (name, value) in &parameters {
        let spec = &specs[name];
        validate_value(value, spec)?;
        let encoded = encode_value(value, spec)?;
        let argument = format!("{name}={encoded}");
        check_argument(&argument)?;
        args.push(OsString::from(argument));
    }
    if args
        .iter()
        .map(|arg| arg.to_string_lossy().len())
        .sum::<usize>()
        > MAX_CONTEXT_BYTES
    {
        return Err(invalid("argument vector exceeds size limit"));
    }
    Ok(args)
}

/// Decode argv entries after the executable using one operation's declared specs.
pub fn decode_args(
    args: &[OsString],
    operations: &OperationSpecs,
) -> Result<(String, Parameters), ArgumentError> {
    let Some(operation_arg) = args.first() else {
        return Err(invalid("operation is missing"));
    };
    let operation = os_to_string(operation_arg)?;
    check_argument(&operation)?;
    if args
        .iter()
        .map(|arg| arg.to_string_lossy().len())
        .sum::<usize>()
        > MAX_CONTEXT_BYTES
    {
        return Err(invalid("argument vector exceeds size limit"));
    }
    let specs = operations
        .get(&operation)
        .ok_or_else(|| invalid("unsupported operation"))?;
    let mut parameters = Parameters::new();
    let mut seen = BTreeSet::new();
    for arg in &args[1..] {
        let argument = os_to_string(arg)?;
        check_argument(&argument)?;
        let (name, value) = argument
            .split_once('=')
            .ok_or_else(|| invalid("parameter argument must be name=value"))?;
        if name.is_empty() || !seen.insert(name.to_owned()) {
            return Err(invalid("empty or duplicate parameter"));
        }
        let spec = specs
            .get(name)
            .ok_or_else(|| invalid(format!("unknown parameter `{name}`")))?;
        let decoded = decode_value(value, spec)?;
        validate_value(&decoded, spec)?;
        parameters.insert(name.to_owned(), decoded);
    }
    for (name, spec) in specs {
        if !parameters.contains_key(name) {
            if let Some(default) = &spec.default {
                validate_value(default, spec)?;
                parameters.insert(name.clone(), default.clone());
            } else if spec.required {
                return Err(invalid(format!("missing required parameter `{name}`")));
            }
        }
    }
    Ok((operation, parameters))
}

fn encode_value(value: &Value, spec: &ParameterSpec) -> Result<String, ArgumentError> {
    if spec.cardinality == Cardinality::Many || matches!(spec.kind, InputKind::Any) {
        return serde_json::to_string(value).map_err(|error| invalid(error.to_string()));
    }
    match spec.kind {
        InputKind::Integer => value
            .as_i64()
            .map(|value| value.to_string())
            .ok_or_else(|| invalid("expected integer")),
        InputKind::Boolean => value
            .as_bool()
            .map(|value| value.to_string())
            .ok_or_else(|| invalid("expected boolean")),
        _ => value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| invalid("expected string")),
    }
}

fn decode_value(value: &str, spec: &ParameterSpec) -> Result<Value, ArgumentError> {
    if spec.cardinality == Cardinality::Many || matches!(spec.kind, InputKind::Any) {
        let value: Value = serde_json::from_str(value)
            .map_err(|error| invalid(format!("invalid JSON parameter: {error}")))?;
        if spec.cardinality == Cardinality::Many && !value.is_array() {
            return Err(invalid("many-valued parameter must be a JSON array"));
        }
        return Ok(value);
    }
    match spec.kind {
        InputKind::Integer => value
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| invalid("invalid integer")),
        InputKind::Boolean => match value {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err(invalid("boolean must be `true` or `false`")),
        },
        _ => Ok(Value::String(value.to_owned())),
    }
}

fn validate_value(value: &Value, spec: &ParameterSpec) -> Result<(), ArgumentError> {
    if spec.cardinality == Cardinality::Many {
        let Some(values) = value.as_array() else {
            return Err(invalid("many-valued parameter must be an array"));
        };
        for value in values {
            validate_scalar(value, spec)?;
        }
    } else {
        validate_scalar(value, spec)?;
    }
    if let Some(max_bytes) = spec.max_bytes {
        let size = value.as_str().map(str::len).or_else(|| {
            value
                .get("size_bytes")
                .and_then(Value::as_u64)
                .and_then(|size| usize::try_from(size).ok())
        });
        if size.is_some_and(|size| size as u64 > max_bytes) {
            return Err(invalid("parameter exceeds byte limit"));
        }
    }
    Ok(())
}

fn validate_scalar(value: &Value, spec: &ParameterSpec) -> Result<(), ArgumentError> {
    let valid = match spec.kind {
        InputKind::Any => true,
        InputKind::Text
        | InputKind::Url
        | InputKind::Account
        | InputKind::File
        | InputKind::Directory
        | InputKind::Query => value.is_string(),
        InputKind::Integer => value.as_i64().is_some(),
        InputKind::Boolean => value.is_boolean(),
    };
    if valid {
        Ok(())
    } else {
        Err(invalid("parameter has the wrong type"))
    }
}

fn check_argument(argument: &str) -> Result<(), ArgumentError> {
    if argument.len() > MAX_ARGUMENT_BYTES || argument.contains('\0') {
        Err(invalid("argument exceeds size limit or contains NUL"))
    } else {
        Ok(())
    }
}

fn os_to_string(value: &OsStr) -> Result<String, ArgumentError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        String::from_utf8(value.as_bytes().to_vec()).map_err(|_| invalid("argument is not UTF-8"))
    }
    #[cfg(not(unix))]
    value
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| invalid("argument is not UTF-8"))
}

fn invalid(message: impl Into<String>) -> ArgumentError {
    ArgumentError::Invalid(message.into())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "category", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModuleError {
    Infrastructure { message: String },
    InvalidRequest { message: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Progress {
        seq: u32,
        stage: String,
    },
    Result {
        schema_version: u32,
        observation: Observation,
    },
    Error {
        schema_version: u32,
        error: ModuleError,
    },
}

pub fn decode_output(output: &str) -> Result<Result<Observation, ModuleError>, &'static str> {
    let mut expected = 1;
    let mut terminal = None;
    for line in output.lines() {
        if terminal.is_some() {
            return Err("native event after terminal result");
        }
        match serde_json::from_str(line).map_err(|_| "invalid native test event")? {
            Event::Progress { seq, stage }
                if seq == expected
                    && seq as usize <= MAX_EVENTS
                    && !stage.is_empty()
                    && stage.len() <= 256
                    && !stage.chars().any(char::is_control) =>
            {
                expected += 1
            }
            Event::Result {
                schema_version: VERSION,
                observation,
            } => terminal = Some(Ok(observation)),
            Event::Error {
                schema_version: VERSION,
                error,
            } => terminal = Some(Err(error)),
            _ => return Err("invalid native event sequence or version"),
        }
    }
    terminal.ok_or("missing native terminal result")
}

pub fn decode_context(bytes: &[u8]) -> io::Result<AttemptContext> {
    if bytes.len() > MAX_CONTEXT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "attempt context exceeds size limit",
        ));
    }
    let context: AttemptContext = serde_json::from_slice(bytes)?;
    context
        .validate()
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidData, message))?;
    Ok(context)
}

pub fn encode_context(context: &AttemptContext) -> io::Result<Vec<u8>> {
    context
        .validate()
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
    let bytes = serde_json::to_vec(context)?;
    if bytes.len() > MAX_CONTEXT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "attempt context exceeds size limit",
        ));
    }
    Ok(bytes)
}
