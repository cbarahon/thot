//! Purpose: Prepare Debian KVM baselines and preflight nested libvirt sessions.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

mod cache;
mod images;
mod prepare;

use std::{
    fs::{self, OpenOptions},
    path::Path,
    process::Command,
};
use thot_core::sandbox_contracts::{ProviderKind, provider::*};
use thot_core::sandbox_protocol::StepError;

/// Debian guest provider using an unprivileged host libvirt session.
pub struct DebianProvider;

impl SandboxProvider for DebianProvider {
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

    /// Validate Debian profile support and the caller's user-session KVM host.
    ///
    /// # Parameters
    /// - `self`: Debian provider implementation.
    /// - `config`: resolved provider configuration from the frozen plan.
    /// - `cache`: shared immutable cache root.
    fn preflight(&self, config: &ProviderConfiguration, cache: &Path) -> Result<(), String> {
        config.validate()?;
        if config.kind != ProviderKind::KvmDebian {
            return Err("DebianProvider cannot serve a non-Debian platform".into());
        }
        if !matches!(
            config.provider_settings,
            ProviderSettings::Debian {
                nested_libvirt: true
            }
        ) {
            return Err("Debian profile must enable nested libvirt preparation".into());
        }
        if config.firmware != "bios" {
            return Err(
                "the Debian cloud baseline currently supports BIOS outer guests only".into(),
            );
        }
        if !config.network_mappings.is_empty() {
            return Err("Debian provider does not implement network mappings".into());
        }
        thot_provider_kvm::verify_guest_network(config)?;
        if std::env::consts::OS != "linux" || std::env::consts::ARCH != "x86_64" {
            return Err("kvm-debian requires an x86-64 Linux host".into());
        }
        if unsafe { libc::geteuid() } == 0 {
            return Err("kvm-debian must run as an ordinary user, not root".into());
        }
        if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
            return Err("kvm-debian requires a user systemd runtime".into());
        }
        run(config, "systemctl", &["--user", "show-environment"])?;
        for path in ["/dev/kvm", "/dev/vhost-vsock"] {
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|error| format!("{path}: {error}; configure user KVM/VSOCK access"))?;
        }
        thot_provider_kvm::vsock::vsock_listener(0)?;
        if !["/usr/libexec/virtiofsd", "/usr/lib/qemu/virtiofsd"]
            .iter()
            .any(|path| Path::new(path).is_file())
        {
            return Err("virtiofsd is required for the selected KVM guest transfer path".into());
        }
        verify_nested_host(config)?;
        for program in [
            "virsh",
            "virt-install",
            "qemu-img",
            "virt-resize",
            "virt-filesystems",
            "guestfish",
            "timeout",
        ] {
            run(config, program, &["--version"])?;
        }
        // `cloud-localds` has no version switch on Debian 13; its help output
        // confirms the supported interface without treating that as a version.
        run(config, "cloud-localds", &["--help"])?;
        run(config, "virsh", &["-c", "qemu:///session", "list", "--all"])?;
        let caps = run(config, "virsh", &["-c", "qemu:///session", "capabilities"])?;
        if !caps.contains("type='kvm'") && !caps.contains("type=\"kvm\"") {
            return Err("qemu:///session does not expose KVM acceleration".into());
        }
        let memory = fs::read_to_string("/proc/meminfo").map_err(|error| error.to_string())?;
        let available_mib = memory
            .lines()
            .find_map(|line| {
                line.strip_prefix("MemAvailable:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
            .ok_or("cannot read available host memory")?
            / 1024;
        let minimum_mib = u64::from(config.memory_mib).saturating_add(1536);
        if available_mib < minimum_mib {
            return Err(format!(
                "insufficient available RAM: need {minimum_mib} MiB for the requested guest and tools"
            ));
        }
        if config.cpus == 0
            || config.cpus as usize
                > std::thread::available_parallelism()
                    .map_err(|error| error.to_string())?
                    .get()
        {
            return Err("requested guest CPU count exceeds host availability".into());
        }
        thot_provider_kvm::check_space(cache, u64::from(config.disk_gib) * 1024 * 1024 * 1024)?;
        thot_provider_kvm::verify_agent(config)?;
        Ok(())
    }

    /// Reuse or build a pinned Debian baseline under the provider cache.
    ///
    /// # Parameters
    /// - `self`: Debian provider implementation.
    /// - `config`: resolved Debian image, resource, package, and script settings.
    /// - `cache`: shared immutable cache root.
    /// - `context`: run ownership, runtime, and cancellation data.
    /// - `ownership`: durable journal for temporary preparation resources.
    fn prepare(
        &self,
        config: &ProviderConfiguration,
        cache: &Path,
        context: &PreparationContext,
        ownership: &mut dyn Ownership,
    ) -> Result<Baseline, String> {
        if context.cancel.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("Debian preparation cancelled before cache work".into());
        }
        cache::prepare(config, cache, context, ownership)
    }

    /// Create a student clone using the shared KVM guest lifecycle.
    ///
    /// # Parameters
    /// - `self`: Debian provider implementation.
    /// - `config`: resolved Debian provider configuration.
    /// - `baseline`: verified cached baseline and active cache lease.
    /// - `request`: student identity, run identity, runtime, and cancellation signal.
    /// - `ownership`: durable guest ownership journal.
    fn create_student(
        &self,
        config: &ProviderConfiguration,
        baseline: &Baseline,
        request: &StudentEnvironment,
        ownership: &mut dyn Ownership,
    ) -> Result<Box<dyn Guest>, StepError> {
        thot_provider_kvm::guest::create(config, baseline, request, ownership)
    }

    /// Reconcile one manifest-owned Debian guest using the shared KVM cleanup logic.
    ///
    /// # Parameters
    /// - `self`: Debian provider implementation.
    /// - `config`: frozen Debian provider configuration.
    /// - `resource`: exact manifest-owned guest identity.
    /// - `run`: owning run directory.
    /// - `cache`: shared cache root.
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
    /// Check the paths of a Debian guest before they are saved.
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
}

/// Run a host command with the configured deadline and the user libvirt URI.
///
/// # Parameters
/// - `config`: provider configuration carrying the host-command timeout.
/// - `program`: executable invoked literally through `timeout`.
/// - `args`: literal executable arguments.
fn run(config: &ProviderConfiguration, program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new("timeout")
        .args([
            "--kill-after=5s",
            &config.host_timeout_seconds.to_string(),
            program,
        ])
        .args(args)
        .env("LIBVIRT_DEFAULT_URI", "qemu:///session")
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

/// Require nested hardware virtualization and the host's supported KVM module.
///
/// # Parameters
/// - `config`: provider configuration carrying the host-command timeout.
fn verify_nested_host(config: &ProviderConfiguration) -> Result<(), String> {
    let cpuinfo = fs::read_to_string("/proc/cpuinfo").map_err(|error| error.to_string())?;
    let module = if cpuinfo.split_whitespace().any(|flag| flag == "vmx") {
        "kvm_intel"
    } else if cpuinfo.split_whitespace().any(|flag| flag == "svm") {
        "kvm_amd"
    } else {
        return Err("host CPU does not expose nested VMX/SVM".into());
    };
    let nested = fs::read_to_string(format!("/sys/module/{module}/parameters/nested"))
        .map_err(|error| format!("nested virtualization flag unavailable: {error}"))?;
    if !nested.trim().eq_ignore_ascii_case("y") && nested.trim() != "1" {
        return Err(format!("nested virtualization is disabled for {module}"));
    }
    let accel = run(config, "qemu-system-x86_64", &["-accel", "help"])?;
    if !accel.contains("kvm") {
        return Err("QEMU does not expose KVM acceleration".into());
    }
    Ok(())
}
