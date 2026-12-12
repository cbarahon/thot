//! Provider lifecycle contracts. The engine owns scheduling and persistence.
use super::PlatformCapability;
use serde::{Deserialize, Serialize};
use std::{fs::File, path::PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlpineConfiguration {
    pub image_url: String,
    pub image_sha512: String,
    pub release: String,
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
    pub student_network: bool,
}

impl AlpineConfiguration {
    pub fn validate(&self) -> Result<(), String> {
        super::validate_sha256(&self.agent_sha256).map_err(|error| error.to_string())?;
        if self.image_sha512.len() != 128
            || !self
                .image_sha512
                .bytes()
                .all(|byte| matches!(byte,b'0'..=b'9'|b'a'..=b'f'))
            || !self.image_url.starts_with("https://")
            || self.cpus == 0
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
            return Err("invalid Alpine image identity, capacity or deadline configuration".into());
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
    pub student_id: String,
    pub runtime: PathBuf,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnedResource {
    pub run_id: String,
    pub student_id: String,
    pub domain: String,
    pub uuid: String,
    pub overlay: PathBuf,
    pub baseline: PathBuf,
    pub cache_key: String,
    pub cache_lease: PathBuf,
    pub seed: PathBuf,
    pub state: String,
}
pub trait Ownership {
    /// A durable acknowledgment is required before creating or destroying resources.
    fn commit(&mut self, resource: &OwnedResource) -> Result<(), String>;
}
pub trait Guest: Send {
    fn channel(&mut self) -> &mut File;
    fn capabilities(&self) -> &[PlatformCapability];
    fn negotiate_modules(
        &mut self,
        offer: crate::sandbox_protocol::ModuleOffer,
        blobs: &std::collections::BTreeMap<String, Vec<u8>>,
        deadline: std::time::Instant,
    ) -> Result<(), String>;
    fn close(&mut self, ownership: &mut dyn Ownership) -> Result<(), String>;
}
pub trait SandboxProvider: Send + Sync {
    fn preflight(
        &self,
        config: &AlpineConfiguration,
        cache: &std::path::Path,
    ) -> Result<(), String>;
    /// Called only when the first eligible node needs a guest.
    fn prepare(
        &self,
        config: &AlpineConfiguration,
        cache: &std::path::Path,
    ) -> Result<Baseline, String>;
    /// Reconcile only the exact manifest-owned resource. Never infer ownership from a name alone.
    fn reconcile(
        &self,
        _config: &AlpineConfiguration,
        _resource: &OwnedResource,
        _run: &std::path::Path,
        _cache: &std::path::Path,
        _ownership: &mut dyn Ownership,
    ) -> Result<(), String> {
        Err("provider does not implement ownership reconciliation".into())
    }
    fn create_student(
        &self,
        config: &AlpineConfiguration,
        baseline: &Baseline,
        request: &StudentEnvironment,
        ownership: &mut dyn Ownership,
    ) -> Result<Box<dyn Guest>, String>;
}
