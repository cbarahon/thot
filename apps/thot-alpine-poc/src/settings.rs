//! Expand professor-facing YAML before the same validation used by the full schema.
use serde::Deserialize;
use serde_yaml::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use thot_core::sandbox_project::SandboxProject;

#[derive(Debug, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Runtime {
    pub storage_root: PathBuf,
    pub temp_dir: Option<PathBuf>,
    pub host_command_timeout_seconds: u32,
    pub agent_idle_seconds: u32,
    pub guest_boot_timeout_seconds: u32,
    pub transfer_timeout_seconds: u32,
    #[serde(default)]
    pub virtiofs_enabled: bool,
    #[serde(default = "default_virtiofs_output_bytes")]
    pub virtiofs_output_bytes: u64,
    #[serde(default = "default_virtiofs_output_inodes")]
    pub virtiofs_output_inodes: u32,
}

fn default_virtiofs_output_bytes() -> u64 {
    64 * 1024 * 1024
}

fn default_virtiofs_output_inodes() -> u32 {
    1024
}

fn merge(base: &mut Value, overlay: Value) {
    if let (Some(base), Some(over)) = (base.as_mapping_mut(), overlay.as_mapping()) {
        for (key, value) in over {
            merge(
                base.entry(key.clone()).or_insert(Value::Null),
                value.clone(),
            );
        }
    } else {
        *base = overlay;
    }
}

/// Build the platform defaults for a provider and optional named profile.
/// Provider-specific overlays can be added under `providers` without changing
/// legacy top-level Alpine defaults.
pub fn resolve_profile(
    defaults: &Value,
    kind: thot_core::sandbox_contracts::ProviderKind,
    profile: &str,
) -> Result<Value, String> {
    let kind_name = match kind {
        thot_core::sandbox_contracts::ProviderKind::KvmAlpine => "kvm-alpine",
        thot_core::sandbox_contracts::ProviderKind::KvmDebian => "kvm-debian",
        other => return Err(format!("unsupported provider kind `{other:?}`")),
    };
    let mut platform = defaults["platform"].clone();
    if let Some(provider) = defaults.get("providers").and_then(|v| v.get(kind_name)) {
        merge(&mut platform, provider["platform"].clone());
    }
    if !profile.is_empty() {
        let selected = defaults["profiles"]
            .get(profile)
            .ok_or_else(|| format!("unknown sandbox profile `{profile}`"))?;
        let profile_kind = selected
            .get("kind")
            .and_then(Value::as_str)
            .or_else(|| selected["platform"]["kind"].as_str())
            .or_else(|| defaults["platform"]["kind"].as_str())
            .unwrap_or("kvm-alpine");
        if profile_kind != kind_name {
            return Err(format!(
                "sandbox profile `{profile}` is for `{profile_kind}`, not `{kind_name}`"
            ));
        }
        merge(&mut platform, selected["platform"].clone());
    }
    platform["kind"] = kind_name.into();
    Ok(platform)
}

pub fn load(project: &Path) -> Result<(SandboxProject, Runtime), String> {
    let config = fs::read(project.join("configuration.thot.yaml")).map_err(|e| e.to_string())?;
    if config.len() > 1024 * 1024 {
        return Err("project configuration exceeds 1 MiB".into());
    }
    let mut raw: Value = serde_yaml::from_slice(&config).map_err(|e| e.to_string())?;
    let mut defaults: Value =
        serde_yaml::from_str(include_str!("../../../deploy/sandbox-defaults.yaml"))
            .map_err(|e| e.to_string())?;
    let path = Path::new("/etc/thot/sandbox-defaults.yaml");
    match fs::read(path) {
        Ok(data) => merge(
            &mut defaults,
            serde_yaml::from_slice(&data).map_err(|e| format!("{}: {e}", path.display()))?,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    if let Some(config_home) = std::env::var_os("XDG_CONFIG_HOME") {
        let path = PathBuf::from(config_home).join("thot/sandbox-defaults.yaml");
        match fs::read(&path) {
            Ok(data) => merge(
                &mut defaults,
                serde_yaml::from_slice(&data).map_err(|e| format!("{}: {e}", path.display()))?,
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    } else if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home).join(".config/thot/sandbox-defaults.yaml");
        match fs::read(&path) {
            Ok(data) => merge(
                &mut defaults,
                serde_yaml::from_slice(&data).map_err(|e| format!("{}: {e}", path.display()))?,
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    let raw_provider = raw
        .get("sandbox_platforms")
        .and_then(Value::as_sequence)
        .and_then(|platforms| platforms.first())
        .and_then(|platform| platform.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("kvm-alpine")
        .to_owned();
    let mut runtime_defaults = defaults["runtime"].clone();
    if let Some(provider_runtime) = defaults
        .get("providers")
        .and_then(|providers| providers.get(&raw_provider))
        .and_then(|provider| provider.get("runtime"))
    {
        merge(&mut runtime_defaults, provider_runtime.clone());
    }
    let mut runtime = runtime_defaults;
    let mapping = raw
        .as_mapping_mut()
        .ok_or("expected a YAML project mapping")?;
    if let Some(over) = mapping.remove("runtime") {
        merge(&mut runtime, over);
    }
    let mut runtime: Runtime = serde_yaml::from_value(runtime).map_err(|e| e.to_string())?;
    let mut vars = BTreeMap::new();
    let env_file = project.join(".env");
    match dotenvy::from_path_iter(&env_file) {
        Ok(entries) => {
            for entry in entries {
                let (key, value) = entry.map_err(|e| format!(".env: {e}"))?;
                vars.insert(key, value);
            }
        }
        Err(dotenvy::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(format!(".env: {e}")),
    }
    let setting = |name: &str| std::env::var(name).ok().or_else(|| vars.get(name).cloned());
    let storage_override = match raw_provider.as_str() {
        "kvm-alpine" => "THOT_KVM_ALPINE_ROOT",
        "kvm-debian" => "THOT_KVM_DEBIAN_ROOT",
        _ => "THOT_KVM_ALPINE_ROOT",
    };
    if let Some(v) = setting(storage_override) {
        runtime.storage_root = v.into();
    }
    if let Some(v) = setting("TMPDIR") {
        runtime.temp_dir = Some(v.into());
    }
    for (key, value) in [
        (
            "THOT_HOST_COMMAND_TIMEOUT_SECONDS",
            &mut runtime.host_command_timeout_seconds,
        ),
        ("THOT_AGENT_IDLE_SECONDS", &mut runtime.agent_idle_seconds),
        (
            "THOT_TRANSFER_TIMEOUT_SECONDS",
            &mut runtime.transfer_timeout_seconds,
        ),
        (
            "THOT_GUEST_BOOT_TIMEOUT_SECONDS",
            &mut runtime.guest_boot_timeout_seconds,
        ),
    ] {
        if let Some(v) = setting(key) {
            *value = v.parse().map_err(|_| format!("invalid {key}"))?;
        }
        if !(1..=86400).contains(value) {
            return Err(format!("{key} must be 1..86400 seconds"));
        }
    }
    if runtime.agent_idle_seconds <= 5 {
        return Err("agent_idle_seconds must exceed the five-second heartbeat interval".into());
    }
    if !runtime.storage_root.is_absolute()
        || runtime.temp_dir.as_ref().is_some_and(|p| !p.is_absolute())
    {
        return Err("storage_root and temp_dir must be absolute paths".into());
    }
    let default_roster =
        if !project.join("students.yaml").exists() && project.join("students.csv").exists() {
            "students.csv"
        } else {
            "students.yaml"
        };
    for (key, value) in [
        ("students_file", default_roster),
        ("assignments_file", "assignments.yaml"),
    ] {
        mapping.entry(Value::from(key)).or_insert(value.into());
    }
    let project_id = mapping
        .get("project_id")
        .and_then(Value::as_str)
        .ok_or("missing project_id")?
        .to_owned();
    let platforms = mapping
        .get_mut("sandbox_platforms")
        .and_then(Value::as_sequence_mut)
        .ok_or("expected sandbox_platforms list")?;
    for platform in platforms {
        let pm = platform
            .as_mapping_mut()
            .ok_or("expected platform mapping")?;
        let profile = pm.remove("profile");
        let resources = pm.remove("resources");
        let preparation = pm.remove("preparation");
        let kind_value = pm
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("kvm-alpine")
            .to_owned();
        let kind = match kind_value.as_str() {
            "kvm-alpine" => thot_core::sandbox_contracts::ProviderKind::KvmAlpine,
            "kvm-debian" => thot_core::sandbox_contracts::ProviderKind::KvmDebian,
            _ => {
                return Err(format!(
                    "sandbox_platforms[].kind: unsupported provider `{kind_value}`"
                ));
            }
        };
        let profile_name = match profile.as_ref() {
            None => "",
            Some(value) => value.as_str().ok_or("sandbox profile must be a string")?,
        };
        let mut expanded = resolve_profile(&defaults, kind, profile_name)?;
        let mut test_defaults = defaults["test"].clone();
        if !profile_name.is_empty() {
            let profile = &defaults["profiles"][profile_name];
            if !profile["test"].is_null() {
                merge(&mut test_defaults, profile["test"].clone());
            }
        }
        merge(&mut expanded, std::mem::take(platform));
        if expanded["id"].is_null() {
            expanded["id"] = "kvm-alpine".into();
        }
        let identity_input = if kind == thot_core::sandbox_contracts::ProviderKind::KvmAlpine {
            format!(
                "{project_id}-{:?}-{:?}",
                expanded["id"], expanded["lifecycle"]
            )
        } else {
            format!(
                "{project_id}-{}-{:?}-{:?}",
                kind_value, expanded["id"], expanded["lifecycle"]
            )
        };
        let identity = format!("{:x}", Sha256::digest(identity_input));
        if !expanded["lifecycle"].is_mapping()
            || ["agent", "template_vm", "project_clone", "student_clone"]
                .iter()
                .any(|k| !expanded["lifecycle"][*k].is_mapping())
        {
            return Err("lifecycle and its VM, agent and clone settings must be mappings".into());
        }
        let resource_defaults = expanded["lifecycle"]["template_vm"].clone();
        let life = &mut expanded["lifecycle"];
        if life["agent"]["version"] == "installed" {
            life["agent"]["version"] = env!("CARGO_PKG_VERSION").into();
        }
        if life["template_name"].is_null() {
            life["template_name"] = format!(
                "thot-{}-{}g",
                if kind == thot_core::sandbox_contracts::ProviderKind::KvmAlpine {
                    "alpine"
                } else {
                    "debian"
                },
                life["template_vm"]["disk_gib"].as_u64().unwrap_or(0)
            )
            .into();
        }
        if life["project_clone"]["name"].is_null() {
            life["project_clone"]["name"] = format!("thot-project-{}", &identity[..12]).into();
        }
        if life["student_clone"]["name_prefix"].is_null() {
            life["student_clone"]["name_prefix"] =
                format!("thot-student-{}", &identity[..12]).into();
        }
        if let Some(tests) = expanded["tests"].as_sequence_mut() {
            let mut earlier = Vec::new();
            for test in tests {
                if test.get("test").is_some() {
                    let spec = thot_core::sandbox_project::parse_test(test.clone())
                        .map_err(|error| error.to_string())?;
                    let requirements =
                        thot_core::sandbox_project::compile_requirements(&spec, &earlier)
                            .map_err(|error| error.to_string())?;
                    *test = serde_yaml::to_value(serde_json::json!({
                        "id": spec.id,
                        "builtin": spec.test,
                        "parameters": spec.parameters,
                        "authoring_requirements": requirements,
                    }))
                    .map_err(|error| error.to_string())?;
                    if let Some(timeout) = spec.timeout_seconds {
                        test["timeout_seconds"] = timeout.into();
                    }
                }
                if let Some(id) = test.get("id").and_then(Value::as_str) {
                    earlier.push(id.to_owned());
                }
                let mut settings = test_defaults.clone();
                if test
                    .get("builtin")
                    .is_some_and(|builtin| !builtin.is_null())
                {
                    if test.get("module").is_some_and(|module| !module.is_null()) {
                        return Err("a built-in test cannot also specify a project module".into());
                    }
                    settings["action"] = "builtin".into();
                    if let Some(mapping) = settings.as_mapping_mut() {
                        mapping.remove("module");
                    }
                }
                merge(&mut settings, std::mem::take(test));
                *test = settings;
            }
        }
        // A professor declares VM sizing once, in template_vm. The older
        // normalized Rust contract still carries provider limits separately;
        // derive those fields here so one project value cannot contradict
        // itself. Host administrator ceilings are checked by provider preflight.
        for key in ["vcpu", "memory_mib", "disk_gib"] {
            let value = resource_defaults[key].clone();
            expanded["limits"][key] = value;
        }
        if expanded["limits"]["preparation_timeout_seconds"].is_null() {
            expanded["limits"]["preparation_timeout_seconds"] =
                expanded["lifecycle"]["preparation"]["timeout_seconds"].clone();
        }
        if let Some(resources) = resources {
            let resources = resources
                .as_mapping()
                .ok_or("platform resources must be a mapping")?;
            for (source, target) in [
                ("cpus", "vcpu"),
                ("vcpu", "vcpu"),
                ("memory_mib", "memory_mib"),
                ("disk_gib", "disk_gib"),
            ] {
                if let Some(value) = resources.get(Value::from(source)) {
                    if !value.is_u64()
                        || resources.contains_key(Value::from(match source {
                            "cpus" => "vcpu",
                            "vcpu" => "cpus",
                            _ => "__never__",
                        }))
                    {
                        return Err(format!(
                            "platform resources.{source} must be an integer and aliases must not be duplicated"
                        ));
                    }
                    expanded["lifecycle"]["template_vm"][target] = value.clone();
                }
            }
            for key in resources.keys().filter_map(Value::as_str) {
                if !matches!(key, "cpus" | "vcpu" | "memory_mib" | "disk_gib") {
                    return Err(format!("unknown platform resource `{key}`"));
                }
            }
        }
        if let Some(preparation) = preparation {
            merge(&mut expanded["lifecycle"]["preparation"], preparation);
        }
        for key in ["vcpu", "memory_mib", "disk_gib"] {
            expanded["limits"][key] = expanded["lifecycle"]["template_vm"][key].clone();
        }
        expanded["limits"]["preparation_timeout_seconds"] =
            expanded["lifecycle"]["preparation"]["timeout_seconds"].clone();
        *platform = expanded;
    }
    let config: SandboxProject = serde_yaml::from_value(raw).map_err(|e| e.to_string())?;
    config.validate()?;
    Ok((config, runtime))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_profile_resolution_preserves_alpine_and_checks_profile_kind() {
        let defaults: Value =
            serde_yaml::from_str(include_str!("../../../deploy/sandbox-defaults.yaml")).unwrap();
        let alpine = resolve_profile(
            &defaults,
            thot_core::sandbox_contracts::ProviderKind::KvmAlpine,
            "alpine-ova",
        )
        .unwrap();
        assert_eq!(alpine["kind"], "kvm-alpine");
        assert_eq!(alpine["lifecycle"]["template_vm"]["disk_gib"], 100);
        let debian = resolve_profile(
            &defaults,
            thot_core::sandbox_contracts::ProviderKind::KvmDebian,
            "",
        )
        .unwrap();
        assert_eq!(debian["kind"], "kvm-debian");
        assert!(
            resolve_profile(
                &defaults,
                thot_core::sandbox_contracts::ProviderKind::KvmDebian,
                "alpine-ova",
            )
            .unwrap_err()
            .contains("not `kvm-debian`")
        );
        assert!(
            resolve_profile(
                &defaults,
                thot_core::sandbox_contracts::ProviderKind::KvmAlpine,
                "missing",
            )
            .unwrap_err()
            .contains("unknown sandbox profile")
        );
    }

    #[test]
    fn project_with_debian_provider_and_disk_tests_passes_static_validation() {
        let example =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-debian");
        let contents = fs::read_to_string(example.join("configuration.thot.yaml")).unwrap();
        let mut document: Value = serde_yaml::from_str(&contents).unwrap();
        document["sandbox_platforms"][0]["kind"] = "kvm-debian".into();
        document["sandbox_platforms"][0]["profile"] = "debian-libvirt".into();
        document["sandbox_platforms"][0]
            .as_mapping_mut()
            .unwrap()
            .remove(Value::from("preparation"));
        let contents = serde_yaml::to_string(&document).unwrap();
        let directory =
            std::env::temp_dir().join(format!("thot-debian-config-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("configuration.thot.yaml"), contents).unwrap();
        let (config, _) = load(&directory).unwrap();
        assert_eq!(config.sandbox_platforms[0].kind, "kvm-debian");
        assert!(
            config.sandbox_platforms[0]
                .tests
                .iter()
                .any(|test| test.builtin.as_deref() == Some("ova/inspect_disks"))
        );
        assert_eq!(
            config.sandbox_platforms[0]
                .lifecycle
                .template_image
                .distribution,
            "Debian GNU/Linux"
        );
        assert!(
            config.sandbox_platforms[0]
                .lifecycle
                .preparation
                .packages
                .contains(&"libvirt-daemon-system".into())
        );
        let scripts =
            super::super::resolve_preparation_scripts(&directory, &config.sandbox_platforms[0])
                .unwrap();
        assert_eq!(scripts[0].path, "builtin/debian-libvirt.sh");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn compact_ova_project_preserves_grading_and_resolves_technical_defaults() {
        let project =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-debian");
        let (cfg, _) = load(&project).unwrap();
        let platform = &cfg.sandbox_platforms[0];
        assert_eq!(platform.tests.len(), 9);
        assert_eq!(platform.lifecycle.template_vm.disk_gib, 100);
        assert_eq!(
            platform
                .tests
                .iter()
                .find(|test| test.id == "import")
                .unwrap()
                .timeout_seconds,
            3600
        );
        assert_eq!(platform.lifecycle.template_vm.vcpu, platform.limits.vcpu);
        assert_eq!(
            platform.lifecycle.template_vm.memory_mib,
            platform.limits.memory_mib
        );
        assert!(
            platform
                .tests
                .iter()
                .all(|t| t.builtin.is_some() && t.expect_exit_code == 0)
        );
        assert_eq!(platform.evaluation.rubric.as_ref().unwrap().scale, 10);
        assert_eq!(platform.lifecycle.agent.version, env!("CARGO_PKG_VERSION"));
        for package in [
            "guestfish",
            "guestfs-tools",
            "libguestfs-tools",
            "tesseract-ocr",
            "tesseract-ocr-eng",
        ] {
            assert!(
                platform
                    .lifecycle
                    .preparation
                    .packages
                    .contains(&package.to_string()),
                "Debian preparation must install {package}"
            );
        }
    }
}
