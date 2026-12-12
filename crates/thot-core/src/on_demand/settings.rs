use std::path::Path;

use serde_yaml::Value;

use super::{Document, Result, keys, list, map, string, validate_id, validate_label};

const FALLBACKS: &str = "
default_profile: alpine
language: en
runtime:
  host_command_timeout_seconds: 300
  agent_idle_seconds: 120
  guest_boot_timeout_seconds: 180
  transfer_timeout_seconds: 3600
delivery: {max_bytes: 134217728, max_files: 10000}
platform:
  resources: {cpus: 1, memory_mib: 512, disk_gib: 4}
  preparation: {timeout_seconds: 900, packages: [], scripts: []}
  network: {template_install: mirrors, preparation: mirrors, student_tests: allow, mappings: {}}
  student_timeout_seconds: 3600
  input_mode: transfer
  guest_credentials: false
test: {timeout_seconds: 60, retries: 0, stdout_bytes: 16384, stderr_bytes: 16384}
supervisor: {authorization_timeout_seconds: 300, restart_attempts: 5}
host: {max_disk_gib: 128, allow_sharing: false, allow_guest_credentials: false}
";

pub fn resolve_settings(
    defaults: &Document,
    profile: &Document,
    layers: &[&Document],
    platform: &Value,
) -> Result<Document> {
    let mut settings = Document::new(
        serde_yaml::from_str(FALLBACKS).expect("reference defaults"),
        Path::new("<reference defaults>"),
    );
    if !defaults.value["settings"].is_mapping() {
        return Err(format!(
            "{}: required mapping",
            defaults.location("settings")
        ));
    }
    for doc in std::iter::once(defaults)
        .chain(std::iter::once(profile))
        .chain(layers.iter().copied())
    {
        let overlay = doc.select("settings");
        if std::ptr::eq(doc, profile) {
            keys(
                &overlay.value,
                &doc.location("settings"),
                &["platform", "test"],
            )?;
        }
        validate(&overlay.value, "", &overlay).map_err(|error| format!("settings.{error}"))?;
        settings.merge(overlay);
        for key in ["host", "supervisor"] {
            if let Some(value) = doc.value.get(key) {
                validate(value, key, doc)?;
                settings.merge(doc.select(key).under_key(key));
            }
        }
    }
    let entry = layers.last().unwrap().select("platforms").select_index(0);
    for key in ["platform", "test"] {
        if let Some(value) = platform.get(key) {
            validate(value, key, &entry)?;
            settings.merge(entry.select(key).under_key(key));
        }
    }
    validate_profile(profile)?;
    Ok(settings)
}

fn validate_profile(doc: &Document) -> Result<()> {
    let profile = &doc.value;
    one_of(&profile["kind"], &doc.location("kind"), &["kvm-alpine"])?;
    if let Some(firmware) = profile.get("firmware") {
        one_of(firmware, &doc.location("firmware"), &["bios"])?;
    }
    if let Some(packages) = profile.get("template_packages") {
        package_list(packages, &doc.location("template_packages"))?;
    }
    let image = &profile["image"];
    keys(
        image,
        &doc.location("image"),
        &["distribution", "release", "architecture", "url", "sha512"],
    )?;
    one_of(
        &image["distribution"],
        &doc.location("image.distribution"),
        &["Alpine Linux"],
    )?;
    one_of(
        &image["architecture"],
        &doc.location("image.architecture"),
        &["x86_64"],
    )?;
    validate_label(&image["release"], &doc.location("image.release"))?;
    let field = doc.location("image.url");
    let url = string(&image["url"], &field)?;
    if !url.strip_prefix("https://").is_some_and(|rest| {
        rest.split_once('/')
            .is_some_and(|(host, path)| !host.is_empty() && !host.contains('@') && !path.is_empty())
    }) || url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '#' | '?'))
    {
        return Err(format!(
            "{field}: expected an HTTPS image URL without credentials"
        ));
    }
    let field = doc.location("image.sha512");
    let digest = string(&image["sha512"], &field)?;
    if digest.len() != 128
        || !digest
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(format!("{field}: expected a lowercase SHA-512 digest"));
    }
    Ok(())
}

pub fn validate_test_settings(doc: &Document) -> Result<()> {
    validate(&doc.value, "test", &doc.clone().under_key("test"))
}

fn validate(value: &Value, path: &str, doc: &Document) -> Result<()> {
    let children: &[&str] = match path {
        "" => &[
            "default_profile",
            "language",
            "runtime",
            "delivery",
            "platform",
            "test",
        ],
        "runtime" => &[
            "host_command_timeout_seconds",
            "agent_idle_seconds",
            "guest_boot_timeout_seconds",
            "transfer_timeout_seconds",
        ],
        "delivery" => &["max_bytes", "max_files"],
        "platform" => &[
            "resources",
            "preparation",
            "network",
            "student_timeout_seconds",
            "input_mode",
            "guest_credentials",
        ],
        "platform.resources" => &["cpus", "memory_mib", "disk_gib"],
        "platform.preparation" => &["timeout_seconds", "packages", "scripts"],
        "platform.network" => &[
            "template_install",
            "preparation",
            "student_tests",
            "mappings",
            "default",
        ],
        "test" => &["timeout_seconds", "retries", "stdout_bytes", "stderr_bytes"],
        "host" => &[
            "providers",
            "max_cpus",
            "max_memory_mib",
            "max_disk_gib",
            "allow_sharing",
            "allow_guest_credentials",
        ],
        "supervisor" => &["authorization_timeout_seconds", "restart_attempts"],
        _ => return leaf(value, path, &doc.location(path)),
    };
    for (key, value) in map(value, &doc.location(path))? {
        let key = string(key, path)?;
        let child = if path.is_empty() {
            key.to_owned()
        } else {
            format!("{path}.{key}")
        };
        if !children.contains(&key) {
            return Err(format!("{}: unknown field", doc.location(&child)));
        }
        validate(value, &child, doc)?;
    }
    Ok(())
}

fn leaf(value: &Value, path: &str, field: &str) -> Result<()> {
    match path {
        "default_profile" => validate_id(string(value, field)?, field),
        "language" => one_of(value, field, &["en"]),
        "platform.input_mode" => one_of(value, field, &["transfer"]),
        "platform.network.template_install" | "platform.network.preparation" => {
            one_of(value, field, &["mirrors"])
        }
        "platform.network.student_tests" => one_of(value, field, &["allow", "deny"]),
        "platform.network.default" => Err(format!("{field}: network remapping is unsupported")),
        "platform.network.mappings" => empty(map(value, field)?.is_empty(), field),
        "platform.preparation.scripts" => empty(list(value, field)?.is_empty(), field),
        "platform.preparation.packages" => package_list(value, field),
        "platform.guest_credentials" | "host.allow_sharing" | "host.allow_guest_credentials" => {
            empty(value.as_bool() == Some(false), field)
        }
        "host.providers" => {
            if list(value, field)? != [Value::from("kvm-alpine")] {
                return Err(format!("{field}: expected [kvm-alpine]"));
            }
            Ok(())
        }
        _ => {
            let (min, max) = match path {
                "test.retries" => (0, 10),
                "supervisor.restart_attempts" => (0, 20),
                "test.stdout_bytes" | "test.stderr_bytes" => (1, 67_108_864),
                "delivery.max_bytes" => (1, 68_719_476_736),
                "delivery.max_files" => (1, 100_000),
                "platform.resources.cpus"
                | "platform.resources.memory_mib"
                | "platform.resources.disk_gib"
                | "host.max_cpus"
                | "host.max_memory_mib"
                | "host.max_disk_gib" => (1, u32::MAX.into()),
                _ => (1, 86_400),
            };
            if !value
                .as_u64()
                .is_some_and(|number| (min..=max).contains(&number))
            {
                return Err(format!("{field}: expected an integer in {min}..={max}"));
            }
            Ok(())
        }
    }
}

fn one_of(value: &Value, field: &str, choices: &[&str]) -> Result<()> {
    if !choices.contains(&string(value, field)?) {
        return Err(format!(
            "{field}: supported values are {}",
            choices.join(", ")
        ));
    }
    Ok(())
}

fn empty(is_default: bool, field: &str) -> Result<()> {
    if !is_default {
        return Err(format!("{field}: non-default value is unsupported"));
    }
    Ok(())
}

fn package_list(value: &Value, field: &str) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for (index, package) in list(value, field)?.iter().enumerate() {
        let field = format!("{field}[{index}]");
        let package = string(package, &field)?;
        if !package
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            || !package
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'_' | b'.'))
            || !seen.insert(package)
        {
            return Err(format!("{field}: invalid or duplicate package name"));
        }
    }
    Ok(())
}

pub fn validate_effective(settings: &Document, profile: &Document) -> Result<()> {
    let resources = &settings.value["platform"]["resources"];
    let host = &settings.value["host"];
    let physical_memory = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|contents| {
            contents.lines().find_map(|line| {
                line.strip_prefix("MemTotal:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
        })
        .map(|kib| kib / 2048);
    let cpus = std::thread::available_parallelism()
        .ok()
        .map(|count| count.get() as u64);
    for (field, minimum, limit) in [
        ("cpus", 1, host["max_cpus"].as_u64().or(cpus)),
        (
            "memory_mib",
            512,
            host["max_memory_mib"].as_u64().or(physical_memory),
        ),
        ("disk_gib", 4, host["max_disk_gib"].as_u64()),
    ] {
        let value = resources[field].as_u64().expect("resolved resource");
        if value < minimum || limit.is_some_and(|limit| value > limit) {
            let field = settings.location(&format!("platform.resources.{field}"));
            return Err(format!(
                "{field}: value {value} exceeds supported range ({minimum}..={})",
                limit.unwrap_or(u64::MAX)
            ));
        }
    }
    let packages = &settings.value["platform"]["preparation"]["packages"];
    if !packages
        .as_sequence()
        .unwrap()
        .iter()
        .any(|package| package.as_str() == Some("bash"))
        && !profile.value["template_packages"]
            .as_sequence()
            .is_some_and(|packages| {
                packages
                    .iter()
                    .any(|package| package.as_str() == Some("bash"))
            })
    {
        return Err(format!(
            "{}: bash/run requires Bash in the guest",
            settings.location("platform.preparation.packages")
        ));
    }
    Ok(())
}
