//! Versioned standalone process arguments, independent of the SDK request ABI.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interface {
    SingleV1,
    MultiV1,
}

pub fn validate_flags(flags: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for flag in flags {
        if flag.len() != 1 || !flag.as_bytes()[0].is_ascii_alphabetic() || !seen.insert(flag) {
            return Err(format!("invalid or repeated switch {flag:?}"));
        }
    }
    Ok(())
}

pub fn validate_parameter_name(name: &str) -> Result<()> {
    if name == "output_dir"
        || !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(format!("invalid or reserved parameter name {name:?}"));
    }
    Ok(())
}

/// Encode resolved values. Cardinality comes from the contract, since a JSON
/// array can also be the value of a single structured option.
pub fn argv(
    interface: Interface,
    operation: &str,
    flags: &[String],
    parameters: BTreeMap<&str, (&Value, bool)>,
    output_dir: Option<&str>,
) -> Result<Vec<String>> {
    validate_flags(flags)?;
    let mut args = Vec::new();
    let mut bytes = 0;
    let mut push = |arg: String| {
        bytes += arg.len() + 1 + std::mem::size_of::<usize>();
        if arg.contains('\0') || arg.len() > 65_536 || bytes > 128 * 1024 {
            return Err("standalone argument size or content is invalid".to_owned());
        }
        args.push(arg);
        Ok(())
    };
    if interface == Interface::MultiV1 {
        push(operation.into())?;
    }
    for flag in flags {
        push(format!("-{flag}"))?;
    }
    for (name, (value, many)) in parameters {
        validate_parameter_name(name)?;
        let values = if many {
            value
                .as_array()
                .ok_or("expected an ordered list argument")?
                .as_slice()
        } else {
            std::slice::from_ref(value)
        };
        for value in values {
            if contains_nul(value) {
                return Err(format!("{name}: NUL in argument value"));
            }
            push(format!("--{name}"))?;
            push(match value {
                Value::String(value) => value.clone(),
                _ => serde_json::to_string(value).map_err(|error| error.to_string())?,
            })?;
        }
    }
    if let Some(path) = output_dir {
        push("--output_dir".into())?;
        push(path.into())?;
    }
    Ok(args)
}

fn contains_nul(value: &Value) -> bool {
    match value {
        Value::String(value) => value.contains('\0'),
        Value::Array(values) => values.iter().any(contains_nul),
        Value::Object(values) => values
            .iter()
            .any(|(key, value)| key.contains('\0') || contains_nul(value)),
        _ => false,
    }
}
