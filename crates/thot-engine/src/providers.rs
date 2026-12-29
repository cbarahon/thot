//! Purpose: Select qualified sandbox providers from the frozen provider kind.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

use std::{path::Path, sync::Arc};

use thot_core::sandbox_contracts::{ProviderKind, provider::*};
pub use thot_provider_kvm::images::CachedBaseline;
pub use thot_provider_local::{WARNING as LOCAL_WARNING, packages as local_packages};

/// Return the installed implementation for a provider kind.
///
/// Providers are returned only after the immutable plan has selected their kind.
/// A kind without a qualified implementation fails closed before guest allocation.
///
/// # Parameters
/// - `kind`: provider kind selected by the installed profile and frozen plan.
pub fn provider_for(kind: ProviderKind) -> Result<Arc<dyn SandboxProvider>, String> {
    match kind {
        ProviderKind::KvmAlpine => Ok(Arc::new(thot_provider_alpine::AlpineProvider)),
        ProviderKind::KvmDebian => Ok(Arc::new(thot_provider_debian::DebianProvider)),
        ProviderKind::Docker => Err("docker provider is not installed and qualified".into()),
        ProviderKind::Local => Ok(Arc::new(thot_provider_local::LocalProvider)),
    }
}

/// Dispatch lifecycle calls to the selected qualified provider.
///
/// The registry itself carries no platform default. Each operation receives the
/// provider kind from the resolved configuration, so unsupported profiles cannot
/// silently fall back to Alpine.
pub struct ProviderRegistry;

/// Folders of the cache that contain baselines, by system.
const SYSTEMS: [&str; 2] = ["alpine", "debian"];

/// List the prepared baselines of every system, the least recently used first.
///
/// # Parameters
/// - `cache`: shared immutable cache root.
pub fn baselines(cache: &Path) -> Result<Vec<(&'static str, CachedBaseline)>, String> {
    let mut found = Vec::new();
    for system in SYSTEMS {
        let baselines = thot_provider_kvm::images::baselines(&cache.join(system))?;
        found.extend(baselines.into_iter().map(|baseline| (system, baseline)));
    }
    Ok(found)
}

impl SandboxProvider for ProviderRegistry {
    /// Check host readiness using the provider selected by the configuration.
    ///
    /// # Parameters
    /// - `config`: resolved provider configuration.
    /// - `cache`: shared immutable cache root.
    fn preflight(&self, config: &ProviderConfiguration, cache: &Path) -> Result<(), String> {
        config.validate()?;
        provider_for(config.kind)?.preflight(config, cache)
    }

    /// Prepare a reusable baseline using the selected provider.
    ///
    /// # Parameters
    /// - `config`: resolved provider configuration.
    /// - `cache`: shared immutable cache root.
    /// - `context`: run-scoped runtime and cancellation signal.
    /// - `ownership`: durable resource journal interface.
    fn prepare(
        &self,
        config: &ProviderConfiguration,
        cache: &Path,
        context: &PreparationContext,
        ownership: &mut dyn Ownership,
    ) -> Result<Baseline, String> {
        config.validate()?;
        provider_for(config.kind)?.prepare(config, cache, context, ownership)
    }

    /// Reconcile one manifest-owned resource with its creating provider.
    ///
    /// # Parameters
    /// - `config`: frozen provider configuration.
    /// - `resource`: exact resource identity to reconcile.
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
        config.validate()?;
        if resource
            .provider
            .is_some_and(|provider| provider != config.kind)
        {
            return Err("owned resource provider does not match the frozen configuration".into());
        }
        provider_for(config.kind)?.reconcile(config, resource, run, cache, ownership)
    }

    /// Check a record with the provider that created the guest.
    ///
    /// # Parameters
    /// - `resource`: record that is going to be saved.
    /// - `previous`: record of the same guest saved before, if there is one.
    fn verify_ownership(
        &self,
        resource: &OwnedResource,
        previous: Option<&OwnedResource>,
    ) -> Result<(), String> {
        // Runs saved before the provider was recorded only used Alpine.
        let kind = resource.provider.unwrap_or(ProviderKind::KvmAlpine);
        provider_for(kind)?.verify_ownership(resource, previous)
    }

    /// Create a student guest using the selected provider.
    ///
    /// # Parameters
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
    ) -> Result<Box<dyn Guest>, thot_core::sandbox_protocol::StepError> {
        config.validate()?;
        provider_for(config.kind)?.create_student(config, baseline, request, ownership)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a valid provider configuration for registry-boundary tests.
    fn config(kind: ProviderKind) -> ProviderConfiguration {
        ProviderConfiguration {
            kind,
            provider_settings: match kind {
                ProviderKind::KvmAlpine => ProviderSettings::Alpine { no_kvmapf: true },
                ProviderKind::KvmDebian => ProviderSettings::Debian {
                    nested_libvirt: true,
                },
                ProviderKind::Docker | ProviderKind::Local => ProviderSettings::Debian {
                    nested_libvirt: true,
                },
            },
            image: Some(thot_core::sandbox_contracts::provider::ResolvedImage {
                url: "https://example.invalid/image.qcow2".into(),
                version: "test".into(),
                sha512: "a".repeat(128),
                source: thot_core::sandbox_contracts::provider::ImageSource::ProjectUrl,
                notice: None,
            }),
            cpus: 2,
            memory_mib: 2048,
            disk_gib: 32,
            packages: vec![],
            agent: "/tmp/agent".into(),
            agent_sha256: "b".repeat(64),
            build: "test".into(),
            host_timeout_seconds: 30,
            preparation_timeout_seconds: 30,
            guest_boot_timeout_seconds: 30,
            guest_network: thot_core::sandbox_contracts::provider::GuestNetwork::Disabled,
            firmware: "bios".into(),
            input_mode: "transfer".into(),
            allow_sharing: false,
            network_mappings: Default::default(),
            preparation_scripts: vec![],
            files: Default::default(),
        }
    }

    #[test]
    /// Ensure registered providers are available and unsupported providers still fail closed.
    fn provider_lookup_rejects_unqualified_provider_kinds() {
        assert!(provider_for(ProviderKind::KvmAlpine).is_ok());
        assert!(provider_for(ProviderKind::KvmDebian).is_ok());
        assert!(provider_for(ProviderKind::Local).is_ok());
        assert!(provider_for(ProviderKind::Docker).is_err());
    }

    /// Reject mismatched provider settings before a provider can inspect or allocate host resources.
    #[test]
    fn registry_rejects_mismatched_configuration_before_preflight() {
        let mut configuration = config(ProviderKind::KvmDebian);
        configuration.provider_settings = ProviderSettings::Alpine { no_kvmapf: true };

        let error = ProviderRegistry
            .preflight(&configuration, Path::new("/unused"))
            .unwrap_err();

        assert!(error.contains("provider kind and provider-specific settings do not match"));
    }

    /// Reject a manifest resource whose recorded provider conflicts with the frozen plan.
    #[test]
    fn registry_rejects_cross_provider_resource_reconciliation() {
        let configuration = config(ProviderKind::KvmDebian);
        let resource = OwnedResource {
            run_id: "run".into(),
            project_id: "project".into(),
            platform_id: "debian".into(),
            provider: Some(ProviderKind::KvmAlpine),
            student_id: "student".into(),
            uuid: "uuid".into(),
            state: "active".into(),
            details: Default::default(),
        };

        let error = ProviderRegistry
            .reconcile(
                &configuration,
                &resource,
                Path::new("/unused"),
                Path::new("/unused"),
                &mut NoopOwnership,
            )
            .unwrap_err();

        assert!(error.contains("owned resource provider does not match"));
    }

    struct NoopOwnership;

    impl Ownership for NoopOwnership {
        /// Accept a test ownership update without writing persistent state.
        fn commit(&mut self, _resource: &OwnedResource) -> Result<(), String> {
            Ok(())
        }
    }
}
