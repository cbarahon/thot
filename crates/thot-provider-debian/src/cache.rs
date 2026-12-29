//! Purpose: Identify, download, verify, and lease immutable Debian KVM baselines.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-14.

use super::prepare::{build_debian, run_cancellable};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::os::unix::fs::MetadataExt;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    os::fd::AsRawFd,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    process::Command,
    sync::atomic::Ordering,
    time::{Duration, Instant, SystemTime},
};
use thot_core::sandbox_contracts::provider::*;
use thot_provider_kvm::resources::KvmBaseline;

/// Cache schema for Debian image customization behavior that changes baseline bytes.
const BASELINE_BUILDER_REVISION: &str = "debian-baseline-v8";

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
    let identity = serde_json::json!({
        "builder": BASELINE_BUILDER_REVISION,
        "kind": config.kind,
        "provider": config.provider_settings,
        "image": config.image()?.sha512,
        "cpus": config.cpus,
        "memory_mib": config.memory_mib,
        "disk_gib": config.disk_gib,
        "packages": config.packages,
        "agent": config.agent_sha256,
        "build": config.build,
        "firmware": config.firmware,
        "guest_network": config.guest_network,
        "network_mappings": config.network_mappings,
        "input_mode": config.input_mode,
        "allow_sharing": config.allow_sharing,
        "scripts": config.preparation_scripts.iter()
            .map(|script| (&script.path, &script.content.sha256, script.timeout_seconds))
            .collect::<Vec<_>>(),
    });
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
    let deadline =
        Instant::now() + Duration::from_secs(u64::from(config.preparation_timeout_seconds));
    if context.cancel.load(Ordering::SeqCst) {
        return Err("Debian preparation cancelled before cache work".into());
    }
    thot_provider_kvm::verify_agent(config)?;
    let root = cache.join("debian");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    ensure_cache_directory(&root)?;
    fs::create_dir_all(root.join("locks")).map_err(|e| e.to_string())?;
    fs::create_dir_all(root.join("leases")).map_err(|e| e.to_string())?;
    ensure_cache_directory(&root.join("locks"))?;
    ensure_cache_directory(&root.join("leases"))?;
    let key = key(config)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root.join("locks").join(format!("{key}.lock")))
        .map_err(|e| e.to_string())?;
    lock_cache(&lock, deadline, &context.cancel)?;
    // `thot cache` shows this time as the last use of the baseline.
    lock.set_modified(SystemTime::now())
        .map_err(|error| error.to_string())?;
    let target = root.join(&key);
    remove_stale_builds(&root, &key)?;
    let mut verified = false;
    if target.exists() {
        match verify(&target, &key) {
            Ok(()) => verified = true,
            Err(problem) => {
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
        }
    }
    if !target.exists() {
        let build = root.join(format!(".build-{key}-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&build).map_err(|e| e.to_string())?;
        fs::set_permissions(&build, fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        let result = (|| {
            let image = build.join("source.qcow2");
            thot_provider_kvm::images::obtain(
                &root,
                config.image()?,
                &image,
                deadline,
                &context.cancel,
            )?;
            let enlarged = build.join("enlarged.qcow2");
            let mut convert = Command::new("qemu-img");
            convert
                .args(["convert", "-O", "qcow2"])
                .arg(&image)
                .arg(&enlarged);
            let convert = run_cancellable(
                &mut convert,
                deadline,
                &context.cancel,
                "Debian image conversion",
            )?;
            if !convert.status.success() {
                return Err(format!(
                    "qemu-img convert failed: {}",
                    String::from_utf8_lossy(&convert.stderr)
                ));
            }
            let size = format!("{}G", config.disk_gib);
            let mut grow = Command::new("qemu-img");
            grow.args(["resize"]).arg(&enlarged).arg(&size);
            let grow =
                run_cancellable(&mut grow, deadline, &context.cancel, "Debian image resize")?;
            if !grow.status.success() {
                return Err(format!(
                    "qemu-img resize failed: {}",
                    String::from_utf8_lossy(&grow.stderr)
                ));
            }
            let baseline = build.join("baseline.qcow2");
            let mut create_output = Command::new("qemu-img");
            create_output
                .args(["create", "-f", "qcow2"])
                .arg(&baseline)
                .arg(&size);
            let create_output = run_cancellable(
                &mut create_output,
                deadline,
                &context.cancel,
                "Debian baseline allocation",
            )?;
            if !create_output.status.success() {
                return Err(format!(
                    "qemu-img baseline allocation failed: {}",
                    String::from_utf8_lossy(&create_output.stderr)
                ));
            }
            let mut resize = Command::new("virt-resize");
            resize
                .args(["--expand", "/dev/sda1", "--output-format", "qcow2"])
                .arg(&enlarged)
                .arg(&baseline);
            let resize = run_cancellable(
                &mut resize,
                deadline,
                &context.cancel,
                "Debian partition resize",
            )?;
            if !resize.status.success() {
                return Err(format!(
                    "virt-resize failed: {}",
                    String::from_utf8_lossy(&resize.stderr)
                ));
            }
            fs::remove_file(enlarged).map_err(|e| e.to_string())?;
            let record = build_debian(config, &baseline, context, owner, deadline)?;
            let mut info = Command::new("qemu-img");
            info.args(["info", "--output=json"]).arg(&baseline);
            let info = run_cancellable(
                &mut info,
                deadline,
                &context.cancel,
                "Debian baseline verification",
            )?;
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
            File::open(&root)
                .and_then(|directory| directory.sync_all())
                .map_err(|error| error.to_string())?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = fs::remove_dir_all(&build);
            return Err(error);
        }
    }
    if !verified {
        verify(&target, &key)?;
    }
    let lease = OpenOptions::new()
        .read(true)
        .open(target.join("lease"))
        .map_err(|e| e.to_string())?;
    lease.lock_shared().map_err(|e| e.to_string())?;
    thot_provider_kvm::images::record_prepared(&root, config.image()?)?;
    let baseline = KvmBaseline {
        disk: target.join("baseline.qcow2"),
        lease,
    };
    Ok(baseline.shared(key))
}

/// Verify that the Debian cache root is an owned, private directory.
///
/// # Parameters
/// - `root`: cache root containing immutable baselines and private build staging.
fn ensure_cache_directory(root: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(root).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(format!(
            "unowned or unsafe Debian cache root {}; preserved",
            root.display()
        ));
    }
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).map_err(|error| error.to_string())
}

/// Acquire a cache-key lock while respecting cancellation and the preparation deadline.
///
/// # Parameters
/// - `file`: private lock file opened without following symlinks.
/// - `deadline`: absolute preparation deadline.
/// - `cancel`: run cancellation flag checked while waiting.
fn lock_cache(
    file: &File,
    deadline: Instant,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("Debian preparation cancelled while waiting for the cache lock".into());
        }
        if Instant::now() >= deadline {
            return Err(
                "Debian preparation deadline expired while waiting for the cache lock".into(),
            );
        }
        let status = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if status == 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if !error
            .raw_os_error()
            .is_some_and(|code| code == libc::EWOULDBLOCK || code == libc::EAGAIN)
        {
            return Err(error.to_string());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Remove only abandoned private build directories for the key protected by the held lock.
///
/// # Parameters
/// - `root`: verified Debian cache root.
/// - `key`: current cache key whose exclusive lock is held by the caller.
fn remove_stale_builds(root: &Path, key: &str) -> Result<(), String> {
    let prefix = format!(".build-{key}-");
    for entry in fs::read_dir(root).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(id) = name.strip_prefix(&prefix) else {
            continue;
        };
        if uuid::Uuid::parse_str(id).is_err() {
            return Err(format!(
                "unrecognized Debian cache staging entry {}; preserved",
                entry.path().display()
            ));
        }
        let metadata = fs::symlink_metadata(entry.path()).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
        {
            return Err(format!(
                "unsafe abandoned Debian cache staging {}; preserved",
                entry.path().display()
            ));
        }
        fs::remove_dir_all(entry.path()).map_err(|error| error.to_string())?;
    }
    File::open(root)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| error.to_string())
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
    use thot_core::run_files::FileReference;

    /// Build a small valid Debian configuration for cache identity tests.
    fn config() -> ProviderConfiguration {
        ProviderConfiguration {
            kind: thot_core::sandbox_contracts::ProviderKind::KvmDebian,
            provider_settings: ProviderSettings::Debian {
                nested_libvirt: true,
            },
            image: Some(ResolvedImage {
                url: "https://example.invalid/debian.qcow2".into(),
                version: "13-trixie-test".into(),
                sha512: "a".repeat(128),
                source: ImageSource::ProjectUrl,
                notice: None,
            }),
            cpus: 2,
            memory_mib: 4096,
            disk_gib: 80,
            packages: vec!["qemu-system-x86".into()],
            agent: "/opt/thot-agent".into(),
            agent_sha256: "b".repeat(64),
            build: "test-build".into(),
            host_timeout_seconds: 300,
            preparation_timeout_seconds: 1800,
            guest_boot_timeout_seconds: 120,
            guest_network: thot_core::sandbox_contracts::provider::GuestNetwork::Disabled,
            firmware: "bios".into(),
            input_mode: "transfer".into(),
            allow_sharing: false,
            network_mappings: BTreeMap::new(),
            preparation_scripts: vec![],
            files: Default::default(),
        }
    }

    /// Ensure every frozen image, agent, network, sharing, and script input changes the cache key.
    #[test]
    fn cache_key_changes_with_frozen_provider_identity() {
        let original = config();
        let original_key = key(&original).unwrap();
        let assert_changed = |field: &str, changed: &ProviderConfiguration| {
            assert_ne!(
                original_key,
                key(changed).unwrap(),
                "{field} must affect cache identity"
            );
        };
        let mut changed = original.clone();
        changed.image.as_mut().unwrap().url.push_str(".changed");
        changed.image.as_mut().unwrap().source = ImageSource::LastPrepared;
        // The same image gives the same baseline, wherever it comes from.
        assert_eq!(original_key, key(&changed).unwrap());
        changed
            .image
            .as_mut()
            .unwrap()
            .sha512
            .replace_range(..1, "c");
        assert_changed("image digest", &changed);
        let mut changed = original.clone();
        changed.packages.push("libhivex-bin".into());
        assert_changed("package", &changed);
        let mut changed = original.clone();
        changed.agent_sha256.replace_range(..1, "c");
        assert_changed("agent", &changed);
        let mut changed = original.clone();
        changed.build.push_str("-next");
        assert_changed("provider build", &changed);
        let mut changed = original.clone();
        changed.guest_network = GuestNetwork::Isolated { name: "lab".into() };
        assert_changed("student network", &changed);
        let mut internet = original.clone();
        internet.guest_network = GuestNetwork::UserNat;
        assert_changed("Internet network", &internet);
        let mut changed = original.clone();
        changed
            .network_mappings
            .insert("student-tests".into(), "denied".into());
        assert_changed("network mappings", &changed);
        let mut changed = original.clone();
        changed.guest_network = GuestNetwork::Isolated {
            name: "lab-changed".into(),
        };
        assert_changed("network policy", &changed);
        assert_ne!(key(&changed).unwrap(), key(&internet).unwrap());
        let mut changed = original.clone();
        changed.firmware.push_str("-changed");
        assert_changed("firmware", &changed);
        let mut changed = original.clone();
        changed.disk_gib += 1;
        assert_changed("disk size", &changed);
        let mut changed = original.clone();
        changed.provider_settings = ProviderSettings::Debian {
            nested_libvirt: false,
        };
        assert_changed("provider settings", &changed);
        let mut changed = original.clone();
        changed.input_mode.push_str("-changed");
        assert_changed("input mode", &changed);
        let mut changed = original.clone();
        changed.allow_sharing = true;
        assert_changed("sharing", &changed);
        let mut changed = original.clone();
        let saved = |path: &str| path.to_owned().try_into().unwrap();
        changed.preparation_scripts.push(FrozenPreparationScript {
            path: "setup.sh".into(),
            timeout_seconds: 60,
            content: FileReference::new(saved("files/preparation/1-setup.sh"), b"#!/bin/sh\n"),
            origin: saved("definition/setup.sh"),
        });
        assert_changed("preparation script", &changed);
        // The same script gives the same baseline wherever the run keeps it.
        let mut moved = changed.clone();
        moved.files = "/another/run".into();
        moved.preparation_scripts[0].content.file = saved("files/preparation/2-setup.sh");
        moved.preparation_scripts[0].origin = saved("definition/assessment.yaml");
        assert_eq!(key(&changed).unwrap(), key(&moved).unwrap());
        moved.preparation_scripts[0].content =
            FileReference::new(saved("files/preparation/1-setup.sh"), b"#!/bin/zh\n");
        assert_ne!(key(&changed).unwrap(), key(&moved).unwrap());
    }

    /// Reject a cache entry whose manifest is absent or malformed.
    #[test]
    fn cache_verification_rejects_an_invalid_entry() {
        let directory = tempfile::tempdir().unwrap();
        assert!(verify(directory.path(), &"d".repeat(64)).is_err());
    }

    /// Remove only stale private build directories matching the locked cache key.
    #[test]
    fn stale_cache_cleanup_is_scoped_to_the_current_key() {
        let directory = tempfile::tempdir().unwrap();
        let current_key = "a".repeat(64);
        let stale = directory
            .path()
            .join(format!(".build-{current_key}-{}", uuid::Uuid::new_v4()));
        let unrelated = directory.path().join(format!(
            ".build-{}-{}",
            "b".repeat(64),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&stale).unwrap();
        fs::create_dir(&unrelated).unwrap();
        remove_stale_builds(directory.path(), &current_key).unwrap();
        assert!(!stale.exists());
        assert!(unrelated.is_dir());
    }

    /// Preserve symlinked staging entries rather than traversing or deleting their targets.
    #[test]
    fn stale_cache_cleanup_preserves_symlinked_staging() {
        let directory = tempfile::tempdir().unwrap();
        let current_key = "c".repeat(64);
        let target = directory.path().join("foreign");
        fs::create_dir(&target).unwrap();
        let stale = directory
            .path()
            .join(format!(".build-{current_key}-{}", uuid::Uuid::new_v4()));
        std::os::unix::fs::symlink(&target, &stale).unwrap();
        assert!(remove_stale_builds(directory.path(), &current_key).is_err());
        assert!(target.is_dir());
        assert!(
            fs::symlink_metadata(stale)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}
