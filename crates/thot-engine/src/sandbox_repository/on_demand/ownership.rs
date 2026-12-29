//! Record of the guests of a run. Each provider checks its own fields.
use super::*;

/// Refuse a run that left something of a student behind.
///
/// # Parameters
/// - `run`: folder of a finished run.
pub(crate) fn require_no_resources(run: &Path) -> Result<()> {
    let manifest: serde_json::Value = read_yaml(&run.join("runtime/ownership.yaml"))?;
    if manifest["resources"]
        .as_array()
        .is_some_and(|resources| resources.iter().any(|item| item["state"] != "removed"))
    {
        let id = read_status(run)?.run_id;
        return Err(format!(
            "the environment of a student of run {id} was not removed; use thot cleanup {id} first"
        ));
    }
    Ok(())
}

impl RunWriter {
    pub fn record_resource(&self, resource: &OwnedResource) -> Result<()> {
        self.record_resource_inner(resource, false)
    }

    pub fn record_reconciled_resource(&self, resource: &OwnedResource) -> Result<()> {
        self.record_resource_inner(resource, true)
    }

    /// Check one step in the life of a guest and save it. Its provider checks its own fields.
    ///
    /// # Parameters
    /// - `self`: run writer owning the runtime and frozen status.
    /// - `resource`: provider-owned resource identity and current lifecycle state.
    /// - `cleanup`: whether a terminal run may record a reconciliation update.
    fn record_resource_inner(&self, resource: &OwnedResource, cleanup: bool) -> Result<()> {
        if (self.status.state != State::Running && !(cleanup && self.status.state.terminal()))
            || resource.run_id != self.status.run_id
        {
            return Err("resource intent does not belong to the running assessment".into());
        }
        let uuid = uuid::Uuid::parse_str(&resource.uuid).map_err(|error| error.to_string())?;
        if uuid.to_string() != resource.uuid {
            return Err("noncanonical resource UUID".into());
        }
        if !self
            .cache
            .as_ref()
            .is_some_and(|cache| cache.students.contains_key(&resource.student_id))
        {
            read_expedient(
                &self.path,
                &student_expedient_filename(&resource.student_id),
            )?;
        }
        let mut manifest: serde_json::Value = read_yaml(&self.path.join("runtime/ownership.yaml"))?;
        let resources = manifest["resources"]
            .as_array_mut()
            .ok_or("ownership manifest has no resources list")?;
        let value = serde_json::to_value(resource).map_err(|error| error.to_string())?;
        let position = resources
            .iter()
            .position(|saved| saved["uuid"].as_str() == Some(&resource.uuid));
        let previous: Option<OwnedResource> = position
            .map(|position| serde_json::from_value(resources[position].clone()))
            .transpose()
            .map_err(|error| error.to_string())?;
        crate::providers::ProviderRegistry.verify_ownership(resource, previous.as_ref())?;
        if let (Some(position), Some(previous)) = (position, previous) {
            let old = previous.state.as_str();
            let allowed = old == resource.state
                || matches!(
                    (old, resource.state.as_str()),
                    ("intent", "active" | "destroying")
                        | ("active", "authenticated" | "destroying")
                        | ("authenticated", "destroying")
                        | ("destroying", "removed")
                );
            if !allowed || previous.student_id != resource.student_id {
                return Err("resource identity or lifecycle transition changed".into());
            }
            resources[position] = value;
        } else {
            if resource.state != "intent" {
                return Err("resource must be recorded before creation".into());
            }
            resources.push(value);
        }
        self.yaml("runtime/ownership.yaml", &manifest)
    }

    pub fn mark_cleaned(&self) -> Result<()> {
        if !self.status.state.terminal() {
            return Err("cannot clean an unfinished run".into());
        }
        let mut manifest: serde_json::Value = read_yaml(&self.path.join("runtime/ownership.yaml"))?;
        if manifest["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["state"] != "removed")
        {
            return Err("owned resources remain; runtime preserved".into());
        }
        manifest["cleaned"] = true.into();
        manifest["cleaned_at"] = Utc::now().to_rfc3339().into();
        self.yaml("runtime/ownership.yaml", &manifest)
    }
}
