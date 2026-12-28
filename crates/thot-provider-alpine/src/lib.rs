//! Purpose: Prepare Alpine-specific baselines and dispatch shared KVM guest operations.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
mod cache;
mod images;
use std::{
    fs::{self, OpenOptions},
    path::Path,
    process::Command,
};
use thot_core::{sandbox_contracts::provider::*, sandbox_protocol::StepError};
pub use thot_provider_kvm::transfer;
pub(crate) use thot_provider_kvm::{check_space, hash, sync, text, verify_agent, write};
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
    /// Choose the image of a run. See the trait.
    fn resolve_image(
        &self,
        request: &ImageRequest<'_>,
        cache: &Path,
        deadline: std::time::Instant,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<ResolvedImage, String> {
        images::resolve(request, cache, deadline, cancel)
    }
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
            || !config.network_mappings.is_empty()
            || matches!(&config.guest_network, thot_core::sandbox_contracts::provider::GuestNetwork::Isolated { name } if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)))
            || !config.preparation_scripts.is_empty()
        {
            return Err("AlpineProvider does not implement the selected firmware, sharing, network mapping, or preparation scripts".into());
        }
        if std::env::consts::OS != "linux" || unsafe { libc::geteuid() } == 0 {
            return Err(
                "Alpine requires an ordinary Linux user with KVM and qemu:///session access".into(),
            );
        }
        thot_provider_kvm::verify_guest_network(config)?;
        for path in ["/dev/kvm", "/dev/vhost-vsock"] {
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|error| {
                    format!("{path}: {error}; configure user KVM/VSOCK access and log in again")
                })?;
        }
        let listener = thot_provider_kvm::vsock::vsock_listener(0)?;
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
        cache::prepare(config, cache, &context.cancel)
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
        thot_provider_kvm::guest::reconcile(config, resource, run, cache, ownership)
    }
    /// Check the paths of an Alpine guest before they are saved.
    ///
    /// # Parameters
    /// - `resource`: record that is going to be saved.
    /// - `previous`: record of the same guest saved before, if there is one.
    fn verify_ownership(
        &self,
        resource: &OwnedResource,
        previous: Option<&OwnedResource>,
    ) -> Result<(), String> {
        thot_provider_kvm::resources::verify_ownership(resource, previous)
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
    ) -> Result<Box<dyn Guest>, StepError> {
        thot_provider_kvm::guest::create(config, baseline, request, ownership)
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
    let mut command = Command::new("timeout");
    if program == "guestfish" {
        thot_provider_kvm::allow_guestfs_network(&mut command);
    }
    let output = command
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
