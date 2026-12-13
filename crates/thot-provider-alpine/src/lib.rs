//! Unprivileged Alpine image preparation and isolated guest lifecycle.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
mod cache;
mod guest;
pub mod transfer;
mod vsock;
use sha2::{Digest, Sha256, Sha512};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::Command,
};
use thot_core::sandbox_contracts::provider::*;
pub struct AlpineProvider;
thread_local! { static PREPARATION_DEADLINE:std::cell::Cell<Option<std::time::Instant>>=const {std::cell::Cell::new(None)}; }
pub(crate) struct PreparationDeadline(Option<std::time::Instant>);
impl PreparationDeadline {
    fn new(seconds: u32) -> Self {
        Self(PREPARATION_DEADLINE.replace(Some(
            std::time::Instant::now() + std::time::Duration::from_secs(u64::from(seconds)),
        )))
    }
}
impl Drop for PreparationDeadline {
    fn drop(&mut self) {
        PREPARATION_DEADLINE.set(self.0);
    }
}
pub(crate) fn timeout_seconds(requested: u32) -> Result<u32, String> {
    if let Some(deadline) = PREPARATION_DEADLINE.get() {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err("Alpine preparation deadline exceeded".into());
        }
        return Ok(requested.min(remaining.as_secs().max(1) as u32));
    }
    Ok(requested)
}

impl SandboxProvider for AlpineProvider {
    /// Check that the host and Alpine configuration satisfy provider requirements.
    ///
    /// # Parameters
    /// - `self`: Alpine provider implementation.
    /// - `config`: resolved provider configuration.
    /// - `cache`: shared immutable cache root.
    fn preflight(&self, config: &ProviderConfiguration, cache: &Path) -> Result<(), String> {
        config.validate()?;
        if config.kind != thot_core::sandbox_contracts::ProviderKind::KvmAlpine {
            return Err("AlpineProvider cannot serve a non-Alpine platform".into());
        }
        if config.firmware != "bios"
            || config.input_mode != "transfer"
            || config.allow_sharing
            || !config.network_mappings.is_empty()
            || config.network_default != "disconnected"
            || !config.preparation_scripts.is_empty()
        {
            return Err("AlpineProvider does not implement the selected firmware, sharing, network mapping, or preparation scripts".into());
        }
        if config.student_network {
            return Err(
                "platform.network.student_tests: this Alpine provider requires deny".into(),
            );
        }
        if std::env::consts::OS != "linux" || unsafe { libc::geteuid() } == 0 {
            return Err(
                "Alpine requires an ordinary Linux user with KVM and qemu:///session access".into(),
            );
        }
        for path in ["/dev/kvm", "/dev/vhost-vsock"] {
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|error| {
                    format!("{path}: {error}; configure user KVM/VSOCK access and log in again")
                })?;
        }
        let listener = vsock::vsock_listener(0)?;
        drop(listener);
        for program in [
            "qemu-img",
            "virsh",
            "virt-install",
            "cloud-localds",
            "guestfish",
            "timeout",
        ] {
            run(
                config,
                program,
                &[if program == "cloud-localds" {
                    "--help"
                } else {
                    "--version"
                }],
            )?;
        }
        run(config, "virsh", &["-c", "qemu:///session", "list", "--all"])?;
        let capabilities = run(config, "virsh", &["-c", "qemu:///session", "capabilities"])?;
        if !capabilities.contains("type='kvm'") && !capabilities.contains("type=\"kvm\"") {
            return Err(
                "qemu:///session has no KVM capability; configure unprivileged libvirt access"
                    .into(),
            );
        }
        let memory = fs::read_to_string("/proc/meminfo").map_err(|error| error.to_string())?;
        let available = memory
            .lines()
            .find_map(|line| {
                line.strip_prefix("MemAvailable:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
            .ok_or("cannot determine available memory")?;
        if available < u64::from(config.memory_mib.max(1280).saturating_add(512)) * 1024 {
            return Err(
                "insufficient available RAM for the guest and preparation appliance".into(),
            );
        }
        let cpus = std::thread::available_parallelism()
            .map_err(|error| error.to_string())?
            .get();
        if config.cpus == 0 || config.cpus as usize > cpus || config.disk_gib < 4 {
            return Err("unsupported Alpine CPU or disk capacity".into());
        }
        check_space(cache, u64::from(config.disk_gib) * 1024 * 1024 * 1024)?;
        verify_agent(config)?;
        Ok(())
    }
    /// Prepare or reuse the immutable Alpine baseline.
    ///
    /// # Parameters
    /// - `self`: Alpine provider implementation.
    /// - `config`: resolved provider configuration.
    /// - `cache`: shared immutable cache root.
    /// - `context`: run runtime and cancellation signal for temporary resources.
    /// - `_ownership`: durable journal for provider-owned resources.
    fn prepare(
        &self,
        config: &ProviderConfiguration,
        cache: &Path,
        context: &PreparationContext,
        _ownership: &mut dyn Ownership,
    ) -> Result<Baseline, String> {
        config.validate()?;
        if context.cancel.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("Alpine preparation cancelled before cache work".into());
        }
        cache::prepare(config, cache)
    }
    /// Reconcile an Alpine resource from the run ownership manifest.
    ///
    /// # Parameters
    /// - `self`: Alpine provider implementation.
    /// - `config`: frozen provider configuration.
    /// - `resource`: exact owned resource identity.
    /// - `run`: owning run directory.
    /// - `cache`: shared immutable cache root.
    /// - `ownership`: durable resource journal interface.
    fn reconcile(
        &self,
        config: &ProviderConfiguration,
        resource: &OwnedResource,
        run: &Path,
        cache: &Path,
        ownership: &mut dyn Ownership,
    ) -> Result<(), String> {
        guest::reconcile(config, resource, run, cache, ownership)
    }
    /// Create one disposable Alpine student environment.
    ///
    /// # Parameters
    /// - `self`: Alpine provider implementation.
    /// - `config`: resolved provider configuration.
    /// - `baseline`: verified reusable baseline.
    /// - `request`: student and run identity, runtime, and cancellation signal.
    /// - `ownership`: durable resource journal interface.
    fn create_student(
        &self,
        config: &ProviderConfiguration,
        baseline: &Baseline,
        request: &StudentEnvironment,
        ownership: &mut dyn Ownership,
    ) -> Result<Box<dyn Guest>, String> {
        guest::create(config, baseline, request, ownership)
    }
}
/// Run a bounded host command using Alpine's unprivileged libvirt environment.
///
/// # Parameters
/// - `config`: resolved provider configuration containing the host command timeout.
/// - `program`: executable name to invoke through `timeout`.
/// - `args`: arguments passed literally to the executable.
pub(crate) fn run(
    config: &ProviderConfiguration,
    program: &str,
    args: &[&str],
) -> Result<String, String> {
    let output = Command::new("timeout")
        .args([
            "--kill-after=5s",
            &timeout_seconds(config.host_timeout_seconds)?.to_string(),
            program,
        ])
        .args(args)
        .env("LIBVIRT_DEFAULT_URI", "qemu:///session")
        .env("LIBGUESTFS_BACKEND", "direct")
        .env("LIBGUESTFS_MEMSIZE", "1280")
        .env("LIBGUESTFS_BACKEND_SETTINGS", "force_tcg=false")
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program}: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}
pub(crate) fn text(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or("provider path is not UTF-8".into())
}
pub(crate) fn hash(path: &Path, sha512: bool) -> Result<String, String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    if sha512 {
        let mut digest = Sha512::new();
        std::io::copy(&mut file, &mut digest).map_err(|error| error.to_string())?;
        Ok(format!("{:x}", digest.finalize()))
    } else {
        let mut digest = Sha256::new();
        std::io::copy(&mut file, &mut digest).map_err(|error| error.to_string())?;
        Ok(format!("{:x}", digest.finalize()))
    }
}
/// Verify that the installed Alpine guest agent matches its frozen digest.
///
/// # Parameters
/// - `config`: resolved provider configuration containing agent path and SHA-256.
pub(crate) fn verify_agent(config: &ProviderConfiguration) -> Result<(), String> {
    if hash(&config.agent, false)? != config.agent_sha256 {
        return Err("guest agent SHA-256 mismatch".into());
    }
    let mut header = [0u8; 64];
    File::open(&config.agent)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|error| error.to_string())?;
    if &header[..7] != b"\x7fELF\x02\x01\x01" {
        return Err("guest agent must be a static Linux x86-64 ELF".into());
    }
    if u16::from_le_bytes([header[18], header[19]]) != 62 {
        return Err("guest agent must target x86-64".into());
    }
    let offset = u64::from_le_bytes(header[32..40].try_into().unwrap());
    let count = u16::from_le_bytes(header[56..58].try_into().unwrap());
    let size = u16::from_le_bytes(header[54..56].try_into().unwrap());
    let mut file = File::open(&config.agent).map_err(|error| error.to_string())?;
    if size != 56
        || count == 0
        || count > 128
        || offset
            .checked_add(u64::from(count) * 56)
            .is_none_or(|end| end > file.metadata().map(|meta| meta.len()).unwrap_or(0))
    {
        return Err("invalid guest agent ELF program headers".into());
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| error.to_string())?;
    for _ in 0..count {
        let mut program = [0u8; 56];
        file.read_exact(&mut program)
            .map_err(|error| error.to_string())?;
        if u32::from_le_bytes(program[..4].try_into().unwrap()) == 3 {
            return Err(
                "guest agent has a dynamic interpreter; install the static musl build".into(),
            );
        }
    }
    Ok(())
}
pub(crate) fn sync(path: &Path) -> Result<(), String> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())
}
pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temp = path.with_extension(format!("partial-{}", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temp)
        .map_err(|error| error.to_string())?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| error.to_string())?;
    fs::rename(&temp, path).map_err(|error| error.to_string())?;
    sync(path.parent().unwrap())
}
pub(crate) fn check_space(path: &Path, bytes: u64) -> Result<(), String> {
    let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|error| error.to_string())?;
    let mut info = std::mem::MaybeUninit::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let info = unsafe { info.assume_init() };
    if info.f_bavail.saturating_mul(info.f_frsize) < bytes {
        return Err("insufficient free disk space for Alpine staging and overlays".into());
    }
    Ok(())
}
