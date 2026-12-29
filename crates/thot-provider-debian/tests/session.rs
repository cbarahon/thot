//! Purpose: Exercise cold/warm Debian preparation and owned guest sessions on a KVM host.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use thot_core::{
    on_demand::RelativePath,
    run_files::FileReference,
    sandbox_contracts::{ProviderKind, provider::*},
};
use thot_provider_debian::DebianProvider;
use thot_provider_kvm::resources::{KvmBaseline, KvmResource};

struct RecordedOwnership {
    resources: Vec<OwnedResource>,
    path: PathBuf,
}

impl Ownership for RecordedOwnership {
    /// Record every resource transition emitted by the provider test.
    ///
    /// # Parameters
    /// - `self`: in-memory test journal.
    /// - `resource`: verified resource state emitted by the provider.
    fn commit(&mut self, resource: &OwnedResource) -> Result<(), String> {
        self.resources.push(resource.clone());
        let temporary = self.path.with_extension("json.pending");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        serde_json::to_writer(&mut file, &self.resources).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        fs::rename(temporary, &self.path).map_err(|error| error.to_string())?;
        fs::File::open(
            self.path
                .parent()
                .ok_or("ownership journal has no parent")?,
        )
        .and_then(|directory| directory.sync_all())
        .map_err(|error| error.to_string())?;
        Ok(())
    }
}

/// Verify cold and warm Debian baseline preparation, guest authentication, and cleanup.
///
/// Run explicitly with `cargo test -p thot-provider-debian --test session -- --ignored`
/// on an authorized Linux KVM host. Set `THOT_DEBIAN_AGENT` to the static Debian agent
/// executable and `THOT_DEBIAN_TEST_DISK_GIB` to the safe host-specific sparse disk cap.
#[test]
#[ignore = "requires an authorized Linux KVM host and a built static Debian agent"]
fn debian_cold_warm_preparation_and_authenticated_guest_session() {
    run_session_qualification().unwrap();
}

/// Perform the host qualification using the full example package and script set.
///
/// # Returns
/// An error containing the first failed preflight, preparation, session, or cleanup step.
fn run_session_qualification() -> Result<(), String> {
    let agent = std::env::var_os("THOT_DEBIAN_AGENT")
        .map(PathBuf::from)
        .ok_or("set THOT_DEBIAN_AGENT to the static thot-debian-agent path")?;
    let cache = std::env::var_os("THOT_DEBIAN_TEST_CACHE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache/thot")))
        .ok_or("cannot resolve the user's Thot cache directory")?;
    let disk_gib = std::env::var("THOT_DEBIAN_TEST_DISK_GIB")
        .unwrap_or_else(|_| "32".into())
        .parse::<u32>()
        .map_err(|error| error.to_string())?;
    if disk_gib < 24 {
        return Err("test disk cap must be at least 24 GiB for the full Debian tool set".into());
    }
    let agent_sha256 = thot_provider_kvm::hash(&agent, false)?;
    let builtin = include_bytes!("../../../deploy/native/debian-libvirt.sh").to_vec();
    let smoke = include_bytes!(
        "../../../examples/ova-screening-kvm-debian/definition/extern/preparation/prepare-disk-inspection.sh"
    )
    .to_vec();
    let run_id = format!("host-smoke-{}", uuid::Uuid::new_v4().simple());
    let run = cache.join("qualification-runs").join(&run_id);
    let config = ProviderConfiguration {
        kind: ProviderKind::KvmDebian,
        provider_settings: ProviderSettings::Debian {
            nested_libvirt: true,
        },
        image: Some(thot_core::sandbox_contracts::provider::ResolvedImage {
            url: "https://cloud.debian.org/images/cloud/trixie/20261130-2678/debian-13-genericcloud-amd64-20261130-2678.qcow2".into(),
            version: "test".into(),
            sha512: "f5bb8e84eb2b99de53f38b2cfaad68364bdcebace3007235c367678f03b628d18b09fc20ee214c25c85a6f3e6eb4cdb68fce9978337e8939ca1f35d76ecf8407".into(),
            source: thot_core::sandbox_contracts::provider::ImageSource::ProjectUrl,
            notice: None,
        }),
        cpus: 2,
        memory_mib: 4096,
        disk_gib,
        packages: vec![
            "bash", "ca-certificates", "cloud-init", "dbus", "fonts-dejavu-core",
            "guestfish", "guestfs-tools", "iproute2", "kmod", "libguestfs-tools",
            "libguestfs-xfs", "libhivex-bin", "libvirt-clients", "libvirt-daemon-system",
            "ovmf", "polkitd", "python3", "python3-pil", "qemu-system-x86", "qemu-utils",
            "tesseract-ocr", "tesseract-ocr-cat", "tesseract-ocr-eng", "tesseract-ocr-spa",
            "virtinst",
        ].into_iter().map(str::to_owned).collect(),
        agent,
        agent_sha256,
        build: env!("CARGO_PKG_VERSION").into(),
        host_timeout_seconds: 300,
        preparation_timeout_seconds: 1800,
        guest_boot_timeout_seconds: 240,
        guest_network: thot_core::sandbox_contracts::provider::GuestNetwork::Disabled,
        firmware: "bios".into(),
        input_mode: "share".into(),
        allow_sharing: true,
        network_mappings: BTreeMap::new(),
                preparation_scripts: vec![
            frozen_script(&run, "builtin/debian-libvirt.sh", 180, &builtin)?,
            frozen_script(
                &run,
                "definition/extern/preparation/prepare-disk-inspection.sh",
                600,
                &smoke,
            )?,
        ],
        files: run.clone(),
    };
    config.validate()?;
    let provider = DebianProvider;
    provider.preflight(&config, &cache)?;

    println!("qualification run_id={run_id}");
    let runtime = run.join("runtime");
    fs::create_dir_all(&runtime).map_err(|error| error.to_string())?;
    let context = PreparationContext {
        run_id: run_id.clone(),
        project_id: "ova-screening-qualification".into(),
        platform_id: "ova-screening".into(),
        run_runtime: runtime.clone(),
        cancel: Arc::new(AtomicBool::new(false)),
    };
    let mut ownership = RecordedOwnership {
        resources: Vec::new(),
        path: runtime.join("qualification-ownership.json"),
    };
    let cold = provider.prepare(&config, &cache, &context, &mut ownership)?;
    if baseline_virtual_size(&cold)? != u64::from(disk_gib) * 1024 * 1024 * 1024 {
        return Err("cold Debian baseline has the wrong virtual disk size".into());
    }
    let cold_key = cold.key.clone();
    let preparation = fs::read(
        cold.details::<KvmBaseline>()?
            .disk
            .parent()
            .ok_or("cold baseline cache path has no parent")?
            .join("preparation.json"),
    )
    .map_err(|error| error.to_string())?;
    let preparation: serde_json::Value =
        serde_json::from_slice(&preparation).map_err(|error| error.to_string())?;
    let versions = preparation["package_versions"]
        .as_array()
        .ok_or("preparation package versions are missing")?;
    let scripts = preparation["scripts"]
        .as_array()
        .ok_or("preparation script outcomes are missing")?;
    if versions.is_empty() || scripts.len() != 2 {
        return Err("preparation record is missing package versions or script results".into());
    }
    verify_baseline_sanitation(&cold.details::<KvmBaseline>()?.disk)?;
    println!(
        "cold baseline key={} disk_gib={} installed_packages={} script_statuses={:?}",
        cold.key,
        disk_gib,
        versions.len(),
        scripts
            .iter()
            .map(|script| (script["path"].as_str(), script["exit_code"].clone()))
            .collect::<Vec<_>>()
    );
    drop(cold);

    let warm = provider.prepare(&config, &cache, &context, &mut ownership)?;
    if warm.key != cold_key {
        return Err("warm baseline did not reuse the cold cache identity".into());
    }
    let request = StudentEnvironment {
        cancel: context.cancel.clone(),
        run_id,
        project_id: context.project_id.clone(),
        platform_id: context.platform_id.clone(),
        student_id: "host-qualification".into(),
        runtime: runtime.clone(),
    };
    let mut guest = provider.create_student(&config, &warm, &request, &mut ownership)?;
    let resource = ownership
        .resources
        .iter()
        .find(|resource| resource.student_id == request.student_id)
        .cloned()
        .ok_or("guest ownership was not journaled")?;
    let owned: KvmResource = resource.details()?;
    let inspection = (|| {
        if !guest.capabilities().iter().any(|capability| {
            capability.id == "module.native-args-context" && capability.version >= 1
        }) {
            return Err("Debian guest authenticated without native module capability".to_owned());
        }
        if fs::metadata(owned.seed.resolve(&run))
            .map_err(|error| error.to_string())?
            .len()
            > 512 * 1024
        {
            return Err("Debian guest seed unexpectedly embeds large per-clone payloads".into());
        }
        let xml = Command::new("virsh")
            .args(["-c", "qemu:///session", "dumpxml", &resource.uuid])
            .output()
            .map_err(|error| error.to_string())?;
        if !xml.status.success() {
            return Err(String::from_utf8_lossy(&xml.stderr).into_owned());
        }
        let xml = String::from_utf8_lossy(&xml.stdout);
        if xml.contains("<interface")
            || !xml.contains("host-passthrough")
            || !xml.contains("<vsock")
        {
            return Err(
                "Debian outer guest did not enforce network denial or required KVM/VSOCK settings"
                    .into(),
            );
        }
        Ok(())
    })();
    let cleanup = guest
        .detach_inputs(std::time::Instant::now() + Duration::from_secs(30))
        .and_then(|()| guest.close(&mut ownership));
    inspection?;
    cleanup?;
    if ownership
        .resources
        .last()
        .map(|resource| resource.state.as_str())
        != Some("removed")
    {
        return Err("provider did not acknowledge owned guest cleanup".into());
    }
    if owned
        .overlay
        .resolve(&run)
        .parent()
        .is_some_and(|directory| directory.exists())
        || runtime.join("shares").join(&resource.uuid).exists()
    {
        return Err("guest cleanup left an owned overlay or input share behind".into());
    }
    let lease_record = cache
        .join("debian/leases")
        .join(&owned.cache_key)
        .join(format!("{}.json", resource.uuid));
    if lease_record.exists() {
        return Err("guest cleanup left its per-guest cache lease behind".into());
    }
    let domains = Command::new("virsh")
        .args(["-c", "qemu:///session", "list", "--all", "--name"])
        .output()
        .map_err(|error| error.to_string())?;
    if !domains.status.success()
        || String::from_utf8_lossy(&domains.stdout)
            .lines()
            .any(|domain| domain.trim() == owned.domain)
    {
        return Err("guest cleanup left its libvirt domain behind".into());
    }
    let pools = Command::new("virsh")
        .args(["-c", "qemu:///session", "pool-list", "--all", "--name"])
        .output()
        .map_err(|error| error.to_string())?;
    if !pools.status.success()
        || String::from_utf8_lossy(&pools.stdout)
            .lines()
            .any(|pool| pool.trim() == resource.uuid)
    {
        return Err("guest cleanup left its libvirt storage pool behind".into());
    }
    fs::remove_dir_all(&run).map_err(|error| error.to_string())?;
    Ok(())
}

/// Save a preparation script in the run and describe it as the plan does.
///
/// # Parameters
/// - `run`: folder that keeps the scripts.
/// - `path`: stable script identity recorded in the preparation result.
/// - `timeout_seconds`: maximum per-script execution duration.
/// - `content`: exact script contents included in the baseline cache key.
fn frozen_script(
    run: &Path,
    path: &str,
    timeout_seconds: u32,
    content: &[u8],
) -> Result<FrozenPreparationScript, String> {
    let file: RelativePath = format!("files/{path}").try_into()?;
    let saved = file.resolve(run);
    fs::create_dir_all(saved.parent().ok_or("script path has no parent")?)
        .and_then(|()| fs::write(&saved, content))
        .map_err(|error| error.to_string())?;
    Ok(FrozenPreparationScript {
        path: path.into(),
        timeout_seconds,
        content: FileReference::new(file, content),
        origin: path.to_owned().try_into()?,
    })
}

/// Return the virtual capacity reported by `qemu-img` for an immutable baseline.
///
/// # Parameters
/// - `baseline`: cached provider baseline whose capacity must match the test profile.
fn baseline_virtual_size(baseline: &Baseline) -> Result<u64, String> {
    let output = Command::new("qemu-img")
        .args(["info", "--output=json"])
        .arg(&baseline.details::<KvmBaseline>()?.disk)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let info: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())?;
    info["virtual-size"]
        .as_u64()
        .ok_or_else(|| "QCOW2 virtual size missing".into())
}

/// Verify that the published image has no per-run credentials or preparation residue.
///
/// # Parameters
/// - `image`: immutable baseline whose guest filesystem is inspected read-only.
fn verify_baseline_sanitation(image: &std::path::Path) -> Result<(), String> {
    let list = |path: &str| -> Result<String, String> {
        let output = Command::new("virt-ls")
            .args(["-a"])
            .arg(image)
            .arg(path)
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let etc = list("/etc")?;
    if etc
        .lines()
        .any(|entry| matches!(entry.trim(), "thot-agent-token" | "thot-agent.env"))
    {
        return Err("published baseline retained per-run agent credentials".into());
    }
    let temporary_files = list("/tmp")?;
    if temporary_files
        .lines()
        .any(|entry| entry.trim().starts_with("thot-preparation-"))
    {
        return Err("published baseline retained a temporary preparation script".into());
    }
    let var_lib = list("/var/lib")?;
    if var_lib.lines().any(|entry| entry.trim() == "cloud") {
        return Err("published baseline retained cloud-init instance identity".into());
    }
    let machine_id = Command::new("virt-cat")
        .args(["-a"])
        .arg(image)
        .arg("/etc/machine-id")
        .output()
        .map_err(|error| error.to_string())?;
    if !machine_id.status.success() || !machine_id.stdout.is_empty() {
        return Err("published baseline retained its machine identity".into());
    }
    Ok(())
}
