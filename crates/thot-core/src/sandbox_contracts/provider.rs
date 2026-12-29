//! Purpose: Shared sandbox configuration, lifecycle, and ownership contracts for Thot providers.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
//! Provider implementations own disposable resources; the engine owns scheduling and persistence.
use super::PlatformCapability;
use super::ProviderKind;
use crate::{
    guest_folders::GuestFolders,
    on_demand::RelativePath,
    run_files::FileReference,
    sandbox_protocol::{MAX_NATIVE_MODULE_BYTES, StepError},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::{
    any::Any,
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    os::fd::AsRawFd,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfiguration {
    pub kind: ProviderKind,
    pub provider_settings: ProviderSettings,
    /// Image chosen for the run. See [`SandboxProvider::resolve_image`]. The local platform has none.
    pub image: Option<ResolvedImage>,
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
    Isolated {
        name: String,
    },
    /// Network of the computer, which Thot cannot limit.
    Host,
}

/// Provider-specific controls kept separate from configuration shared by the engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "kebab-case")]
pub enum ProviderSettings {
    Alpine { no_kvmapf: bool },
    Debian { nested_libvirt: bool },
    Local,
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
    /// Return the image of the run, or an error on a platform without one.
    pub fn image(&self) -> Result<&ResolvedImage, String> {
        self.image
            .as_ref()
            .ok_or_else(|| "the plan has no image".into())
    }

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
        if self.kind.uses_image() {
            self.image()?.validate()?;
        } else if self.image.is_some() || !self.preparation_scripts.is_empty() {
            return Err("this platform has no image and runs no preparation scripts".into());
        }
        if self.cpus == 0
            || self.memory_mib < 512
            || self.disk_gib < minimum_disk_gib(self.kind)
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
            (ProviderKind::Local, ProviderSettings::Local) if self.input_mode == "transfer" => {}
            _ => return Err("provider kind and provider-specific settings do not match".into()),
        }
        Ok(())
    }
}

/// Smallest disk accepted for a platform. A virtual machine also keeps its system there.
pub fn minimum_disk_gib(kind: ProviderKind) -> u32 {
    if kind.uses_image() { 4 } else { 1 }
}

/// A prepared system from which the guests of a run start.
pub struct Baseline {
    /// Identity of its content.
    pub key: String,
    details: Box<dyn Any + Send + Sync>,
}

impl Baseline {
    /// # Parameters
    /// - `key`: identity of its content.
    /// - `details`: what the provider needs to start a guest. Only the provider reads it.
    pub fn new(key: String, details: impl Any + Send + Sync) -> Self {
        Self {
            key,
            details: Box::new(details),
        }
    }

    /// Return what the provider saved, or an error if another provider prepared the system.
    pub fn details<T: Any>(&self) -> Result<&T, String> {
        self.details
            .downcast_ref()
            .ok_or_else(|| "the prepared system belongs to another provider".into())
    }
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
/// Record of a guest, saved before it is created so that it can always be removed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnedResource {
    pub run_id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub platform_id: String,
    #[serde(default)]
    pub provider: Option<ProviderKind>,
    pub student_id: String,
    pub uuid: String,
    pub state: String,
    /// Fields that only the provider knows, saved beside the others.
    #[serde(flatten)]
    pub details: Map<String, Value>,
}

impl OwnedResource {
    /// Read the fields of the provider.
    pub fn details<T: DeserializeOwned>(&self) -> Result<T, String> {
        T::deserialize(&self.details)
            .map_err(|error| format!("the record of the guest is not valid: {error}"))
    }

    /// Write the fields of a provider as `details` keeps them.
    pub fn fields(details: &impl Serialize) -> Result<Map<String, Value>, String> {
        match serde_json::to_value(details) {
            Ok(Value::Object(fields)) => Ok(fields),
            Ok(_) => Err("the record of the guest needs named fields".into()),
            Err(error) => Err(error.to_string()),
        }
    }
}

pub trait Ownership {
    /// A durable acknowledgment is required before creating or destroying resources.
    fn commit(&mut self, resource: &OwnedResource) -> Result<(), String>;
}
/// Connection with the agent of a guest, whatever carries it.
pub trait Channel: Read + Write + Send {
    /// Make the next reads and writes fail when `deadline` passes.
    fn set_deadline(&mut self, deadline: Instant) -> io::Result<()>;
    /// Return a handle with which another thread can end the connection.
    fn closer(&self) -> io::Result<Box<dyn Disconnect>>;
}

/// Ends a connection. A read in progress then fails at once.
pub trait Disconnect: Send {
    fn disconnect(&self);
}

/// A connected socket, such as the VSOCK of a virtual machine.
impl Channel for File {
    fn set_deadline(&mut self, deadline: Instant) -> io::Result<()> {
        let left = deadline.saturating_duration_since(Instant::now());
        let seconds = left.as_millis().div_ceil(1000).max(1);
        let timeout = libc::timeval {
            tv_sec: seconds.min(u128::from(u32::MAX)) as libc::time_t,
            tv_usec: 0,
        };
        for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
            // SAFETY: the pointer and the size describe `timeout`, which outlives the call.
            let result = unsafe {
                libc::setsockopt(
                    self.as_raw_fd(),
                    libc::SOL_SOCKET,
                    option,
                    (&raw const timeout).cast(),
                    std::mem::size_of_val(&timeout) as libc::socklen_t,
                )
            };
            if result != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn closer(&self) -> io::Result<Box<dyn Disconnect>> {
        Ok(Box::new(self.try_clone()?))
    }
}

impl Disconnect for File {
    fn disconnect(&self) {
        // SAFETY: the descriptor belongs to `self`. A closed connection only gives an error.
        unsafe { libc::shutdown(self.as_raw_fd(), libc::SHUT_RDWR) };
    }
}

pub trait Guest: Send {
    /// Return the authenticated connection with the agent of the guest.
    fn channel(&mut self) -> &mut dyn Channel;
    /// Folders that this guest uses.
    fn folders(&self) -> GuestFolders {
        GuestFolders::default()
    }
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
    /// Check the fields of a guest that only this provider knows, before they are saved.
    ///
    /// The engine has already checked the run, the student and the UUID.
    ///
    /// # Parameters
    /// - `_resource`: record that is going to be saved.
    /// - `_previous`: record of the same guest saved before, if there is one.
    fn verify_ownership(
        &self,
        _resource: &OwnedResource,
        _previous: Option<&OwnedResource>,
    ) -> Result<(), String> {
        Err("provider does not check the ownership of guests".into())
    }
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
            (GuestNetwork::Host, r#"{"mode":"host"}"#),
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
