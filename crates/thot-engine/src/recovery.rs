//! Frozen-plan recovery and conservative inactive-runtime cleanup.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-15.
use crate::{
    control::{self, AgentOwnership},
    retry::RetryRecord,
    sandbox_repository::on_demand::{self as repository, Expedient},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use thot_core::{
    run_files::FileReference,
    sandbox_contracts::{
        planning::{Binary, verify_binary},
        provider::*,
    },
    sandbox_protocol::MAX_NATIVE_MODULE_BYTES,
};
type Result<T> = std::result::Result<T, String>;
#[derive(Default)]
pub struct History {
    pub students: BTreeMap<String, Expedient>,
    pub committed: usize,
    /// Last retry of the run. While the run is active, it is the one in progress.
    pub retry: Option<RetryRecord>,
}

/// Work the executor must perform for a node when resuming a fresh guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeStep {
    /// Reuse the latest committed observation without invoking the operation.
    Reuse,
    /// Execute a test that is not finished, or that an unfinished one requires.
    Execute,
    /// Import a VM again, and check that it is the same as before.
    RebuildWorkspace,
}

/// Choose what to execute for one student in a new VM, for a recovery or a retry.
///
/// A new VM has nothing of the previous one. The tests that an unfinished test requires are
/// therefore executed again, and an imported VM is compared with the first one. The other
/// results are reused.
///
/// # Parameters
/// - `plan`: frozen plan object containing the ordered `nodes` array.
/// - `student_id`: student to execute.
/// - `student`: saved results, if there are any.
/// - `retry`: retry in progress, which limits the work to its steps.
///
/// # Returns
/// One step per plan node, in plan order.
pub fn resume_steps(
    plan: &Value,
    student_id: &str,
    student: Option<&Expedient>,
    retry: Option<&RetryRecord>,
) -> Result<Vec<ResumeStep>> {
    let nodes = plan["nodes"]
        .as_array()
        .ok_or("frozen plan nodes missing")?;
    let asked = retry.map(|retry| asked_after(retry, student_id));
    let mut unfinished = BTreeSet::new();
    for node in nodes {
        let id = node["id"].as_str().ok_or("frozen node ID missing")?;
        let after = match &asked {
            None => 0,
            Some(asked) => match asked.get(id) {
                Some(after) => *after,
                None => continue,
            },
        };
        let finished = student
            .and_then(|student| newest_attempt(student, id))
            .is_some_and(|attempt| {
                attempt.number > after
                    && !["interrupted", "cancelled"].contains(&attempt.outcome.as_str())
            });
        if !finished {
            unfinished.insert(id.to_owned());
        }
    }
    let execute = crate::retry::with_required(nodes, &unfinished)?;
    Ok(nodes
        .iter()
        .map(|node| {
            let id = node["id"].as_str().unwrap_or_default();
            let imported = || {
                node["operation"] == "libvirt/import_ova"
                    && student
                        .and_then(|student| latest_attempt(student, id))
                        .is_some_and(|attempt| {
                            crate::sandbox_requirements::successful(
                                &attempt.outcome,
                                attempt.exit_code,
                            )
                        })
            };
            if !execute.iter().any(|test| test == id) {
                ResumeStep::Reuse
            } else if imported() {
                ResumeStep::RebuildWorkspace
            } else {
                ResumeStep::Execute
            }
        })
        .collect())
}

/// Tests of one student in a retry, with the last attempt that each had before it.
pub(crate) fn asked_after<'a>(retry: &'a RetryRecord, student_id: &str) -> BTreeMap<&'a str, u32> {
    retry
        .plan
        .steps
        .iter()
        .filter(|step| step.student == student_id)
        .map(|step| (step.test.as_str(), step.after))
        .collect()
}

/// Determine whether a node depends directly or transitively on an earlier plan node.
///
/// # Parameters
/// - `candidate`: node index whose prerequisites are inspected.
/// - `target`: node index being searched for in the dependency chain.
/// - `nodes`: ordered frozen plan nodes.
/// - `ids`: lookup from node identity to its plan index.
fn depends_on(
    candidate: usize,
    target: usize,
    nodes: &[Value],
    ids: &BTreeMap<&str, usize>,
) -> bool {
    let Some(requirements) = nodes[candidate]["requires"].as_array() else {
        return false;
    };
    requirements.iter().any(|requirement| {
        let dependency = requirement
            .as_str()
            .or_else(|| requirement.get("test").and_then(Value::as_str));
        dependency
            .and_then(|id| ids.get(id).copied())
            .is_some_and(|index| {
                index == target || (index < candidate && depends_on(index, target, nodes, ids))
            })
    })
}

/// Determine whether a frozen node depends transitively on a named ancestor.
///
/// # Parameters
/// - `nodes`: ordered workflow nodes from the frozen plan.
/// - `candidate`: node identity whose prerequisite chain is inspected.
/// - `target`: ancestor identity being searched for.
pub(crate) fn depends_on_node(nodes: &[Value], candidate: &str, target: &str) -> bool {
    let ids = nodes
        .iter()
        .enumerate()
        .filter_map(|(index, node)| node["id"].as_str().map(|id| (id, index)))
        .collect::<BTreeMap<_, _>>();
    let Some(candidate) = ids.get(candidate).copied() else {
        return false;
    };
    let Some(target) = ids.get(target).copied() else {
        return false;
    };
    depends_on(candidate, target, nodes, &ids)
}

/// Return the attempt that gives the result of a test: the newest one that was not lost.
///
/// An attempt lost because of the infrastructure never replaces a good result. It is returned
/// only when there is no other.
///
/// # Parameters
/// - `student`: committed history for one student.
/// - `node_id`: logical node identity from the frozen plan.
pub(crate) fn latest_attempt<'a>(
    student: &'a Expedient,
    node_id: &str,
) -> Option<&'a repository::Attempt> {
    result_of(student.tests.get(node_id)?)
}

/// Choose the attempt that gives the result, among all those of one test.
pub(crate) fn result_of(attempts: &[repository::Attempt]) -> Option<&repository::Attempt> {
    attempts
        .iter()
        .max_by_key(|attempt| (!crate::retry::no_result(attempt), attempt.number))
}

/// Return the last attempt of a test, whatever its result.
pub(crate) fn newest_attempt<'a>(
    student: &'a Expedient,
    node_id: &str,
) -> Option<&'a repository::Attempt> {
    student
        .tests
        .get(node_id)?
        .iter()
        .max_by_key(|attempt| attempt.number)
}
/// Load durable per-student attempts and the run-wide committed-attempt count.
///
/// # Parameters
/// - `run`: run directory containing persisted expedients and status.
pub fn history(run: &Path) -> Result<History> {
    Ok(History {
        students: repository::expedients(run)?
            .into_iter()
            .map(|e| (e.student_id.clone(), e))
            .collect(),
        committed: repository::read_status(run)?.committed_attempts,
        retry: repository::retries(run)?.pop(),
    })
}
/// Return the normalized execution digest for a frozen execution plan.
///
/// # Parameters
/// - `frozen`: frozen run-plan envelope.
pub(crate) fn execution_digest(frozen: &Value) -> Result<String> {
    crate::planning::execution_plan_digest(frozen)
}

/// Read and validate the run's immutable execution-plan snapshot.
///
/// # Parameters
/// - `run`: run directory containing the frozen plan snapshot.
pub fn frozen(run: &Path) -> Result<Value> {
    let value: Value = serde_yaml::from_slice(
        &fs::read(run.join("snapshots/effective-plan.yaml")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    thot_core::run_files::require_supported_schema(
        value["schema_version"].as_str().unwrap_or_default(),
        thot_core::run_files::RUN_PLAN_SCHEMA,
        run,
    )?;
    if value["digest"].as_str() != Some(&execution_digest(&value)?) {
        return Err("frozen plan digest mismatch; retained evidence preserved".into());
    }
    Ok(value)
}
/// Return the students chosen for a run. Empty means the whole class.
///
/// # Parameters
/// - `plan`: frozen plan.
pub(crate) fn selection(plan: &Value) -> Result<Vec<String>> {
    match plan.get("selection") {
        None => Ok(Vec::new()),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|error| format!("frozen student selection is invalid: {error}")),
    }
}
/// Verify that recorded approval matches the frozen run risks and digest.
///
/// # Parameters
/// - `run`: run directory containing approval and status records.
/// - `frozen`: validated frozen plan envelope.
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
/// Check every frozen engine, provider, agent, and operation binary against its digest.
///
/// # Parameters
/// - `frozen`: validated frozen plan envelope containing binary identities.
/// - `catalog`: folder with the installed programs.
/// - `run`: folder that contains the files named in the plan.
pub fn verify_tools(frozen: &Value, catalog: &Path, run: &Path) -> Result<()> {
    let operations = frozen["plan"]["operations"]
        .as_object()
        .ok_or("operations missing")?;
    for (id, operation) in operations {
        if let Some(payload) = operation.get("project_executable") {
            let program: FileReference = serde_json::from_value(payload.clone())
                .map_err(|error| format!("{id}: invalid frozen project executable: {error}"))?;
            if !id.starts_with("extern/")
                || operation["interface"] != "single_v1"
                || operation["implementation"] != "external"
                || program.bytes == 0
                || operation["binary"]["sha256"] != program.sha256
            {
                return Err(format!("{id}: invalid frozen project executable"));
            }
            program
                .read_verified(run, MAX_NATIVE_MODULE_BYTES)
                .map_err(|error| format!("{id}: {error}"))?;
        }
    }
    for value in [
        frozen["plan"]["platform"]["engine"].clone(),
        frozen["plan"]["platform"]["provider"].clone(),
        frozen["plan"]["platform"]["agent"].clone(),
    ]
    .into_iter()
    .chain(
        operations
            .values()
            .filter(|operation| operation.get("project_executable").is_none())
            .map(|o| o["binary"].clone()),
    ) {
        let binary: Binary = serde_json::from_value(value).map_err(|e| e.to_string())?;
        verify_binary(catalog, &binary)?;
    }
    Ok(())
}
/// Reject an absent, symlinked, non-directory, or foreign-owned runtime directory.
///
/// # Parameters
/// - `run`: run directory whose runtime ownership must be checked.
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
/// Reconcile manifest-listed provider resources against the verified frozen configuration.
///
/// # Parameters
/// - `provider`: provider implementation responsible for resource-specific reconciliation.
/// - `run`: run directory containing snapshots and ownership records.
/// - `cache`: shared immutable provider cache directory.
/// - `ownership`: recorder for resources whose durable state changes during reconciliation.
pub fn reconcile(
    provider: &dyn SandboxProvider,
    run: &Path,
    cache: &Path,
    ownership: &mut dyn Ownership,
) -> Result<()> {
    verify_runtime(run)?;
    let frozen = frozen(run)?;
    let configuration = crate::planning::configuration_from_value(
        &frozen["plan"],
        &thot_core::on_demand::Installation::installed().catalog,
        run,
    )?;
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
        if resource
            .provider
            .is_some_and(|provider| provider != configuration.kind)
        {
            return Err(
                "owned resource provider does not match the verified frozen plan; preserved".into(),
            );
        }
        provider.reconcile(&configuration, &resource, run, cache, ownership)?;
    }
    Ok(())
}
/// Verify and describe retained acquisition copies without consulting their original source.
///
/// # Parameters
/// - `run`: run directory containing staged acquisition attempts.
/// - `student`: student history containing acquisition identity and receipt data.
///
/// # Returns
/// Verified, unreleased acquisitions indexed by logical delivery ID.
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
        if availability.release_error.as_deref() == Some("release_pending")
            && fs::symlink_metadata(&path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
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
            serde_json::json!({"available":true,"bytes":bytes,"sha256":hash,"path":path,"attempt":availability.attempt}),
        );
    }
    Ok(values)
}
struct CleanupOwner<'a> {
    writer: &'a repository::RunWriter,
}
impl Ownership for CleanupOwner<'_> {
    /// Persist the provider's reconciled resource state in the run journal.
    ///
    /// # Parameters
    /// - `r`: verified resource whose reconciliation state changed.
    fn commit(&mut self, r: &OwnedResource) -> Result<()> {
        self.writer.record_reconciled_resource(r)
    }
}
/// Remove verified inactive runtime resources owned by one completed run.
///
/// The function reconciles provider resources from the frozen plan before
/// deleting runtime files and preserves any unrecognized or unverifiable data.
///
/// # Parameters
/// - `run`: path to the run directory whose ownership journal is being reconciled.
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
    crate::planning::configuration_from_value(
        &frozen["plan"],
        &thot_core::on_demand::Installation::installed().catalog,
        run,
    )?;
    // Keep recovery and cleanup behind the registry so dispatch always follows
    // the provider kind decoded from the digest-verified frozen plan.
    let provider = crate::providers::ProviderRegistry;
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
        &provider,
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
    let runtime_dir = run.join("runtime");
    for entry in fs::read_dir(&runtime_dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_name() == "shares" {
            remove_empty_owned_directory(&entry.path())?;
            continue;
        }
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
    /// Verify that every staging entry is an owned regular file or directory.
    ///
    /// # Parameters
    /// - `path`: staging path to validate recursively.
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

/// Remove a recognized runtime directory only when it is owned and empty.
///
/// Empty `runtime/shares` parents remain after provider cleanup removes each
/// resource-specific share. Preserve any nonempty, linked, or foreign-owned
/// directory because it may still contain resources outside the journal.
///
/// # Parameters
/// - `path`: runtime directory that may be removed after ownership validation.
fn remove_empty_owned_directory(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(format!(
            "unverifiable runtime {}; preserved",
            path.display()
        ));
    }
    if fs::read_dir(path)
        .map_err(|error| error.to_string())?
        .next()
        .is_some()
    {
        return Err(format!(
            "unrecognized runtime member {}; preserved",
            path.display()
        ));
    }
    fs::remove_dir(path).map_err(|error| error.to_string())
}
/// Create the ownership recorder used by the local agent during recovery.
///
/// # Parameters
/// - `runtime`: private runtime directory used for durable ownership records.
/// - `run_id`: active run identity associated with those records.
pub fn active_owner(runtime: &Path, run_id: &str) -> AgentOwnership {
    AgentOwnership {
        runtime: runtime.into(),
        run_id: run_id.into(),
    }
}

#[cfg(test)]
mod tests;
