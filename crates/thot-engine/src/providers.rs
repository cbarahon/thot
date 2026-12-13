//! Purpose: Select qualified sandbox providers from the frozen provider kind.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

use std::{path::Path, sync::Arc};

use thot_core::sandbox_contracts::{ProviderKind, provider::*};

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
        ProviderKind::KvmDebian => Err("kvm-debian provider is not installed and qualified".into()),
        ProviderKind::Docker => Err("docker provider is not installed and qualified".into()),
        ProviderKind::Host => Err("host provider is not installed and qualified".into()),
    }
}

/// Dispatch lifecycle calls to the selected qualified provider.
///
/// The registry itself carries no platform default. Each operation receives the
/// provider kind from the resolved configuration, so unsupported profiles cannot
/// silently fall back to Alpine.
pub struct ProviderRegistry;

impl SandboxProvider for ProviderRegistry {
    /// Check host readiness using the provider selected by the configuration.
    ///
    /// # Parameters
    /// - `config`: resolved provider configuration.
    /// - `cache`: shared immutable cache root.
    fn preflight(&self, config: &ProviderConfiguration, cache: &Path) -> Result<(), String> {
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
        provider_for(config.kind)?.reconcile(config, resource, run, cache, ownership)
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
    ) -> Result<Box<dyn Guest>, String> {
        provider_for(config.kind)?.create_student(config, baseline, request, ownership)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    /// Ensure the registry exposes the current Alpine provider and fails closed for unqualified providers.
    fn provider_lookup_rejects_unqualified_provider_kinds() {
        assert!(provider_for(ProviderKind::KvmAlpine).is_ok());
        assert!(
            provider_for(ProviderKind::KvmDebian)
                .err()
                .unwrap()
                .contains("not installed and qualified")
        );
    }
}
