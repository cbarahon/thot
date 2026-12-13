//! Windows system and recovery partition inspection helpers for Thot's disk module.
//! Author: Carlos; creation date unknown; last edited 2026-12-13.

use super::{ImageSource, ReadOnlyFish, encrypted, mount_diagnostic};
use serde_json::{Map, Value, json};
use std::{
    num::{NonZeroU32, NonZeroU64},
    time::Instant,
};
use thot_core::native_test::ModuleError;

pub(super) const RECOVERY_TYPE_GUID: &str = "de94bba4-06d1-4d40-a16a-bfd50179d6ac";
const MAX_HIVE_BYTES: u64 = 256 * 1024 * 1024;
/// Windows system info for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(super) fn windows_system_info(
    image: &ImageSource,
    number: NonZeroU32,
    deadline: Instant,
) -> Result<Value, ModuleError> {
    let fish = ReadOnlyFish::open(image.disk(), deadline)?;
    let partition = fish.selected_partition(number)?;
    let device = partition["device"].as_str().expect("selected device");
    let mut observation =
        json!({"schema_version": 1, "image": image.identity(), "partition": partition});
    if encrypted(&partition) {
        observation["status"] = json!("encrypted");
        return Ok(observation);
    }

    let (roots, inspected) = fish.roots_on(device)?;
    let inspector_windows = roots.iter().any(|root| root == device)
        && fish.optional(&["inspect-get-type", device])?.as_deref() == Some("windows");
    observation["inspector_available"] = json!(inspected);
    observation["inspector_windows"] = json!(inspector_windows);
    let recovery_guid = partition["gpt_type_guid"]
        .as_str()
        .is_some_and(|guid| guid.eq_ignore_ascii_case(RECOVERY_TYPE_GUID));
    observation["recovery_type_guid_present"] = json!(recovery_guid);

    let mount = fish.call(&["mount-ro", device, "/"])?;
    if !mount.ok {
        observation["status"] = json!("mount_failed");
        observation["diagnostic"] = json!(mount_diagnostic(&mount.stderr));
        return Ok(observation);
    }

    let mut inspector = Map::new();
    if inspector_windows {
        for (field, command) in [
            ("product_name", "inspect-get-product-name"),
            ("installation_type", "inspect-get-product-variant"),
            ("architecture", "inspect-get-arch"),
            ("system_directory", "inspect-get-windows-systemroot"),
        ] {
            inspector.insert(field.into(), json!(fish.optional(&[command, device])?));
        }
    }
    let inspector_path = inspector.get("system_directory").and_then(Value::as_str);
    let mut markers = Vec::new();
    let mut seen = Vec::new();
    for candidate in inspector_path.into_iter().chain(["/Windows", "/WINNT"]) {
        let Some(directory) = fish.optional(&["case-sensitive-path", candidate])? else {
            continue;
        };
        if !fish.exists("is-dir", &directory)? || seen.contains(&directory) {
            continue;
        }
        seen.push(directory.clone());
        let system = file_path(&fish, &format!("{directory}/System32/config/SYSTEM"))?;
        let software = file_path(&fish, &format!("{directory}/System32/config/SOFTWARE"))?;
        let kernel = file_path(&fish, &format!("{directory}/System32/ntoskrnl.exe"))?;
        markers.push(json!({"system_directory": directory, "system_hive": system, "software_hive": software, "kernel": kernel}));
    }
    let recovery_image = file_path(&fish, "/Recovery/WindowsRE/Winre.wim")?;
    let installed: Vec<_> = markers
        .iter()
        .filter(|row| row["system_hive"].is_string() && row["kernel"].is_string())
        .collect();
    let selected = match installed.as_slice() {
        [one] => Some(*one),
        [] if markers.len() == 1 => markers.first(),
        _ => None,
    };
    let mut registry = Map::new();
    let mut registry_status = "software_hive_absent";
    let mut architecture = inspector
        .get("architecture")
        .and_then(Value::as_str)
        .filter(|value| *value != "unknown")
        .map(str::to_owned);
    if let Some(selected) = selected {
        if let Some(path) = selected["software_hive"].as_str() {
            (registry_status, registry) = current_version(&fish, path)?;
        }
        if architecture.is_none()
            && let Some(path) = selected["kernel"].as_str()
        {
            architecture = fish
                .optional(&["file-architecture", path])?
                .filter(|value| value != "unknown");
        }
    }
    let status = match (installed.len(), inspector_windows, markers.is_empty()) {
        (2.., _, _) => "ambiguous",
        (1, _, _) => "identified",
        (0, true, _) | (0, false, false) => "partial",
        (0, false, true) if recovery_guid || recovery_image.is_some() => "recovery_candidate",
        _ => "no_windows_markers",
    };
    observation["status"] = json!(status);
    observation["system_directory"] =
        json!(selected.and_then(|row| row["system_directory"].as_str()));
    observation["windows_markers"] = json!(markers);
    observation["recovery_image"] = json!(recovery_image);
    observation["architecture"] = json!(architecture);
    observation["inspector"] = json!(inspector);
    observation["registry_status"] = json!(registry_status);
    observation["current_version"] = json!(registry);
    Ok(observation)
}
/// File path for Thot native test module behavior.
///
/// # Parameters
/// - `fish`: Value consumed by this function.
/// - `path`: Value consumed by this function.
fn file_path(fish: &ReadOnlyFish, path: &str) -> Result<Option<String>, ModuleError> {
    let Some(path) = fish.optional(&["case-sensitive-path", path])? else {
        return Ok(None);
    };
    Ok(fish.exists("is-file", &path)?.then_some(path))
}
/// Current version for Thot native test module behavior.
///
/// # Parameters
/// - `fish`: Value consumed by this function.
/// - `path`: Value consumed by this function.
fn current_version(
    fish: &ReadOnlyFish,
    path: &str,
) -> Result<(&'static str, Map<String, Value>), ModuleError> {
    let empty = Map::new();
    let size = fish
        .optional(&["filesize", path])?
        .and_then(|value| value.parse::<u64>().ok());
    if !size.is_some_and(|size| size <= MAX_HIVE_BYTES) {
        return Ok(("software_hive_size_unavailable_or_exceeds_limit", empty));
    }
    if !fish.call(&["hivex-open", path, "write:false"])?.ok {
        return Ok(("software_hive_unreadable", empty));
    }
    let Some(mut node) = handle(fish, &["hivex-root"])? else {
        return Ok(("software_hive_unreadable", empty));
    };
    for key in ["Microsoft", "Windows NT", "CurrentVersion"] {
        let Some(child) = handle(fish, &["hivex-node-get-child", &node, key])? else {
            return Ok(("current_version_unavailable", empty));
        };
        node = child;
    }
    let mut values = Map::new();
    for (field, key) in [
        ("product_name", "ProductName"),
        ("edition_id", "EditionID"),
        ("build", "CurrentBuild"),
        ("build_number", "CurrentBuildNumber"),
        ("display_version", "DisplayVersion"),
    ] {
        if let Some(value) = handle(fish, &["hivex-node-get-value", &node, key])?
            && let Some(text) = fish.optional(&["hivex-value-string", &value])?
            && text.len() <= 1024
        {
            values.insert(field.into(), json!(text));
        }
    }
    fish.required(&["hivex-close"])?;
    Ok((
        if values.is_empty() {
            "current_version_values_unavailable"
        } else {
            "readable"
        },
        values,
    ))
}
/// Handle for Thot native test module behavior.
///
/// # Parameters
/// - `fish`: Value consumed by this function.
/// - `args`: Value consumed by this function.
fn handle(fish: &ReadOnlyFish, args: &[&str]) -> Result<Option<String>, ModuleError> {
    Ok(fish
        .optional(args)?
        .and_then(|value| value.parse::<NonZeroU64>().ok())
        .map(|value| value.to_string()))
}
