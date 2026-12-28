//! Purpose: Shared sandbox configuration, lifecycle, and ownership contracts for Thot providers.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
//! Provider implementations own disposable resources; the engine owns scheduling and persistence.
use super::PlatformCapability;
use super::ProviderKind;
use crate::{
    on_demand::RelativePath,
    run_files::FileReference,
    sandbox_protocol::{MAX_NATIVE_MODULE_BYTES, StepError},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfiguration {
    pub kind: ProviderKind,
    pub provider_settings: ProviderSettings,
    /// Image chosen for the run. See [`SandboxProvider::resolve_image`].
    pub image: ResolvedImage,
    pub cpus: u32,
    pub memory_mib: u32,
    pub disk_gib: u32,
    pub packages: Vec<String>,
    pub agent: PathBuf,
    pub agent_sha256: String,
    pub build: String,
    pub host_timeout_seconds: u32,
    pub preparation_timeout_seconds: u32,
    pub guest_boot_timeout_seconds: u32,
    pub guest_network: GuestNetwork,
    pub firmware: String,
    pub input_mode: String,
    pub allow_sharing: bool,
    pub network_mappings: BTreeMap<String, String>,
    pub preparation_scripts: Vec<FrozenPreparationScript>,
    /// Folder that contains the scripts: the run, or the staged plan before it is saved.
    pub files: PathBuf,
}

/// The exact disk image that a run uses. It is saved in the plan, so a resumed run keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedImage {
    pub url: String,
    /// Version as its publisher writes it, or the file name for an address of the professor.
    pub version: String,
    pub sha512: String,
    pub source: ImageSource,
    /// Something the professor should know about this choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

/// Why an image was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageSource {
    /// Newest official image when the run was created.
    Latest,
    /// Address written in the configuration.
    ProjectUrl,
    /// The server could not be used, so the last image prepared on this computer was chosen.
    LastPrepared,
}

/// Image asked for in the configuration. Without an address, the latest official one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImageRequest<'a> {
    pub url: Option<&'a str>,
    pub sha512: Option<&'a str>,
    /// Name given to the image at `url`, if any.
    pub version: Option<&'a str>,
}

impl ResolvedImage {
    /// Check the address and the digest before they are used or saved.
    pub fn validate(&self) -> Result<(), String> {
        crate::on_demand::validate_image_url(&self.url)?;
        crate::on_demand::validate_sha512(&self.sha512)
    }

    /// Describe the image for the professor, with its notice if there is one.
    pub fn summary(&self) -> String {
        let source = match self.source {
            ImageSource::Latest => "latest official image",
            ImageSource::ProjectUrl => "address in the configuration",
            ImageSource::LastPrepared => "last image prepared on this computer",
        };
        let mut text = format!("Image: {} ({source})\n  {}", self.version, self.url);
        if let Some(notice) = &self.notice {
            text.push_str("\nWarning: ");
            text.push_str(notice);
        }
        text
    }
}

/// Resolved outer guest network. Internet mode uses a per-QEMU userspace NAT stack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum GuestNetwork {
    Disabled,
    UserNat,
    Isolated { name: String },
}

/// Provider-specific controls kept separate from configuration shared by the engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "kebab-case")]
pub enum ProviderSettings {
    Alpine { no_kvmapf: bool },
    Debian { nested_libvirt: bool },
}

/// A preparation script, saved with the run and named in its plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrozenPreparationScript {
    pub path: String,
    pub timeout_seconds: u32,
    pub content: FileReference,
    /// File that asked for the script. See `Installation::saved_origins`.
    pub origin: RelativePath,
}

/// Context available while a provider prepares its reusable baseline.
pub struct PreparationContext {
    pub run_id: String,
    pub project_id: String,
    pub platform_id: String,
    pub run_runtime: PathBuf,
    pub cancel: Arc<AtomicBool>,
}

impl ProviderConfiguration {
    /// Read a preparation script and check that it is the one in the plan.
    pub fn script(&self, script: &FrozenPreparationScript) -> Result<Vec<u8>, String> {
        script
            .content
            .read_verified(&self.files, MAX_NATIVE_MODULE_BYTES)
            .map_err(|error| format!("preparation script {}: {error}", script.path))
    }

    /// Validate shared image identity, resource limits, deadlines, and provider-specific pairing.
    ///
    /// # Parameters
    /// - `self`: effective configuration created from the frozen plan.
    pub fn validate(&self) -> Result<(), String> {
        super::validate_sha256(&self.agent_sha256).map_err(|error| error.to_string())?;
        self.image.validate()?;
        if self.cpus == 0
            || self.memory_mib < 512
            || self.disk_gib < 4
            || self.build.is_empty()
            || [
                self.host_timeout_seconds,
                self.preparation_timeout_seconds,
                self.guest_boot_timeout_seconds,
            ]
            .iter()
            .any(|value| !(1..=86400).contains(value))
        {
            return Err("invalid provider capacity or deadline configuration".into());
        }
        if !matches!(self.firmware.as_str(), "bios" | "uefi")
            || !matches!(self.input_mode.as_str(), "transfer" | "share")
            || self.input_mode == "share" && !self.allow_sharing
        {
            return Err("invalid provider firmware, input mode, or sharing authorization".into());
        }
        for script in &self.preparation_scripts {
            if script.timeout_seconds == 0 {
                return Err(format!(
                    "preparation script {} has no time to run",
                    script.path
                ));
            }
            self.script(script)?;
        }
        match (&self.kind, &self.provider_settings) {
            (ProviderKind::KvmAlpine, ProviderSettings::Alpine { no_kvmapf: true }) => {}
            (ProviderKind::KvmDebian, ProviderSettings::Debian { .. }) => {}
            _ => return Err("provider kind and provider-specific settings do not match".into()),
        }
        Ok(())
    }
}

pub struct Baseline {
    pub key: String,
    pub disk: PathBuf,
    /// Holding this file's shared lock leases the cache entry until the last guest closes.
    pub lease: File,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudentEnvironment {
    #[serde(skip)]
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub run_id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub platform_id: String,
    pub student_id: String,
    pub runtime: PathBuf,
}

/// A host-verified delivery selected for read-only publication to a guest.
#[derive(Debug, Clone)]
pub struct VerifiedInput {
    /// Path to the immutable verified host staging copy.
    pub staged_path: PathBuf,
    /// Logical delivery ID from the frozen assignment.
    pub delivery_id: String,
    /// SHA-256 verified by the host intake agent.
    pub sha256: String,
    /// Verified file length in bytes.
    pub bytes: u64,
}

/// Opaque guest-local handle returned after digest-verified read-only mounting.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestInput {
    /// Guest-local path usable by an approved native operation.
    pub path: PathBuf,
    /// Digest acknowledged by the guest agent.
    pub sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnedResource {
    pub run_id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub platform_id: String,
    #[serde(default)]
    pub provider: Option<ProviderKind>,
    #[serde(default)]
    pub share_identity: Option<String>,
    pub student_id: String,
    pub domain: String,
    pub uuid: String,
    /// Disk of the VM, relative to the run.
    pub overlay: RelativePath,
    /// Shared base disk, relative to the cache.
    pub baseline: RelativePath,
    pub cache_key: String,
    /// Record that the base disk is in use, relative to the cache.
    pub cache_lease: RelativePath,
    /// First-start data of the VM, relative to the run.
    pub seed: RelativePath,
    pub state: String,
}
pub trait Ownership {
    /// A durable acknowledgment is required before creating or destroying resources.
    fn commit(&mut self, resource: &OwnedResource) -> Result<(), String>;
}
pub trait Guest: Send {
    /// Return the authenticated VSOCK protocol stream.
    ///
    /// # Parameters
    /// - `self`: active guest session.
    fn channel(&mut self) -> &mut File;
    /// Return platform capabilities authenticated during guest handshake.
    ///
    /// # Parameters
    /// - `self`: active guest session.
    fn capabilities(&self) -> &[PlatformCapability];
    /// Negotiate and transfer the approved native modules.
    ///
    /// # Parameters
    /// - `self`: active guest session.
    /// - `offer`: run and student scoped module offer.
    /// - `blobs`: verified module bytes keyed by digest.
    /// - `deadline`: absolute negotiation deadline.
    fn negotiate_modules(
        &mut self,
        offer: crate::sandbox_protocol::ModuleOffer,
        blobs: &std::collections::BTreeMap<String, Vec<u8>>,
        deadline: std::time::Instant,
    ) -> Result<(), StepError>;
    /// Publish one verified delivery and wait for the guest's read-only digest acknowledgment.
    ///
    /// # Parameters
    /// - `self`: active guest session and private per-student export.
    /// - `input`: verified staged delivery and immutable identity.
    /// - `deadline`: absolute publication deadline.
    fn publish_input(
        &mut self,
        input: &VerifiedInput,
        deadline: std::time::Instant,
    ) -> Result<GuestInput, StepError>;
    /// Detach the guest mount after all consumers complete and before host release.
    ///
    /// # Parameters
    /// - `self`: active guest session.
    /// - `deadline`: absolute detach deadline.
    fn detach_inputs(&mut self, deadline: std::time::Instant) -> Result<(), String>;
    /// Shut down and remove only resources still matching the ownership record.
    ///
    /// # Parameters
    /// - `self`: active guest session.
    /// - `ownership`: durable resource journal interface.
    fn close(&mut self, ownership: &mut dyn Ownership) -> Result<(), String>;
}
pub trait SandboxProvider: Send + Sync {
    /// Choose the exact image of a run before its plan is saved.
    ///
    /// Only an address without a digest is downloaded here, to calculate the digest.
    ///
    /// # Parameters
    /// - `_request`: image asked for in the configuration.
    /// - `_cache`: shared immutable cache root.
    /// - `_deadline`: time when the search and any download must stop.
    /// - `_cancel`: run cancellation signal.
    fn resolve_image(
        &self,
        _request: &ImageRequest<'_>,
        _cache: &std::path::Path,
        _deadline: std::time::Instant,
        _cancel: &AtomicBool,
    ) -> Result<ResolvedImage, String> {
        Err("provider does not choose images".into())
    }
    /// Validate host readiness and configuration before run allocation.
    ///
    /// # Parameters
    /// - `self`: provider implementation selected for the frozen profile.
    /// - `config`: resolved provider configuration.
    /// - `cache`: shared immutable cache root.
    fn preflight(
        &self,
        config: &ProviderConfiguration,
        cache: &std::path::Path,
    ) -> Result<(), String>;
    /// Prepare a reusable baseline when the first eligible node needs a guest.
    ///
    /// # Parameters
    /// - `self`: provider implementation selected for the frozen profile.
    /// - `config`: resolved provider configuration.
    /// - `cache`: shared immutable cache root.
    /// - `context`: run runtime and cancellation signal for temporary resources.
    /// - `ownership`: durable resource journal interface.
    fn prepare(
        &self,
        config: &ProviderConfiguration,
        cache: &std::path::Path,
        context: &PreparationContext,
        ownership: &mut dyn Ownership,
    ) -> Result<Baseline, String>;
    /// Reconcile only the exact manifest-owned resource; never infer ownership from a name alone.
    ///
    /// # Parameters
    /// - `self`: provider implementation that created the resource.
    /// - `_config`: frozen provider configuration.
    /// - `_resource`: exact manifest-owned resource identity.
    /// - `_run`: owning run directory.
    /// - `_cache`: shared immutable cache root.
    /// - `_ownership`: durable resource journal interface.
    fn reconcile(
        &self,
        _config: &ProviderConfiguration,
        _resource: &OwnedResource,
        _run: &std::path::Path,
        _cache: &std::path::Path,
        _ownership: &mut dyn Ownership,
    ) -> Result<(), String> {
        Err("provider does not implement ownership reconciliation".into())
    }
    /// Create one disposable student environment from the prepared baseline.
    ///
    /// # Parameters
    /// - `self`: provider implementation selected for the frozen profile.
    /// - `config`: resolved provider configuration.
    /// - `baseline`: verified reusable baseline.
    /// - `request`: student identity, run identity, runtime, and cancellation signal.
    /// - `ownership`: durable resource journal interface.
    fn create_student(
        &self,
        config: &ProviderConfiguration,
        baseline: &Baseline,
        request: &StudentEnvironment,
        ownership: &mut dyn Ownership,
    ) -> Result<Box<dyn Guest>, StepError>;
}

#[cfg(test)]
mod guest_network_tests {
    use super::GuestNetwork;

    #[test]
    fn guest_network_has_stable_round_trip_serialization() {
        for (network, expected) in [
            (GuestNetwork::Disabled, r#"{"mode":"disabled"}"#),
            (GuestNetwork::UserNat, r#"{"mode":"user_nat"}"#),
            (
                GuestNetwork::Isolated { name: "lab".into() },
                r#"{"mode":"isolated","name":"lab"}"#,
            ),
        ] {
            let value = serde_json::to_string(&network).unwrap();
            assert_eq!(value, expected);
            assert_eq!(
                serde_json::from_str::<GuestNetwork>(&value).unwrap(),
                network
            );
        }
        assert!(serde_json::from_str::<GuestNetwork>(r#"{"mode":"unknown"}"#).is_err());
    }
}
