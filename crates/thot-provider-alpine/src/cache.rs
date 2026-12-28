//! Purpose: Prepare, identify, and verify reusable Alpine guest baselines.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.

use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};
const POLICY: &str = include_str!("../../../deploy/native/alpine-kernel-policy.sh");
const APK_VERSION: &str = "3.0.15-r0";

#[derive(Serialize, Deserialize)]
struct Manifest {
    schema_version: u32,
    key: String,
    files: BTreeMap<String, String>,
}

/// Compute the cache key for an immutable Alpine baseline configuration.
///
/// # Parameters
/// - `config`: resolved provider configuration whose inputs define baseline identity.
pub(super) fn key(config: &ProviderConfiguration) -> Result<String, String> {
    let identity = serde_json::json!({
        "image": [&config.image_url,&config.image_sha512,&config.release],
        "disk_gib":config.disk_gib,"packages":config.packages,"agent":config.agent_sha256,
        "provider":config.kind,"provider_settings":config.provider_settings,
        "firmware":config.firmware,"input_mode":config.input_mode,
        "network_mappings":config.network_mappings,"guest_network":config.guest_network,
        "preparation_scripts":config.preparation_scripts.iter().map(|script|(&script.path,&script.content.sha256,script.timeout_seconds)).collect::<Vec<_>>(),
        "build":config.build,"agent_protocol":thot_core::sandbox_protocol::ALPINE_PROTOCOL_VERSION,
        "native_abi":thot_core::native_test::PROCESS_ABI,"target":thot_core::sandbox_protocol::ALPINE_NATIVE_TARGET,
        "boot_policy":POLICY,"preparation_revision":3,"apk_tools":APK_VERSION,
        "network":"offline-guest-host-alpine-main-mirror-only"
    });
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&identity).map_err(|error| error.to_string())?)
    ))
}
/// Reuse or atomically prepare a verified Alpine baseline in the shared cache.
///
/// # Parameters
/// - `config`: resolved provider configuration used to create the baseline.
/// - `cache`: shared immutable cache root.
pub(super) fn prepare(config: &ProviderConfiguration, cache: &Path) -> Result<Baseline, String> {
    verify_agent(config)?;
    fs::create_dir_all(cache.join("alpine/locks")).map_err(|error| error.to_string())?;
    let key = key(config)?;
    let root = cache.join("alpine");
    sync(cache)?;
    sync(&root)?;
    let guard = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(root.join("locks").join(format!("{key}.lock")))
        .map_err(|error| error.to_string())?;
    guard.lock().map_err(|error| error.to_string())?;
    guard.sync_all().map_err(|error| error.to_string())?;
    sync(&root.join("locks"))?;
    let target = root.join(&key);
    if target.exists()
        && let Err(error) = verify(&target, &key)
    {
        let leases = root.join("leases").join(&key);
        if leases.exists()
            && fs::read_dir(&leases)
                .map_err(|error| error.to_string())?
                .next()
                .is_some()
        {
            return Err(format!(
                "corrupt leased cache {key}: {error}; reconcile its recorded guest leases before rebuilding"
            ));
        }

        if let Ok(lease) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(target.join("lease"))
        {
            lease.try_lock().map_err(|_|format!("corrupt active Alpine cache {key}: {error}; stop its lease holders before rebuilding"))?;
        }
        let quarantine = root.join(format!("{key}.quarantine-{}", uuid::Uuid::new_v4()));
        fs::rename(&target, &quarantine).map_err(|error| error.to_string())?;
        sync(&root)?;
    }
    if !target.exists() {
        let building = root.join(format!(".build-{key}-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&building).map_err(|error| error.to_string())?;
        fs::set_permissions(&building, fs::Permissions::from_mode(0o700))
            .map_err(|error| error.to_string())?;
        let result = build(config, &building);
        if let Err(error) = result {
            let _ = fs::remove_dir_all(&building);
            return Err(error);
        }
        let mut files = BTreeMap::new();
        for name in [
            "baseline.qcow2",
            "packages.txt",
            "kernel-command-line.txt",
            "preparation.json",
        ] {
            let path = building.join(name);
            files.insert(name.to_owned(), hash(&path, false)?);
            fs::set_permissions(&path, fs::Permissions::from_mode(0o400))
                .map_err(|error| error.to_string())?;
            sync(&path)?;
        }
        write(
            &building.join("manifest.json"),
            &serde_json::to_vec(&Manifest {
                schema_version: 1,
                key: key.clone(),
                files,
            })
            .map_err(|error| error.to_string())?,
        )?;
        write(&building.join("lease"), b"")?;
        for name in ["manifest.json", "lease"] {
            fs::set_permissions(building.join(name), fs::Permissions::from_mode(0o400))
                .map_err(|error| error.to_string())?;
            sync(&building.join(name))?;
        }
        sync(&building)?;
        fs::rename(&building, &target).map_err(|error| error.to_string())?;
        sync(&root)?;
    }
    verify(&target, &key)?;
    let lease = File::open(target.join("lease")).map_err(|error| error.to_string())?;
    lease.lock_shared().map_err(|error| error.to_string())?;
    Ok(Baseline {
        key,
        disk: target.join("baseline.qcow2"),
        lease,
    })
}
pub(super) fn verify(directory: &Path, key: &str) -> Result<(), String> {
    if fs::symlink_metadata(directory)
        .map_err(|error| error.to_string())?
        .is_symlink()
    {
        return Err("cache directory is a symlink".into());
    }
    for name in ["manifest.json", "lease"] {
        let metadata =
            fs::symlink_metadata(directory.join(name)).map_err(|error| error.to_string())?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o222 != 0 {
            return Err(format!("invalid immutable cache {name}"));
        }
    }
    let manifest: Manifest = serde_json::from_reader(
        File::open(directory.join("manifest.json")).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    if manifest.schema_version != 1 || manifest.key != key || manifest.files.len() != 4 {
        return Err("invalid cache manifest".into());
    }
    for name in [
        "baseline.qcow2",
        "packages.txt",
        "kernel-command-line.txt",
        "preparation.json",
    ] {
        let path = directory.join(name);
        let meta = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if !meta.is_file()
            || meta.permissions().mode() & 0o222 != 0
            || manifest.files.get(name) != Some(&hash(&path, false)?)
        {
            return Err(format!("invalid cached {name}"));
        }
    }
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "invalid cache filename")?;
        if !manifest.files.contains_key(&name)
            && !matches!(name.as_str(), "manifest.json" | "lease")
        {
            return Err("unmanifested cache file".into());
        }
    }
    Ok(())
}
fn download(url: &str, destination: &Path) -> Result<(), String> {
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(u64::from(timeout_seconds(
            300,
        )?)))
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(url)
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(|error| error.to_string())?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(destination)
        .map_err(|error| error.to_string())?;
    std::io::copy(&mut response, &mut file)
        .and_then(|_| file.sync_all())
        .map_err(|error| error.to_string())?;
    Ok(())
}
/// Build one private Alpine baseline candidate before atomic publication.
///
/// # Parameters
/// - `config`: resolved provider configuration.
/// - `directory`: private staging directory for the candidate baseline.
fn build(config: &ProviderConfiguration, directory: &Path) -> Result<(), String> {
    let _deadline = PreparationDeadline::new(config.preparation_timeout_seconds);
    let parts: Vec<_> = config.release.split('.').collect();
    if parts.len() != 3
        || !parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err("unsupported Alpine release identity".into());
    }
    for package in &config.packages {
        if !package
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            || !package.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-' | b'_')
            })
        {
            return Err("invalid preparation package".into());
        }
    }
    let build = directory.join("work");
    fs::create_dir(&build).map_err(|error| error.to_string())?;
    let image = build.join("image.qcow2");
    download(&config.image_url, &image)?;
    if hash(&image, true)? != config.image_sha512 {
        return Err("Alpine image SHA-512 mismatch".into());
    }
    let baseline = directory.join("baseline.qcow2");
    run(
        config,
        "qemu-img",
        &["convert", "-O", "qcow2", text(&image)?, text(&baseline)?],
    )?;
    run(
        config,
        "qemu-img",
        &["resize", text(&baseline)?, &format!("{}G", config.disk_gib)],
    )?;
    let root = run(
        config,
        "guestfish",
        &["--ro", "-a", text(&baseline)?, "-i", "inspect-os"],
    )?;
    if root.trim() != "/dev/sda" {
        return Err("unsupported Alpine image layout; expected whole-disk ext4 root".into());
    }
    run(
        config,
        "guestfish",
        &[
            "-a",
            text(&baseline)?,
            "run",
            ":",
            "e2fsck-f",
            "/dev/sda",
            ":",
            "resize2fs",
            "/dev/sda",
        ],
    )?;
    let keys = build.join("keys.tar");
    run(
        config,
        "guestfish",
        &[
            "--ro",
            "-a",
            text(&baseline)?,
            "-i",
            "tar-out",
            "/etc/apk/keys",
            text(&keys)?,
        ],
    )?;
    let keydir = build.join("keys");
    fs::create_dir(&keydir).map_err(|error| error.to_string())?;
    tar::Archive::new(File::open(&keys).map_err(|error| error.to_string())?)
        .unpack(&keydir)
        .map_err(|error| error.to_string())?;
    let mirror = format!(
        "https://dl-cdn.alpinelinux.org/alpine/v{}.{}/main",
        parts[0], parts[1]
    );
    let apk = build.join("apk.apk");
    download(
        &format!("{mirror}/x86_64/apk-tools-static-{APK_VERSION}.apk"),
        &apk,
    )?;
    let mut archive = tar::Archive::new(flate2::read::MultiGzDecoder::new(
        File::open(&apk).map_err(|error| error.to_string())?,
    ));
    archive.set_ignore_zeros(true);
    let helper = build.join("apk.static");
    let mut found = false;
    for entry in archive.entries().map_err(|error| error.to_string())? {
        let mut entry = entry.map_err(|error| error.to_string())?;
        if entry.path().map_err(|error| error.to_string())?.as_ref() == Path::new("sbin/apk.static")
        {
            let mut file = File::create(&helper).map_err(|error| error.to_string())?;
            std::io::copy(&mut entry, &mut file).map_err(|error| error.to_string())?;
            found = true;
            break;
        }
    }
    if !found {
        return Err("Alpine static package helper is missing".into());
    }
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700))
        .map_err(|error| error.to_string())?;
    let repositories = build.join("repositories");
    write(&repositories, format!("{mirror}\n").as_bytes())?;
    let packages = build.join("packages");
    let apkroot = build.join("apk-root");
    for path in [&packages, &apkroot] {
        fs::create_dir(path).map_err(|error| error.to_string())?;
    }
    let mut args = vec![
        "--root",
        text(&apkroot)?,
        "--keys-dir",
        text(&keydir)?,
        "--repositories-file",
        text(&repositories)?,
        "--cache-dir",
        text(&packages)?,
        "fetch",
        "--recursive",
        "--output",
        text(&packages)?,
        "bash",
        "busybox-suid",
    ];
    args.extend(config.packages.iter().map(String::as_str));
    run(config, text(&helper)?, &args)?;
    let mut hashes = BTreeMap::new();
    for entry in fs::read_dir(&packages).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        hashes.insert(
            entry.file_name().to_string_lossy().to_string(),
            hash(&entry.path(), false)?,
        );
    }
    let policy = build.join("kernel.sh");
    write(&policy, POLICY.as_bytes())?;
    run(
        config,
        "guestfish",
        &[
            "-a",
            text(&baseline)?,
            "-i",
            "copy-in",
            text(&packages)?,
            "/tmp",
            ":",
            "upload",
            text(&policy)?,
            "/tmp/thot-kernel.sh",
            ":",
            "sh",
            r#"set -eu; apk --no-network add /tmp/packages/*.apk; mkdir -p /var/lib/thot-preparation; sh /tmp/thot-kernel.sh; command -v bash; command -v awk; apk info -v > /var/lib/thot-preparation/packages.txt; rm -rf /tmp/packages /tmp/thot-kernel.sh; mkdir -p /etc/cloud/cloud.cfg.d; printf 'datasource_list: [NoCloud]\nnetwork: {config: enabled}\n' > /etc/cloud/cloud.cfg.d/90-thot.cfg; cloud-init clean --logs"#,
        ],
    )?;
    for (guest, host) in [
        ("/var/lib/thot-preparation/packages.txt", "packages.txt"),
        (
            "/var/lib/thot-preparation/kernel-command-line.txt",
            "kernel-command-line.txt",
        ),
    ] {
        let output = run(
            config,
            "guestfish",
            &["--ro", "-a", text(&baseline)?, "-i", "cat", guest],
        )?;
        write(&directory.join(host), output.as_bytes())?;
    }
    write(&directory.join("preparation.json"),&serde_json::to_vec(&serde_json::json!({"mirror":mirror,"packages":hashes,"apk_static_sha256":hash(&helper,false)?,"image_sha512":config.image_sha512,"boot_policy":"no-kvmapf","build":config.build})).map_err(|error|error.to_string())?)?;
    fs::remove_dir_all(&build).map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    /// Create a provider configuration that uses the supplied guest agent fixture.
    ///
    /// # Parameters
    /// - `agent`: path to a minimal test ELF agent.
    fn config(agent: PathBuf) -> ProviderConfiguration {
        ProviderConfiguration {
            kind: thot_core::sandbox_contracts::ProviderKind::KvmAlpine,
            provider_settings: thot_core::sandbox_contracts::provider::ProviderSettings::Alpine {
                no_kvmapf: true,
            },
            image_url: "https://example.invalid/image.qcow2".into(),
            image_sha512: "a".repeat(128),
            release: "3.24.1".into(),
            cpus: 1,
            memory_mib: 512,
            disk_gib: 8,
            packages: vec!["bash".into()],
            agent_sha256: hash(&agent, false).unwrap(),
            agent,
            build: "test".into(),
            host_timeout_seconds: 30,
            preparation_timeout_seconds: 30,
            guest_boot_timeout_seconds: 30,
            guest_network: thot_core::sandbox_contracts::provider::GuestNetwork::Disabled,
            firmware: "bios".into(),
            input_mode: "transfer".into(),
            allow_sharing: false,
            network_mappings: Default::default(),
            preparation_scripts: Vec::new(),
            files: Default::default(),
        }
    }
    /// Create a temporary cache root, executable agent, and matching provider configuration.
    ///
    /// # Parameters
    /// This test helper does not accept parameters.
    fn fixture() -> (PathBuf, ProviderConfiguration) {
        let root = std::env::temp_dir().join(format!("thot-alpine-cache-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let mut bytes = vec![0u8; 120];
        bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        bytes[18] = 62;
        bytes[32] = 64;
        bytes[54] = 56;
        bytes[56] = 1;
        let agent = root.join("agent");
        fs::write(&agent, bytes).unwrap();
        let config = config(agent);
        (root, config)
    }
    #[test]
    fn cache_identity_tracks_image_preparation_agent_and_build() {
        let (root, config) = fixture();
        let expected = key(&config).unwrap();
        for change in 0..4 {
            let mut changed = config.clone();
            match change {
                0 => changed.image_sha512 = "b".repeat(128),
                1 => changed.packages.push("gawk".into()),
                2 => changed.agent_sha256 = "b".repeat(64),
                _ => changed.build = "new".into(),
            }
            assert_ne!(expected, key(&changed).unwrap());
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn cache_reuse_verifies_every_digest_and_rejects_corruption_under_lease() {
        let (root, config) = fixture();
        let key = key(&config).unwrap();
        let path = root.join("alpine").join(&key);
        fs::create_dir_all(&path).unwrap();
        let mut files = BTreeMap::new();
        for name in [
            "baseline.qcow2",
            "packages.txt",
            "kernel-command-line.txt",
            "preparation.json",
        ] {
            fs::write(path.join(name), name).unwrap();
            fs::set_permissions(path.join(name), fs::Permissions::from_mode(0o400)).unwrap();
            files.insert(name.to_owned(), hash(&path.join(name), false).unwrap());
        }
        fs::write(
            path.join("manifest.json"),
            serde_json::to_vec(&Manifest {
                schema_version: 1,
                key: key.clone(),
                files,
            })
            .unwrap(),
        )
        .unwrap();
        fs::write(path.join("lease"), b"").unwrap();
        for name in ["manifest.json", "lease"] {
            fs::set_permissions(path.join(name), fs::Permissions::from_mode(0o400)).unwrap();
        }
        let baseline = prepare(&config, &root).unwrap();
        assert_eq!(baseline.key, key);
        let packages = path.join("packages.txt");
        fs::set_permissions(&packages, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&packages, b"corrupt").unwrap();
        fs::set_permissions(&packages, fs::Permissions::from_mode(0o400)).unwrap();
        assert!(
            prepare(&config, &root)
                .err()
                .unwrap()
                .contains("corrupt active")
        );
        assert!(path.exists());
        drop(baseline);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn preparation_deadline_stops_host_commands_and_dynamic_agents_are_rejected() {
        let (root, mut config) = fixture();
        let _deadline = PreparationDeadline::new(0);
        assert!(run(&config, "true", &[]).unwrap_err().contains("deadline"));
        let mut bytes = fs::read(&config.agent).unwrap();
        bytes[64] = 3;
        fs::write(&config.agent, bytes).unwrap();
        config.agent_sha256 = hash(&config.agent, false).unwrap();
        assert!(
            verify_agent(&config)
                .unwrap_err()
                .contains("dynamic interpreter")
        );
        fs::remove_dir_all(root).unwrap();
    }
}
