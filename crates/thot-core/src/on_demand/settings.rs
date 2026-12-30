//! Purpose: Resolve and validate layered v1 Thot settings and platform capabilities.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-14.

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
  resources: {cpus: 1, memory_mib: 512, disk_gib: 8}
  preparation: {timeout_seconds: 900, packages: [], scripts: []}
  network: {template_install: mirrors, preparation: mirrors, student_tests: allow, mappings: {}}
  input_mode: transfer
  guest_credentials: false
test: {timeout_seconds: 60, retries: 0, stdout_bytes: 16384, stderr_bytes: 16384, stdout_max_bytes: 1024, stderr_max_bytes: 1024}
supervisor: {authorization_timeout_seconds: 300, restart_attempts: 5}
host: {providers: [kvm-alpine], max_disk_gib: 128, allow_sharing: false, allow_guest_credentials: false, allow_internet: true}
";

/// Limits of the tests, valid in the shared settings and in each test.
pub const TEST_SETTINGS: [&str; 6] = [
    "timeout_seconds",
    "retries",
    "stdout_bytes",
    "stderr_bytes",
    "stdout_max_bytes",
    "stderr_max_bytes",
];

/// Platforms that can be used, as the configuration names them.
const PLATFORMS: [&str; 3] = ["kvm-alpine", "kvm-debian", "local"];

/// Merge reference defaults, installed configuration, user project layers, and platform overrides.
///
/// # Parameters
/// - `defaults`: release-managed default settings.
/// - `profile`: installed platform profile.
/// - `layers`: ordered system, account, project, instance, and assessment documents.
/// - `platform`: selected platform entry supplying platform and test overrides.
///
/// Root `host` capabilities come only from the system layer. Supervisor preferences
/// may come from system or account layers and cannot be granted by project files.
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
        forget_replaced_image(&mut settings, &overlay.value["platform"]);
        settings.merge(overlay);
    }
    // Host capabilities are operator-owned; supervisor preferences may also be user-owned.
    for (index, doc) in layers.iter().enumerate() {
        if index == 0
            && let Some(value) = doc.value.get("host")
        {
            validate(value, "host", doc)?;
            settings.merge(doc.select("host").under_key("host"));
        }
        if index < 2
            && let Some(value) = doc.value.get("supervisor")
        {
            validate(value, "supervisor", doc)?;
            settings.merge(doc.select("supervisor").under_key("supervisor"));
        }
    }
    let entry = layers.last().unwrap().select("platforms").select_index(0);
    for key in ["platform", "test"] {
        if let Some(value) = platform.get(key) {
            validate(value, key, &entry)?;
            if key == "platform" {
                forget_replaced_image(&mut settings, value);
            }
            settings.merge(entry.select(key).under_key(key));
        }
    }
    validate_profile(profile)?;
    Ok(settings)
}

/// Remove the digest of an image that a more specific layer replaces with another address.
///
/// # Parameters
/// - `settings`: settings merged so far.
/// - `platform`: platform settings of the next layer.
fn forget_replaced_image(settings: &mut Document, platform: &Value) {
    if platform.get("image_url").is_some()
        && let Some(merged) = settings.value["platform"].as_mapping_mut()
    {
        merged.remove("image_sha512");
        settings.origins.remove("platform.image_sha512");
    }
}

/// Refuse the total time limit per student, which earlier versions accepted.
///
/// # Parameters
/// - `doc`: a settings layer or the assessment, with the file each value came from.
pub(super) fn reject_removed_student_timeout(doc: &Document) -> Result<()> {
    let platform = &doc.value["platforms"][0];
    for (value, path) in [
        (&doc.value["settings"]["platform"], "settings.platform"),
        (platform, "platforms[0]"),
        (&platform["platform"], "platforms[0].platform"),
    ] {
        if value.get("student_timeout_seconds").is_some() {
            return Err(format!(
                "{}: this setting was removed because it could cut a test short; delete this line. Each test keeps its own timeout_seconds",
                doc.location(&format!("{path}.student_timeout_seconds"))
            ));
        }
    }
    Ok(())
}

/// Validate the closed schema and image identity for an installed platform profile.
///
/// # Parameters
/// - `doc`: loaded profile with source origins for diagnostics.
fn validate_profile(doc: &Document) -> Result<()> {
    let profile = &doc.value;
    let kind = string(&profile["kind"], &doc.location("kind"))?;
    one_of(&profile["kind"], &doc.location("kind"), &PLATFORMS)?;
    if kind == "local" {
        for key in ["image", "firmware", "template_packages"] {
            if profile.get(key).is_some() {
                return Err(format!(
                    "{}: the local platform uses this computer as it is; delete this setting",
                    doc.location(key)
                ));
            }
        }
        return Ok(());
    }
    if let Some(firmware) = profile.get("firmware") {
        let firmware_choices: &[&str] = if kind == "kvm-debian" {
            &["bios", "uefi"]
        } else {
            &["bios"]
        };
        one_of(firmware, &doc.location("firmware"), firmware_choices)?;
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
    let distribution = if kind == "kvm-alpine" {
        "Alpine Linux"
    } else {
        "Debian GNU/Linux"
    };
    one_of(
        &image["distribution"],
        &doc.location("image.distribution"),
        &[distribution],
    )?;
    one_of(
        &image["architecture"],
        &doc.location("image.architecture"),
        &["x86_64"],
    )?;
    let Some(url) = image.get("url") else {
        // Without an address the latest official image is used, so these would be ignored.
        for key in ["release", "sha512"] {
            if image.get(key).is_some() {
                return Err(format!(
                    "{}: this describes the image at image.url; add the address or delete this line to use the latest official image",
                    doc.location(&format!("image.{key}"))
                ));
            }
        }
        return Ok(());
    };
    let field = doc.location("image.url");
    validate_image_url(string(url, &field)?).map_err(|error| format!("{field}: {error}"))?;
    if let Some(release) = image.get("release") {
        validate_label(release, &doc.location("image.release"))?;
    }
    if let Some(digest) = image.get("sha512") {
        let field = doc.location("image.sha512");
        validate_sha512(string(digest, &field)?).map_err(|error| format!("{field}: {error}"))?;
    }
    Ok(())
}

/// Check the address of a disk image.
pub fn validate_image_url(url: &str) -> Result<()> {
    if !url.strip_prefix("https://").is_some_and(|rest| {
        rest.split_once('/')
            .is_some_and(|(host, path)| !host.is_empty() && !host.contains('@') && !path.is_empty())
    }) || url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '#' | '?'))
    {
        return Err("expected an HTTPS image URL without credentials".into());
    }
    Ok(())
}

/// Check the text of a SHA-512 digest.
pub fn validate_sha512(digest: &str) -> Result<()> {
    if digest.len() != 128
        || !digest
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("expected a lowercase SHA-512 digest".into());
    }
    Ok(())
}

/// Validate one test-settings mapping against the shared test limits.
///
/// # Parameters
/// - `doc`: settings document whose root is the test settings mapping.
pub fn validate_test_settings(doc: &Document) -> Result<()> {
    validate(&doc.value, "test", &doc.clone().under_key("test"))
}

/// Validate keys and leaf values recursively under one configuration path.
///
/// # Parameters
/// - `value`: YAML mapping or scalar to validate.
/// - `path`: dotted schema path used to select allowed children.
/// - `doc`: source document used for locations in diagnostics.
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
            "image_url",
            "image_sha512",
            "resources",
            "preparation",
            "network",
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
        "test" => &TEST_SETTINGS,
        "host" => &[
            "providers",
            "max_cpus",
            "max_memory_mib",
            "max_disk_gib",
            "allow_sharing",
            "allow_guest_credentials",
            "allow_internet",
        ],
        "supervisor" => &["authorization_timeout_seconds", "restart_attempts"],
        _ => return leaf(value, path, &doc.location(path), doc),
    };
    if path == "platform" && value.get("image_sha512").is_some() && value.get("image_url").is_none()
    {
        return Err(format!(
            "{}: a digest needs the address of its image; add image_url next to it",
            doc.location("platform.image_sha512")
        ));
    }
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

/// Validate a scalar or list leaf using its path-specific schema rule.
///
/// # Parameters
/// - `value`: YAML value to validate.
/// - `path`: dotted schema path of the value.
/// - `field`: source location for diagnostics.
/// - `doc`: source document used by nested list fields.
fn leaf(value: &Value, path: &str, field: &str, doc: &Document) -> Result<()> {
    match path {
        "default_profile" => validate_id(string(value, field)?, field),
        "language" => one_of(value, field, &["en"]),
        "platform.image_url" => {
            validate_image_url(string(value, field)?).map_err(|error| format!("{field}: {error}"))
        }
        "platform.image_sha512" => {
            validate_sha512(string(value, field)?).map_err(|error| format!("{field}: {error}"))
        }
        "platform.input_mode" => one_of(value, field, &["transfer", "share"]),
        "platform.network.template_install" | "platform.network.preparation" => {
            one_of(value, field, &["mirrors", "allow", "deny"])
        }
        "platform.network.student_tests" => one_of(value, field, &["allow", "deny", "internet"]),
        "platform.network.default" => validate_id(string(value, field)?, field),
        "platform.network.mappings" => {
            for (logical, destination) in map(value, field)? {
                validate_label(logical, field)?;
                validate_id(string(destination, field)?, field)?;
            }
            Ok(())
        }
        "platform.preparation.scripts" => validate_scripts(value, field, doc),
        "platform.preparation.packages" => package_list(value, field),
        "platform.guest_credentials" | "host.allow_guest_credentials" | "host.allow_internet" => {
            value
                .as_bool()
                .map(|_| ())
                .ok_or_else(|| format!("{field}: expected a Boolean"))
        }
        "host.allow_sharing" => value
            .as_bool()
            .map(|_| ())
            .ok_or_else(|| format!("{field}: expected a Boolean")),
        "host.providers" => validate_providers(value, field),
        _ => {
            let (min, max) = match path {
                "test.retries" => (0, 10),
                "supervisor.restart_attempts" => (0, 20),
                "test.stdout_bytes" | "test.stderr_bytes" => (1, 67_108_864),
                "test.stdout_max_bytes" | "test.stderr_max_bytes" => (1, 1_048_576),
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

/// Validate the configured provider allowlist without enabling providers implicitly.
///
/// # Parameters
/// - `value`: YAML sequence of provider IDs from system configuration.
/// - `field`: source location used in diagnostics.
fn validate_providers(value: &Value, field: &str) -> Result<()> {
    let providers = list(value, field)?;
    if providers.is_empty() {
        return Err(format!(
            "{field}: expected at least one configured provider"
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for provider in providers {
        let provider = string(provider, field)?;
        one_of(&Value::from(provider), field, &PLATFORMS)?;
        if !seen.insert(provider) {
            return Err(format!("{field}: duplicate provider {provider}"));
        }
    }
    Ok(())
}

/// Validate preparation script declarations and their optional content pins.
///
/// # Parameters
/// - `value`: YAML sequence of script declarations.
/// - `field`: source location used in diagnostics.
/// - `doc`: document carrying source origins for each declaration.
fn validate_scripts(value: &Value, field: &str, doc: &Document) -> Result<()> {
    for (index, script) in list(value, field)?.iter().enumerate() {
        let location = format!("{field}[{index}]");
        keys(
            script,
            &doc.location(&location),
            &["path", "sha256", "timeout_seconds"],
        )?;
        let path = string(&script["path"], &doc.location(&format!("{location}.path")))?;
        let relative = Path::new(path);
        if path.is_empty()
            || relative.is_absolute()
            || relative.components().any(|part| {
                matches!(
                    part,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(format!(
                "{}: expected a confined relative script path",
                doc.location(&format!("{location}.path"))
            ));
        }
        if let Some(digest) = script.get("sha256") {
            let digest = string(digest, &doc.location(&format!("{location}.sha256")))?;
            if digest.len() != 64
                || !digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            {
                return Err(format!(
                    "{}: expected a lowercase SHA-256 digest",
                    doc.location(&format!("{location}.sha256"))
                ));
            }
        }
        if let Some(timeout) = script.get("timeout_seconds")
            && !timeout
                .as_u64()
                .is_some_and(|seconds| (1..=86_400).contains(&seconds))
        {
            return Err(format!(
                "{}: expected an integer in 1..=86400",
                doc.location(&format!("{location}.timeout_seconds"))
            ));
        }
    }
    Ok(())
}

/// Require a string value to match one of the supported literals.
///
/// # Parameters
/// - `value`: YAML scalar being checked.
/// - `field`: field location for diagnostics.
/// - `choices`: accepted string values.
fn one_of(value: &Value, field: &str, choices: &[&str]) -> Result<()> {
    if !choices.contains(&string(value, field)?) {
        return Err(format!(
            "{field}: supported values are {}",
            choices.join(", ")
        ));
    }
    Ok(())
}

/// Validate unique package names accepted by the selected provider's package manager.
///
/// # Parameters
/// - `value`: YAML sequence of package names.
/// - `field`: source location for diagnostics.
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

/// Reject a profile or resource request that the configured host cannot serve.
///
/// # Parameters
/// - `settings`: fully merged effective settings document.
/// - `profile`: selected installed platform profile.
pub fn validate_effective(settings: &Document, profile: &Document) -> Result<()> {
    let resources = &settings.value["platform"]["resources"];
    let host = &settings.value["host"];
    let kind = profile.value["kind"]
        .as_str()
        .ok_or("profile kind missing")?;
    let configured = host["providers"].as_sequence().is_some_and(|providers| {
        providers
            .iter()
            .any(|provider| provider.as_str() == Some(kind))
    });
    if !configured {
        return Err(format!(
            "{}: provider {kind} is not enabled by host.providers; add it to the list in /etc/thot/system.yaml",
            settings.location("host.providers")
        ));
    }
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
        (
            "disk_gib",
            if kind == "local" { 1 } else { 4 },
            host["max_disk_gib"].as_u64(),
        ),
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
    if settings.value["platform"]["input_mode"].as_str() == Some("share")
        && settings.value["host"]["allow_sharing"].as_bool() != Some(true)
    {
        return Err(format!(
            "{}: read-only sharing requires host.allow_sharing: true",
            settings.location("host.allow_sharing")
        ));
    }
    if settings.value["platform"]["network"]["student_tests"].as_str() == Some("internet")
        && settings.value["host"]["allow_internet"].as_bool() != Some(true)
    {
        return Err(format!(
            "{}: Internet access requires host.allow_internet: true",
            settings.location("host.allow_internet")
        ));
    }
    if kind == "local" {
        validate_local(settings)?;
    }
    let disk_limit = host["max_disk_gib"].as_u64().unwrap_or(128);
    let requested_disk = resources["disk_gib"]
        .as_u64()
        .expect("resolved disk resource");
    if requested_disk > disk_limit {
        return Err(format!(
            "{}: value {requested_disk} exceeds host disk ceiling {disk_limit}",
            settings.location("platform.resources.disk_gib")
        ));
    }
    Ok(())
}

/// Refuse the settings that the local platform could not respect, instead of ignoring them.
fn validate_local(settings: &Document) -> Result<()> {
    let platform = &settings.value["platform"];
    let network = &platform["network"];
    let named = network["default"]
        .as_str()
        .is_some_and(|name| name != "disconnected");
    let scripts = platform["preparation"]["scripts"]
        .as_sequence()
        .is_some_and(|scripts| !scripts.is_empty());
    let mapped = network["mappings"]
        .as_mapping()
        .is_some_and(|mappings| !mappings.is_empty());
    let shared = platform["input_mode"].as_str() == Some("share");
    let deny = network["student_tests"].as_str() == Some("deny");
    let no_internet = settings.value["host"]["allow_internet"].as_bool() == Some(false);
    for (found, field, reason) in [
        (
            platform.get("image_url").is_some(),
            "platform.image_url",
            "it uses this computer instead of an image",
        ),
        (
            scripts,
            "platform.preparation.scripts",
            "preparation scripts need administrator permission; install what they do by hand",
        ),
        (
            shared,
            "platform.input_mode",
            "the submissions are always copied; use transfer",
        ),
        (
            deny,
            "platform.network.student_tests",
            "the tests use the network of this computer and Thot cannot block it; use allow, or a KVM platform",
        ),
        (
            no_internet,
            "host.allow_internet",
            "the tests use the network of this computer and Thot cannot block it; use a KVM platform",
        ),
        (
            named,
            "platform.network.default",
            "the tests use the network of this computer; delete this line, or use a KVM platform",
        ),
        (
            mapped,
            "platform.network.mappings",
            "the tests use the network of this computer; delete this line, or use a KVM platform",
        ),
    ] {
        if found {
            return Err(format!(
                "{}: not available on the local platform: {reason}",
                settings.location(field)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Create a compact installed profile for one provider kind.
    ///
    /// # Parameters
    /// - `kind`: provider profile ID.
    /// - `distribution`: expected image distribution label.
    /// - `firmware`: profile firmware mode.
    fn profile(kind: &str, distribution: &str, firmware: &str) -> Document {
        Document::new(
            serde_yaml::from_str(&format!(
                "kind: {kind}\nfirmware: {firmware}\nimage:\n  distribution: '{distribution}'\n  release: '13-test'\n  architecture: x86_64\n  url: https://example.invalid/image.qcow2\n  sha512: {}\n",
                "a".repeat(128)
            )).unwrap(),
            Path::new("profile.yaml"),
        )
    }

    fn effective(kind: &str, yaml: &str) -> Result<()> {
        let profile = Document::new(
            serde_yaml::from_str(&format!("kind: {kind}")).unwrap(),
            Path::new("local.yaml"),
        );
        validate_profile(&profile)?;
        let mut settings = Document::new(
            serde_yaml::from_str(FALLBACKS).unwrap(),
            Path::new("<reference defaults>"),
        );
        settings.merge(Document::new(
            serde_yaml::from_str("host: {providers: [local]}").unwrap(),
            Path::new("thot.yaml"),
        ));
        settings.merge(Document::new(
            serde_yaml::from_str(yaml).unwrap(),
            Path::new("project.yaml"),
        ));
        validate_effective(&settings, &profile)
    }

    #[test]
    fn local_platform_has_no_image_and_must_be_enabled() {
        assert_eq!(
            effective("local", "platform: {resources: {disk_gib: 1}}"),
            Ok(())
        );
        let error = effective("local", "host: {providers: [kvm-alpine]}").unwrap_err();
        assert!(error.contains("local is not enabled"), "{error}");
        for key in ["image: {}", "firmware: bios", "template_packages: []"] {
            let profile = Document::new(
                serde_yaml::from_str(&format!("kind: local\n{key}")).unwrap(),
                Path::new("local.yaml"),
            );
            assert!(validate_profile(&profile).is_err(), "{key}");
        }
    }

    #[test]
    fn local_platform_refuses_what_it_could_not_respect() {
        for setting in [
            "platform: {image_url: 'https://example.invalid/a.qcow2'}",
            "platform: {preparation: {scripts: [{path: definition/a.sh}]}}",
            "platform: {input_mode: share}\nhost: {allow_sharing: true}",
            "platform: {network: {student_tests: deny}}",
            "platform: {network: {default: lab}}",
            "platform: {network: {mappings: {a: b}}}",
            "host: {allow_internet: false}",
        ] {
            let error = effective("local", setting).unwrap_err();
            assert!(
                error.contains("not available on the local platform"),
                "{error}"
            );
        }
    }

    /// Keep reference disk capacity at the platform default, independent of delivery limits.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn default_platform_disk_capacity_is_eight_gib() {
        let defaults: Value = serde_yaml::from_str(FALLBACKS).unwrap();
        assert_eq!(defaults["platform"]["resources"]["disk_gib"], 8);
        assert_eq!(defaults["delivery"]["max_bytes"], 134217728);
        assert_eq!(defaults["host"]["allow_internet"], true);
    }

    #[test]
    fn internet_policy_is_validated_and_host_veto_is_system_owned() {
        let profile = profile("kvm-alpine", "Alpine Linux", "bios");
        let defaults = Document::new(
            serde_yaml::from_str("settings: {}\n").unwrap(),
            Path::new("defaults.yaml"),
        );
        let system = Document::new(
            serde_yaml::from_str("host: {providers: [kvm-alpine], allow_internet: false}\n")
                .unwrap(),
            Path::new("system.yaml"),
        );
        let project = Document::new(
            serde_yaml::from_str("settings: {platform: {network: {student_tests: internet}}}\nhost: {allow_internet: true}\n").unwrap(),
            Path::new("project.yaml"),
        );
        let assessment = Document::new(
            serde_yaml::from_str("settings: {platform: {network: {student_tests: deny}}}\n")
                .unwrap(),
            Path::new("assessment.yaml"),
        );
        let settings = resolve_settings(
            &defaults,
            &profile,
            &[&system, &project, &assessment],
            &Value::Mapping(serde_yaml::Mapping::new()),
        )
        .unwrap();
        assert_eq!(settings.value["host"]["allow_internet"], false);
        assert_eq!(
            settings.value["platform"]["network"]["student_tests"],
            "deny"
        );
        assert!(validate_effective(&settings, &profile).is_ok());

        let requested = Document::new(serde_yaml::from_str("platform: {resources: {cpus: 1, memory_mib: 512, disk_gib: 8}, network: {student_tests: internet}}\nhost: {providers: [kvm-alpine], allow_internet: false}\n").unwrap(), Path::new("system.yaml"));
        assert!(
            validate_effective(&requested, &profile)
                .unwrap_err()
                .contains("host.allow_internet")
        );

        for invalid in ["interent", "Internet", "true"] {
            let value: Value = if invalid == "true" {
                Value::Bool(true)
            } else {
                Value::String(invalid.into())
            };
            assert!(
                leaf(
                    &value,
                    "platform.network.student_tests",
                    "assessment.yaml",
                    &requested
                )
                .is_err()
            );
        }
        let invalid_host = Document::new(
            serde_yaml::from_str("host: {allow_internet: yes}\n").unwrap(),
            Path::new("system.yaml"),
        );
        assert!(validate(&invalid_host.value["host"], "host", &invalid_host).is_err());
        let invalid_preparation: Value = serde_yaml::from_str("internet").unwrap();
        assert!(
            leaf(
                &invalid_preparation,
                "platform.network.preparation",
                "assessment.yaml",
                &requested
            )
            .is_err()
        );
    }

    #[test]
    /// Admit a Debian EFI profile only when its kind and image identity agree.
    fn debian_profile_accepts_uefi_and_rejects_mismatched_distribution() {
        let valid = profile("kvm-debian", "Debian GNU/Linux", "uefi");
        assert!(validate_profile(&valid).is_ok());
        let invalid = profile("kvm-debian", "Alpine Linux", "uefi");
        assert!(
            validate_profile(&invalid)
                .unwrap_err()
                .contains("Debian GNU/Linux")
        );
    }

    #[test]
    /// Require explicit operator enablement and sharing permission for the Debian share profile.
    fn effective_debian_settings_require_provider_and_share_authorization() {
        let profile = profile("kvm-debian", "Debian GNU/Linux", "bios");
        let settings = Document::new(serde_yaml::from_str(
            "platform:\n  resources: {cpus: 2, memory_mib: 4096, disk_gib: 80}\n  input_mode: share\n  network: {student_tests: deny}\nhost:\n  providers: [kvm-debian]\n  max_cpus: 4\n  max_memory_mib: 8192\n  max_disk_gib: 128\n  allow_sharing: true\n"
        ).unwrap(), Path::new("system.yaml"));
        assert!(validate_effective(&settings, &profile).is_ok());

        let denied_share = Document::new(serde_yaml::from_str(
            "platform:\n  resources: {cpus: 2, memory_mib: 4096, disk_gib: 80}\n  input_mode: share\nhost:\n  providers: [kvm-debian]\n  max_cpus: 4\n  max_memory_mib: 8192\n  max_disk_gib: 128\n  allow_sharing: false\n"
        ).unwrap(), Path::new("system.yaml"));
        assert!(
            validate_effective(&denied_share, &profile)
                .unwrap_err()
                .contains("allow_sharing")
        );

        let provider_disabled = Document::new(
            serde_yaml::from_str(
                "platform:\n  resources: {cpus: 2, memory_mib: 4096, disk_gib: 80}\nhost:\n  providers: [kvm-alpine]\n  max_disk_gib: 80\n",
            )
            .unwrap(),
            Path::new("system.yaml"),
        );
        assert!(
            validate_effective(&provider_disabled, &profile)
                .unwrap_err()
                .contains("host.providers")
        );

        let resource_overage = Document::new(
            serde_yaml::from_str(
                "platform:\n  resources: {cpus: 2, memory_mib: 4096, disk_gib: 80}\nhost:\n  providers: [kvm-debian]\n  max_cpus: 4\n  max_memory_mib: 8192\n  max_disk_gib: 64\n",
            )
            .unwrap(),
            Path::new("system.yaml"),
        );
        assert!(
            validate_effective(&resource_overage, &profile)
                .unwrap_err()
                .contains("disk_gib")
        );
    }

    #[test]
    /// Keep provider and sharing capabilities operator-owned despite project-supplied host fields.
    fn project_layers_cannot_grant_host_capabilities() {
        let defaults = Document::new(
            serde_yaml::from_str("settings: {}\n").unwrap(),
            Path::new("defaults.yaml"),
        );
        let profile = profile("kvm-alpine", "Alpine Linux", "bios");
        let system = Document::new(
            serde_yaml::from_str("host:\n  providers: [kvm-alpine]\n  allow_sharing: false\n")
                .unwrap(),
            Path::new("system.yaml"),
        );
        let project = Document::new(
            serde_yaml::from_str("host:\n  providers: [kvm-debian]\n  allow_sharing: true\n")
                .unwrap(),
            Path::new("project.yaml"),
        );
        let assessment = Document::new(
            serde_yaml::from_str("platforms: [{}]\n").unwrap(),
            Path::new("assessment.yaml"),
        );
        let settings = resolve_settings(
            &defaults,
            &profile,
            &[&system, &project, &assessment],
            &Value::Mapping(serde_yaml::Mapping::new()),
        )
        .unwrap();
        assert_eq!(
            settings.value["host"]["providers"],
            Value::Sequence(vec![Value::from("kvm-alpine")])
        );
        assert_eq!(settings.value["host"]["allow_sharing"], Value::Bool(false));
    }

    /// Merge the settings of a project and an assessment over a profile without an address.
    fn merged(project: &str, assessment: &str) -> Result<Document> {
        let doc =
            |text: &str, file| Document::new(serde_yaml::from_str(text).unwrap(), Path::new(file));
        let assessment = doc(
            &format!("settings: {{platform: {{{assessment}}}}}\nplatforms: [{{id: lab}}]"),
            "assessment.yaml",
        );
        let empty = doc("{}", "empty.yaml");
        resolve_settings(
            &doc("settings: {}", "defaults.yaml"),
            &doc(
                "kind: kvm-alpine\nimage: {distribution: Alpine Linux, architecture: x86_64}",
                "alpine.yaml",
            ),
            &[
                &empty,
                &empty,
                &doc(
                    &format!("settings: {{platform: {{{project}}}}}"),
                    "project.yaml",
                ),
                &assessment,
            ],
            &assessment.value["platforms"][0],
        )
    }

    #[test]
    fn digest_without_address_is_rejected() {
        let digest = "a".repeat(128);
        let error = merged(&format!("image_sha512: {digest}"), "").unwrap_err();
        assert!(error.contains("project.yaml"), "{error}");
        assert!(error.contains("add image_url"), "{error}");
        // An address in another file does not say which image the digest belongs to.
        assert!(
            merged(
                "image_url: 'https://example.invalid/a.qcow2'",
                &format!("image_sha512: {digest}")
            )
            .is_err()
        );

        let profile = |fields: &str| {
            let text = format!(
                "kind: kvm-alpine\nimage: {{distribution: Alpine Linux, architecture: x86_64{fields}}}"
            );
            validate_profile(&Document::new(
                serde_yaml::from_str(&text).unwrap(),
                Path::new("alpine.yaml"),
            ))
        };
        assert_eq!(profile(""), Ok(()));
        assert_eq!(profile(", url: 'https://example.invalid/a.qcow2'"), Ok(()));
        assert!(
            profile(&format!(", sha512: {digest}"))
                .unwrap_err()
                .contains("image.url")
        );
        assert!(
            profile(", release: 3.24.1")
                .unwrap_err()
                .contains("image.url")
        );
        assert!(profile(", url: 'http://example.invalid/a.qcow2'").is_err());
    }

    #[test]
    fn new_address_does_not_keep_the_digest_of_the_replaced_one() {
        let project = format!(
            "image_url: 'https://example.invalid/a.qcow2', image_sha512: {}",
            "a".repeat(128)
        );
        let kept = merged(&project, "").unwrap();
        assert_eq!(
            kept.value["platform"]["image_sha512"]
                .as_str()
                .map(str::len),
            Some(128)
        );
        let replaced = merged(&project, "image_url: 'https://example.invalid/b.qcow2'").unwrap();
        let platform = &replaced.value["platform"];
        assert_eq!(platform["image_url"], "https://example.invalid/b.qcow2");
        assert!(platform.get("image_sha512").is_none());
        assert!(!replaced.origins.contains_key("platform.image_sha512"));
    }
}
