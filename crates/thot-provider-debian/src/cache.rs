//! Purpose: Identify, download, verify, and lease immutable Debian KVM baselines.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

use super::prepare::build_debian;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    process::Command,
};
use thot_core::sandbox_contracts::provider::*;

#[derive(Serialize, Deserialize)]
struct Manifest {
    schema_version: u32,
    key: String,
    files: BTreeMap<String, String>,
}

/// Hash all frozen inputs that can alter the Debian baseline.
///
/// # Parameters
/// - `config`: effective provider settings from the approved run plan.
pub fn key(config: &ProviderConfiguration) -> Result<String, String> {
    let identity = serde_json::json!({"kind":config.kind,"provider":config.provider_settings,"url":config.image_url,"sha512":config.image_sha512,"release":config.release,"cpus":config.cpus,"memory_mib":config.memory_mib,"disk_gib":config.disk_gib,"packages":config.packages,"agent":config.agent_sha256,"build":config.build,"firmware":config.firmware,"network":config.network_default,"scripts":config.preparation_scripts});
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&identity).map_err(|e| e.to_string())?)
    ))
}

/// Reuse a verified baseline or build it privately and publish it atomically.
///
/// # Parameters
/// - `config`: immutable Debian provider configuration.
/// - `cache`: shared cache root.
/// - `context`: run identity and cancellation signal.
/// - `owner`: durable ownership journal for any temporary resources.
pub fn prepare(
    config: &ProviderConfiguration,
    cache: &Path,
    context: &PreparationContext,
    owner: &mut dyn Ownership,
) -> Result<Baseline, String> {
    config.validate()?;
    thot_provider_kvm::verify_agent(config)?;
    let root = cache.join("debian");
    fs::create_dir_all(root.join("locks")).map_err(|e| e.to_string())?;
    fs::create_dir_all(root.join("leases")).map_err(|e| e.to_string())?;
    let key = key(config)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(root.join("locks").join(format!("{key}.lock")))
        .map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let target = root.join(&key);
    if target.exists()
        && let Err(problem) = verify(&target, &key)
    {
        let lease_path = target.join("lease");
        let active = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&lease_path)
            .and_then(|lease| {
                lease
                    .try_lock()
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                Ok(lease)
            });
        if active.is_err() {
            return Err(format!(
                "corrupt Debian cache {key} has active leases: {problem}"
            ));
        }
        drop(active);
        let quarantine = root.join(format!("{key}.quarantine-{}", uuid::Uuid::new_v4()));
        fs::rename(&target, quarantine).map_err(|error| error.to_string())?;
    }
    if !target.exists() {
        let build = root.join(format!(".build-{key}-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&build).map_err(|e| e.to_string())?;
        fs::set_permissions(&build, fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        let result = (|| {
            let image = build.join("source.qcow2");
            thot_provider_kvm::cache::download_https(
                &config.image_url,
                &config.image_sha512,
                &image,
            )?;
            let enlarged = build.join("enlarged.qcow2");
            let convert = Command::new("qemu-img")
                .args(["convert", "-O", "qcow2"])
                .arg(&image)
                .arg(&enlarged)
                .output()
                .map_err(|e| e.to_string())?;
            if !convert.status.success() {
                return Err(format!(
                    "qemu-img convert failed: {}",
                    String::from_utf8_lossy(&convert.stderr)
                ));
            }
            let size = format!("{}G", config.disk_gib);
            let grow = Command::new("qemu-img")
                .args(["resize"])
                .arg(&enlarged)
                .arg(&size)
                .output()
                .map_err(|e| e.to_string())?;
            if !grow.status.success() {
                return Err(format!(
                    "qemu-img resize failed: {}",
                    String::from_utf8_lossy(&grow.stderr)
                ));
            }
            let baseline = build.join("baseline.qcow2");
            let resize = Command::new("virt-resize")
                .args(["--expand", "/dev/sda1", "--output-format", "qcow2"])
                .arg(&enlarged)
                .arg(&baseline)
                .output()
                .map_err(|e| e.to_string())?;
            if !resize.status.success() {
                return Err(format!(
                    "virt-resize failed: {}",
                    String::from_utf8_lossy(&resize.stderr)
                ));
            }
            fs::remove_file(enlarged).map_err(|e| e.to_string())?;
            let record = build_debian(config, &baseline, context, owner)?;
            let info = Command::new("qemu-img")
                .args(["info", "--output=json"])
                .arg(&baseline)
                .output()
                .map_err(|e| e.to_string())?;
            if !info.status.success() {
                return Err("qemu-img could not verify Debian baseline".into());
            }
            let value: serde_json::Value =
                serde_json::from_slice(&info.stdout).map_err(|e| e.to_string())?;
            if value["format"] != "qcow2"
                || value["virtual-size"].as_u64()
                    != Some(u64::from(config.disk_gib) * 1024 * 1024 * 1024)
            {
                return Err(
                    "Debian baseline format or virtual capacity does not match configuration"
                        .into(),
                );
            }
            fs::write(build.join("packages.txt"), config.packages.join("\n"))
                .map_err(|e| e.to_string())?;
            fs::write(
                build.join("preparation.json"),
                serde_json::to_vec(&record).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            fs::remove_file(image).map_err(|e| e.to_string())?;
            let mut files = BTreeMap::new();
            for name in ["baseline.qcow2", "packages.txt", "preparation.json"] {
                let p = build.join(name);
                files.insert(name.into(), thot_provider_kvm::hash(&p, false)?);
                fs::set_permissions(&p, fs::Permissions::from_mode(0o400))
                    .map_err(|e| e.to_string())?;
                File::open(&p)
                    .map_err(|e| e.to_string())?
                    .sync_all()
                    .map_err(|e| e.to_string())?;
            }
            fs::write(
                build.join("manifest.json"),
                serde_json::to_vec(&Manifest {
                    schema_version: 1,
                    key: key.clone(),
                    files,
                })
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            fs::write(build.join("lease"), b"").map_err(|e| e.to_string())?;
            for name in ["manifest.json", "lease"] {
                fs::set_permissions(build.join(name), fs::Permissions::from_mode(0o400))
                    .map_err(|e| e.to_string())?;
            }
            File::open(&build)
                .map_err(|e| e.to_string())?
                .sync_all()
                .map_err(|e| e.to_string())?;
            fs::rename(&build, &target).map_err(|e| e.to_string())?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = fs::remove_dir_all(&build);
            return Err(error);
        }
    }
    verify(&target, &key)?;
    let lease = OpenOptions::new()
        .read(true)
        .open(target.join("lease"))
        .map_err(|e| e.to_string())?;
    lease.lock_shared().map_err(|e| e.to_string())?;
    Ok(Baseline {
        key,
        disk: target.join("baseline.qcow2"),
        lease,
    })
}

/// Verify manifest identity, file type, immutable mode, and content digests.
///
/// # Parameters
/// - `directory`: cache entry directory to inspect.
/// - `key`: expected cache identity.
fn verify(directory: &Path, key: &str) -> Result<(), String> {
    if fs::symlink_metadata(directory)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_symlink()
    {
        return Err("Debian cache directory is a symlink".into());
    }
    for name in ["manifest.json", "lease"] {
        let metadata = fs::symlink_metadata(directory.join(name)).map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o222 != 0 {
            return Err(format!("invalid immutable Debian cache {name}"));
        }
    }
    let manifest: Manifest = serde_json::from_reader(
        File::open(directory.join("manifest.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if manifest.schema_version != 1 || manifest.key != key || manifest.files.len() != 3 {
        return Err("invalid Debian cache manifest".into());
    }
    for name in ["baseline.qcow2", "packages.txt", "preparation.json"] {
        let p = directory.join(name);
        let meta = fs::symlink_metadata(&p).map_err(|e| e.to_string())?;
        if !meta.is_file()
            || meta.permissions().mode() & 0o222 != 0
            || manifest.files.get(name) != Some(&thot_provider_kvm::hash(&p, false)?)
        {
            return Err(format!("invalid immutable Debian cache file {name}"));
        }
    }
    let names = fs::read_dir(directory)
        .map_err(|error| error.to_string())?
        .map(|entry| {
            entry
                .map(|entry| entry.file_name())
                .map_err(|error| error.to_string())
        })
        .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
    let expected = [
        "baseline.qcow2",
        "lease",
        "manifest.json",
        "packages.txt",
        "preparation.json",
    ]
    .into_iter()
    .map(std::ffi::OsString::from)
    .collect::<std::collections::BTreeSet<_>>();
    if names != expected {
        return Err("unexpected files in Debian cache entry".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a small valid Debian configuration for cache identity tests.
    fn config() -> ProviderConfiguration {
        ProviderConfiguration {
            kind: thot_core::sandbox_contracts::ProviderKind::KvmDebian,
            provider_settings: ProviderSettings::Debian {
                nested_libvirt: true,
            },
            image_url: "https://example.invalid/debian.qcow2".into(),
            image_sha512: "a".repeat(128),
            release: "13-trixie-test".into(),
            cpus: 2,
            memory_mib: 4096,
            disk_gib: 160,
            packages: vec!["qemu-system-x86".into()],
            agent: "/opt/thot-agent".into(),
            agent_sha256: "b".repeat(64),
            build: "test-build".into(),
            host_timeout_seconds: 300,
            preparation_timeout_seconds: 1800,
            guest_boot_timeout_seconds: 120,
            student_network: false,
            firmware: "bios".into(),
            input_mode: "transfer".into(),
            allow_sharing: false,
            network_mappings: BTreeMap::new(),
            network_default: "disconnected".into(),
            preparation_scripts: vec![],
        }
    }

    /// Ensure preparation inputs change the immutable baseline identity.
    #[test]
    fn cache_key_changes_with_package_and_script_identity() {
        let original = config();
        let original_key = key(&original).unwrap();
        let mut changed = config();
        changed.packages.push("libhivex-bin".into());
        assert_ne!(original_key, key(&changed).unwrap());
        changed = original;
        changed.preparation_scripts.push(FrozenPreparationScript {
            path: "setup.sh".into(),
            sha256: "c".repeat(64),
            timeout_seconds: 60,
            bytes: b"#!/bin/sh\n".to_vec(),
            origin: "/project/setup.sh".into(),
        });
        assert_ne!(original_key, key(&changed).unwrap());
    }

    /// Reject a cache entry whose manifest is absent or malformed.
    #[test]
    fn cache_verification_rejects_an_invalid_entry() {
        let directory = tempfile::tempdir().unwrap();
        assert!(verify(directory.path(), &"d".repeat(64)).is_err());
    }
}
