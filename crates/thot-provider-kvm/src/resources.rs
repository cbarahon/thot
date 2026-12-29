//! What a KVM platform keeps for a prepared system and for each virtual machine.
//!
//! The rest of Thot only knows the common fields of [`OwnedResource`] and [`Baseline`].
use std::{fs::File, path::PathBuf};

use serde::{Deserialize, Serialize};
use thot_core::{
    on_demand::RelativePath,
    sandbox_contracts::{
        ProviderKind,
        provider::{Baseline, OwnedResource},
        validate_sha256,
    },
};

/// Prepared disk from which the virtual machines of a run start.
pub struct KvmBaseline {
    pub disk: PathBuf,
    /// Holding this file's shared lock leases the cache entry until the last guest closes.
    pub lease: File,
}

impl KvmBaseline {
    /// Return it as the engine passes it.
    ///
    /// # Parameters
    /// - `key`: identity of the cache entry.
    pub fn shared(self, key: String) -> Baseline {
        Baseline::new(key, self)
    }
}

/// Fields of [`OwnedResource`] that only the KVM platforms use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KvmResource {
    #[serde(default)]
    pub share_identity: Option<String>,
    pub domain: String,
    /// Disk of the VM, relative to the run.
    pub overlay: RelativePath,
    /// Shared base disk, relative to the cache.
    pub baseline: RelativePath,
    pub cache_key: String,
    /// Record that the base disk is in use, relative to the cache.
    pub cache_lease: RelativePath,
    /// First-start data of the VM, relative to the run.
    pub seed: RelativePath,
}

/// Folder of the cache that belongs to a platform.
///
/// # Parameters
/// - `kind`: provider of the platform.
pub fn cache_folder(kind: ProviderKind) -> Result<&'static str, String> {
    match kind {
        ProviderKind::KvmAlpine => Ok("alpine"),
        ProviderKind::KvmDebian => Ok("debian"),
        ProviderKind::Docker | ProviderKind::Local => Err("unsupported KVM provider kind".into()),
    }
}

/// Check that a virtual machine only has files in its own folder and in the cache of its platform.
///
/// # Parameters
/// - `resource`: record that is going to be saved.
/// - `previous`: record of the same machine saved before, if there is one.
pub fn verify_ownership(
    resource: &OwnedResource,
    previous: Option<&OwnedResource>,
) -> Result<(), String> {
    let owned: KvmResource = resource.details()?;
    let uuid = &resource.uuid;
    if owned.domain != format!("thot-{uuid}") {
        return Err("noncanonical resource UUID".into());
    }
    // Runs saved before the provider was recorded only used Alpine.
    let cache = cache_folder(resource.provider.unwrap_or(ProviderKind::KvmAlpine))?;
    let key = &owned.cache_key;
    validate_sha256(key).map_err(|error| error.to_string())?;
    if owned.overlay.as_str() != format!("runtime/overlays/{uuid}/disk.qcow2")
        || owned.seed.as_str() != format!("runtime/overlays/{uuid}/seed.iso")
        || owned.baseline.as_str() != format!("{cache}/{key}/baseline.qcow2")
        || owned.cache_lease.as_str() != format!("{cache}/leases/{key}/{uuid}.json")
    {
        return Err("resource paths are outside the owning run or cache".into());
    }
    if let Some(previous) = previous {
        let previous: KvmResource = previous.details()?;
        if previous.overlay != owned.overlay
            || previous.domain != owned.domain
            || previous.baseline != owned.baseline
        {
            return Err("resource identity or lifecycle transition changed".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn resource(system: &str, kind: &str) -> OwnedResource {
        let uuid = "3f0d1a52-5c0e-4b0a-9f57-0f6f7a1f2c11";
        let key = "a".repeat(64);
        serde_json::from_value(json!({
            "run_id":"run_test", "project_id":"project", "platform_id":"platform",
            "provider":kind, "share_identity":null, "student_id":"student",
            "domain":format!("thot-{uuid}"), "uuid":uuid,
            "overlay":format!("runtime/overlays/{uuid}/disk.qcow2"),
            "baseline":format!("{system}/{key}/baseline.qcow2"), "cache_key":key,
            "cache_lease":format!("{system}/leases/{key}/{uuid}.json"),
            "seed":format!("runtime/overlays/{uuid}/seed.iso"), "state":"intent"
        }))
        .unwrap()
    }

    fn with(resource: &OwnedResource, field: &str, value: &str) -> OwnedResource {
        let mut changed = resource.clone();
        changed.details.insert(field.into(), value.into());
        changed
    }

    #[test]
    fn each_platform_only_owns_files_of_its_run_and_cache() {
        for (system, kind) in [("alpine", "kvm-alpine"), ("debian", "kvm-debian")] {
            assert_eq!(verify_ownership(&resource(system, kind), None), Ok(()));
        }
        assert!(verify_ownership(&resource("alpine", "kvm-debian"), None).is_err());
        let mut earlier = resource("alpine", "kvm-alpine");
        earlier.provider = None;
        assert_eq!(verify_ownership(&earlier, None), Ok(()));
        for field in [
            "overlay",
            "seed",
            "baseline",
            "cache_lease",
            "domain",
            "cache_key",
        ] {
            let changed = with(&earlier, field, "foreign");
            assert!(verify_ownership(&changed, None).is_err(), "{field}");
        }
    }

    #[test]
    fn saved_machine_keeps_its_identity() {
        let saved = resource("alpine", "kvm-alpine");
        assert_eq!(verify_ownership(&saved, Some(&saved)), Ok(()));
        for field in ["overlay", "domain", "baseline"] {
            let previous = with(&saved, field, "another");
            assert!(
                verify_ownership(&saved, Some(&previous)).is_err(),
                "{field}"
            );
        }
    }

    #[test]
    fn saved_form_has_all_the_fields_at_one_level() {
        let resource = resource("alpine", "kvm-alpine");
        let saved = serde_json::to_value(&resource).unwrap();
        for field in ["uuid", "state", "overlay", "seed", "share_identity"] {
            assert!(saved.get(field).is_some(), "{field}");
        }
        assert_eq!(saved.as_object().unwrap().len(), 14);
        let owned: KvmResource = resource.details().unwrap();
        let details = OwnedResource::fields(&owned).unwrap();
        assert_eq!(details, resource.details);
    }
}
