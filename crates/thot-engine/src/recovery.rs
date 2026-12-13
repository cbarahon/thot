//! Frozen-plan recovery and conservative inactive-runtime cleanup.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
use crate::{
    control::{self, AgentOwnership},
    sandbox_repository::on_demand::{self as repository, Expedient},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use thot_core::sandbox_contracts::{
    planning::{Binary, verify_binary},
    provider::*,
};
type Result<T> = std::result::Result<T, String>;
#[derive(Default)]
pub struct History {
    pub students: BTreeMap<String, Expedient>,
    pub committed: usize,
}
pub fn history(run: &Path) -> Result<History> {
    Ok(History {
        students: repository::expedients(run)?
            .into_iter()
            .map(|e| (e.student_id.clone(), e))
            .collect(),
        committed: repository::read_status(run)?.committed_attempts,
    })
}
pub fn frozen(run: &Path) -> Result<Value> {
    let value: Value = serde_yaml::from_slice(
        &fs::read(run.join("snapshots/effective-plan.yaml")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value["plan"]).map_err(|e| e.to_string())?)
    );
    if value["digest"] != digest
        || value["plan"]["project_root"].as_str() != repository::read_status(run)?.project.to_str()
    {
        return Err("frozen plan identity or digest mismatch; retained evidence preserved".into());
    }
    Ok(value)
}
pub fn approved(run: &Path, frozen: &Value) -> Result<()> {
    let risks = frozen["plan"]["risks"]
        .as_array()
        .ok_or("frozen risks missing")?;
    if !risks.is_empty() {
        let approval: control::Authorization = serde_yaml::from_slice(
            &fs::read(run.join("snapshots/approvals.yaml")).map_err(|e| e.to_string())?,
        )
        .map_err(|_| "run has no valid recorded approval")?;
        let expected = risks
            .iter()
            .map(|r| r.as_str().unwrap_or("").to_owned())
            .collect::<Vec<_>>();
        if !approval.approve
            || approval.version != 1
            || approval.run_id != repository::read_status(run)?.run_id
            || Some(approval.digest.as_str()) != frozen["digest"].as_str()
            || approval.risks != expected
        {
            return Err("unapproved frozen plan cannot resume".into());
        }
    }
    Ok(())
}
pub fn verify_tools(frozen: &Value) -> Result<()> {
    let root = Path::new(
        frozen["plan"]["catalog_root"]
            .as_str()
            .ok_or("catalog root missing")?,
    );
    for value in [
        frozen["plan"]["platform"]["engine"].clone(),
        frozen["plan"]["platform"]["provider"].clone(),
        frozen["plan"]["platform"]["agent"].clone(),
    ]
    .into_iter()
    .chain(
        frozen["plan"]["operations"]
            .as_object()
            .ok_or("operations missing")?
            .values()
            .map(|o| o["binary"].clone()),
    ) {
        let binary: Binary = serde_json::from_value(value).map_err(|e| e.to_string())?;
        verify_binary(root, &binary)?;
    }
    Ok(())
}
fn verify_runtime(run: &Path) -> Result<()> {
    let path = run.join("runtime");
    let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
    if metadata.is_symlink() || !metadata.is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(format!(
            "unverifiable runtime {}; preserved",
            path.display()
        ));
    }
    Ok(())
}
pub fn reconcile(
    provider: &dyn SandboxProvider,
    run: &Path,
    cache: &Path,
    ownership: &mut dyn Ownership,
) -> Result<()> {
    verify_runtime(run)?;
    let frozen = frozen(run)?;
    let configuration = crate::planning::configuration_from_value(&frozen["plan"])?;
    let manifest: Value = serde_yaml::from_slice(
        &fs::read(run.join("runtime/ownership.yaml")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if manifest["run_id"].as_str() != run.file_name().and_then(|s| s.to_str()) {
        return Err("ownership manifest belongs to another run".into());
    }
    if manifest["cleaned"] == true {
        return Err("runtime was explicitly cleaned and cannot resume".into());
    }
    for resource in manifest["resources"]
        .as_array()
        .ok_or("resources missing")?
    {
        let resource: OwnedResource =
            serde_json::from_value(resource.clone()).map_err(|e| e.to_string())?;
        if !frozen["plan"]["students"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["student_id"] == resource.student_id)
        {
            return Err("resource student is not in the frozen roster; preserved".into());
        }
        provider.reconcile(&configuration, &resource, run, cache, ownership)?;
    }
    Ok(())
}
/// A retained acquisition is always reverified; originals are not a recovery fallback.
pub fn retained(run: &Path, student: &Expedient) -> Result<BTreeMap<String, Value>> {
    let mut values = BTreeMap::new();
    for (delivery, availability) in &student.availability {
        if !availability.available || availability.released {
            continue;
        }
        let path = run
            .join("runtime/staging")
            .join(repository::encode_id(&student.student_id))
            .join(repository::encode_id(delivery))
            .join(format!("attempt-{}", availability.attempt));
        let mut current = run.to_path_buf();
        for part in path
            .strip_prefix(run)
            .map_err(|e| e.to_string())?
            .components()
        {
            current.push(part);
            if fs::symlink_metadata(&current)
                .map_err(|e| {
                    format!(
                        "retained input {}: {e}; originals will not be substituted",
                        current.display()
                    )
                })?
                .is_symlink()
            {
                return Err("symlink in retained input; originals will not be substituted".into());
            }
        }
        let bytes = availability.bytes.unwrap_or(
            fs::symlink_metadata(&path)
                .map_err(|error| error.to_string())?
                .len(),
        );
        let hash = availability
            .sha256
            .as_deref()
            .ok_or("retained input digest is missing")?;
        thot_delivery::verify_staged(
            &path,
            &thot_delivery::Receipt {
                bytes,
                sha256: hash.to_owned(),
            },
        )
        .map_err(|error| format!("{error}; originals will not be substituted"))?;
        values.insert(
            delivery.clone(),
            serde_json::json!({"available":true,"bytes":bytes,"sha256":hash,"path":path}),
        );
    }
    Ok(values)
}
struct CleanupOwner<'a> {
    writer: &'a repository::RunWriter,
}
impl Ownership for CleanupOwner<'_> {
    fn commit(&mut self, r: &OwnedResource) -> Result<()> {
        self.writer.record_reconciled_resource(r)
    }
}
/// Remove verified inactive runtime resources using the provider in the frozen plan.
///
/// # Parameters
/// - `run`: run directory whose terminal state and ownership manifest are verified.
pub fn cleanup_run(run: &Path) -> Result<()> {
    let (runtime, _, cache) = control::paths()?;
    for (p, volatile) in [(run, false), (&cache, false), (&runtime, true)] {
        repository::preflight(p, volatile)?;
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(runtime.join("run.lock"))
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|_| "an assessment is active; cancel or wait before cleanup")?;
    verify_runtime(run)?;
    let frozen = frozen(run)?;
    let configuration = crate::planning::configuration_from_value(&frozen["plan"])?;
    let provider = crate::providers::provider_for(configuration.kind)?;
    let writer = repository::RunWriter::reopen(run, &cache, &runtime)?;
    if !writer.status().state.terminal() {
        return Err("unfinished run requires recovery before cleanup".into());
    }
    let manifest_path = run.join("runtime/ownership.yaml");
    let manifest: Value =
        serde_yaml::from_slice(&fs::read(&manifest_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    if manifest["cleaned"] == true {
        return Ok(());
    }
    reconcile(
        provider.as_ref(),
        run,
        &cache,
        &mut CleanupOwner { writer: &writer },
    )?;
    let overlays = run.join("runtime/overlays");
    if overlays.exists()
        && fs::read_dir(&overlays)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
    {
        return Err("unrecognized overlay directories remain; runtime preserved".into());
    }
    for entry in fs::read_dir(run.join("runtime")).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !["ownership.yaml", "recovery.yaml", "staging", "overlays"]
            .contains(&entry.file_name().to_str().unwrap_or(""))
        {
            return Err(format!(
                "unrecognized runtime member {}; preserved",
                entry.path().display()
            ));
        }
    }
    let staging = run.join("runtime/staging");
    fn verify_tree(path: &Path) -> Result<()> {
        let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if meta.is_symlink()
            || meta.uid() != unsafe { libc::geteuid() }
            || (!meta.is_dir() && !meta.is_file())
        {
            return Err(format!(
                "unverifiable runtime {}; preserved",
                path.display()
            ));
        }
        if meta.is_dir() {
            for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
                verify_tree(&entry.map_err(|e| e.to_string())?.path())?;
            }
        }
        Ok(())
    }
    if staging.exists() {
        verify_tree(&staging)?;
        fs::remove_dir_all(&staging).map_err(|e| e.to_string())?;
    }
    writer.mark_cleaned()?;
    File::open(run.join("runtime"))
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(())
}
/// Ownership writes remain serialized by the local agent during recovery.
pub fn active_owner(runtime: &Path, run_id: &str) -> AgentOwnership {
    AgentOwnership {
        runtime: runtime.into(),
        run_id: run_id.into(),
    }
}

#[cfg(test)]
mod tests;
