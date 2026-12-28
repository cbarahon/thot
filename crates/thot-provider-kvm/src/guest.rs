//! Purpose: Implement the shared user-session KVM guest lifecycle and ownership checks.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-14.

use super::*;
use std::os::{fd::AsRawFd, unix::fs::PermissionsExt};
use std::path::PathBuf;
use thot_core::sandbox_contracts::provider::{
    Baseline, Guest, OwnedResource, Ownership, ProviderConfiguration, StudentEnvironment,
};
use thot_core::{
    on_demand::RelativePath, sandbox_contracts::PlatformCapability, sandbox_protocol::*,
};

/// Hash one file in bounded chunks while honoring the share publication deadline.
///
/// # Parameters
/// - `path`: staged file whose exact bytes are hashed.
/// - `deadline`: absolute deadline checked between reads.
fn hash_until(path: &Path, deadline: std::time::Instant) -> Result<String, String> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let mut file = options.open(path).map_err(|error| error.to_string())?;
    let mut digest = sha2::Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if std::time::Instant::now() >= deadline {
            return Err("input publication exceeded its deadline".into());
        }
        let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// Set a shared delivery file to read-only for host and guest identities.
///
/// The guest student UID can differ from the host owner UID exposed by virtiofs,
/// so the immutable file must allow reads by other guest identities as well.
///
/// # Parameters
/// - `path`: verified delivery file published through the read-only export.
fn set_shared_input_permissions(path: &Path) -> Result<(), String> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o444)).map_err(|error| error.to_string())
}

/// Allow the student process to traverse its isolated guest share root.
///
/// The host keeps the export's parent private, while the guest sees virtiofs
/// ownership independently of host UID values. Each disposable guest receives
/// its own read-only export, so traversal does not expose another student's data.
///
/// # Parameters
/// - `path`: per-guest host directory exported through virtiofs.
fn set_guest_share_directory_permissions(path: &Path) -> Result<(), String> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|error| error.to_string())
}

/// Check that a file used by a VM is the expected file of this run.
///
/// The VM of an interrupted run keeps the old paths when its project is moved. They are
/// accepted only when the old file no longer exists and the rest of the path, which includes
/// the run and the unique ID of the VM, is the same. If the old file exists, the VM belongs
/// to another copy of the project.
///
/// # Parameters
/// - `found`: path that libvirt reports.
/// - `expected`: present path of the file.
/// - `run`: present folder of the run.
fn is_run_file(found: &str, expected: &Path, run: &Path) -> bool {
    let found = Path::new(found);
    found == expected
        || fs::symlink_metadata(found)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            && run
                .parent()
                .and_then(|runs| expected.strip_prefix(runs).ok())
                .is_some_and(|saved| found.ends_with(saved))
}

/// Return the libvirt UUID of a storage pool only when the pool belongs to a VM.
///
/// `virt-install` defines a pool for the folder of the disk and gives it the name of that
/// folder, which is the UUID of the VM. The pool has another UUID of its own.
///
/// # Parameters
/// - `xml`: definition of the pool that libvirt reports.
/// - `vm`: UUID of the owned VM.
/// - `directory`: present overlay folder of the VM.
/// - `run`: present folder of the run.
fn owned_pool(xml: &str, vm: &str, directory: &Path, run: &Path) -> Result<Option<String>, String> {
    let document = roxmltree::Document::parse(xml).map_err(|error| error.to_string())?;
    let pool = document.root_element();
    let value = |parent: roxmltree::Node, name: &str| {
        parent
            .children()
            .find(|node| node.has_tag_name(name))
            .and_then(|node| node.text())
            .map(str::to_owned)
    };
    let path = pool
        .children()
        .find(|node| node.has_tag_name("target"))
        .and_then(|target| value(target, "path"));
    let owned = pool.has_tag_name("pool")
        && pool.attribute("type") == Some("dir")
        && value(pool, "name").as_deref() == Some(vm)
        && directory.file_name().and_then(|name| name.to_str()) == Some(vm)
        && path.is_some_and(|path| is_run_file(&path, directory, run));
    if !owned {
        return Ok(None);
    }
    value(pool, "uuid")
        .map(Some)
        .ok_or_else(|| "owned storage pool has no UUID".into())
}

struct Environment {
    config: ProviderConfiguration,
    /// Present folder of the run that owns the VM.
    run: PathBuf,
    resource: OwnedResource,
    stream: Option<File>,
    capabilities: Vec<PlatformCapability>,
    _lease: File,
    lease_record: PathBuf,
    share_directory: Option<PathBuf>,
    closed: bool,
}
impl Environment {
    fn overlay(&self) -> PathBuf {
        self.resource.overlay.resolve(&self.run)
    }
    fn seed(&self) -> PathBuf {
        self.resource.seed.resolve(&self.run)
    }
    /// Verify that the libvirt UUID still owns the expected disk and seed paths.
    ///
    /// # Parameters
    /// - `self`: guest state holding the configured domain and owned resource record.
    fn verify_domain(&self) -> Result<bool, String> {
        let uuids = run(
            &self.config,
            "virsh",
            &["-c", "qemu:///session", "list", "--all", "--uuid"],
        )?;
        if !uuids.lines().any(|id| id.trim() == self.resource.uuid) {
            return Ok(false);
        }
        let xml = run(
            &self.config,
            "virsh",
            &["-c", "qemu:///session", "dumpxml", &self.resource.uuid],
        )?;
        let document = roxmltree::Document::parse(&xml).map_err(|error| error.to_string())?;
        let named = document
            .descendants()
            .find(|node| node.has_tag_name("name"))
            .and_then(|node| node.text())
            == Some(&self.resource.domain);
        let uses = |attribute: &str, expected: &Path| {
            document.descendants().any(|node| {
                node.has_tag_name("source")
                    && node
                        .attribute(attribute)
                        .is_some_and(|found| is_run_file(found, expected, &self.run))
            })
        };
        let disk = uses("file", &self.overlay());
        let seed = uses("file", &self.seed());
        let share = match (&self.share_directory, &self.resource.share_identity) {
            (Some(path), Some(tag)) => document.descendants().any(|node| {
                node.has_tag_name("filesystem")
                    && node.descendants().any(|child| {
                        child.has_tag_name("source")
                            && child
                                .attribute("dir")
                                .is_some_and(|found| is_run_file(found, path, &self.run))
                    })
                    && node.descendants().any(|child| {
                        child.has_tag_name("target") && child.attribute("dir") == Some(tag)
                    })
                    && node
                        .descendants()
                        .any(|child| child.has_tag_name("readonly"))
            }),
            (None, None) => !document
                .descendants()
                .any(|node| node.has_tag_name("filesystem")),
            _ => false,
        };
        if !named || !disk || !seed || !share {
            return Err("owned guest identity or overlay changed; resources preserved".into());
        }
        Ok(true)
    }
    /// Tell whether libvirt has a storage pool with the name of this VM.
    ///
    /// # Parameters
    /// - `options`: more options of `pool-list`; without them it lists only active pools.
    fn has_pool(&self, options: &[&str]) -> Result<bool, String> {
        let mut args = vec!["-c", "qemu:///session", "pool-list", "--name"];
        args.extend(options);
        let names = run(&self.config, "virsh", &args)?;
        Ok(names.lines().any(|name| name.trim() == self.resource.uuid))
    }
    /// Remove the storage pool that `virt-install` defined for the overlay folder.
    ///
    /// Only the definition is removed: `pool-destroy` stops a pool and keeps its files. A pool
    /// with the same name but another folder is not ours and is left as it is.
    ///
    /// # Parameters
    /// - `directory`: overlay folder of this VM.
    fn remove_pool(&self, directory: &Path) -> Result<(), String> {
        if !self.has_pool(&["--all"])? {
            return Ok(());
        }
        let virsh = |command: &str, pool: &str| {
            run(
                &self.config,
                "virsh",
                &["-c", "qemu:///session", command, pool],
            )
        };
        let xml = virsh("pool-dumpxml", &self.resource.uuid)?;
        let Some(pool) = owned_pool(&xml, &self.resource.uuid, directory, &self.run)? else {
            return Ok(());
        };
        if self.has_pool(&[])? {
            virsh("pool-destroy", &pool)?;
        }
        // A transient pool disappears when it stops.
        if self.has_pool(&["--all"])? {
            virsh("pool-undefine", &pool)?;
        }
        Ok(())
    }
}
impl Guest for Environment {
    /// Return the authenticated VSOCK protocol stream.
    ///
    /// # Parameters
    /// - `self`: live guest connection.
    fn channel(&mut self) -> &mut File {
        self.stream.as_mut().expect("authenticated guest")
    }
    /// Return platform capabilities authenticated during guest handshake.
    ///
    /// # Parameters
    /// - `self`: live guest connection.
    fn capabilities(&self) -> &[PlatformCapability] {
        &self.capabilities
    }
    /// Negotiate and transfer only modules announced for the authenticated clone.
    ///
    /// # Parameters
    /// - `self`: live guest connection and owner identity.
    /// - `offer`: run and student scoped module offer.
    /// - `blobs`: verified module bytes keyed by digest.
    /// - `deadline`: absolute transfer deadline.
    fn negotiate_modules(
        &mut self,
        offer: ModuleOffer,
        blobs: &std::collections::BTreeMap<String, Vec<u8>>,
        deadline: std::time::Instant,
    ) -> Result<(), StepError> {
        if offer.run_id != self.resource.run_id || offer.unit_id != self.resource.student_id {
            return Err("module offer is outside the authenticated student session".into());
        }
        for operation in &offer.operations {
            for required in &operation.capabilities {
                if !self.capabilities.contains(required) {
                    return Err(format!(
                        "guest lacks module capability {}@{}",
                        required.id, required.version
                    )
                    .into());
                }
            }
        }
        crate::transfer::negotiate_modules(self.channel(), offer, blobs, deadline)
    }
    /// Publish an immutable verified delivery into the private export and verify guest acknowledgment.
    ///
    /// # Parameters
    /// - `self`: live guest connection and per-student export directory.
    /// - `input`: host-verified staging copy and frozen delivery identity.
    /// - `deadline`: absolute VSOCK request deadline.
    fn publish_input(
        &mut self,
        input: &thot_core::sandbox_contracts::provider::VerifiedInput,
        deadline: std::time::Instant,
    ) -> Result<thot_core::sandbox_contracts::provider::GuestInput, StepError> {
        use std::os::unix::fs::PermissionsExt;
        let directory = self
            .share_directory
            .as_ref()
            .ok_or("read-only input sharing is disabled")?;
        set_guest_share_directory_permissions(directory)?;
        let share_mode = fs::metadata(directory)
            .map_err(|error| error.to_string())?
            .permissions()
            .mode()
            & 0o777;
        if share_mode & 0o055 != 0o055 {
            return Err(format!(
                "guest input export root is not traversable (mode {share_mode:04o})"
            )
            .into());
        }
        let staged = fs::symlink_metadata(&input.staged_path).map_err(|error| error.to_string())?;
        if staged.file_type().is_symlink()
            || !staged.is_file()
            || staged.permissions().mode() & 0o222 != 0
            || staged.len() != input.bytes
            || hash_until(&input.staged_path, deadline)? != input.sha256
        {
            return Err("host staging input changed before publication".into());
        }
        let filename = format!(
            "delivery-{}",
            input
                .delivery_id
                .as_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let published = directory.join(&filename);
        if fs::symlink_metadata(&published).is_err() {
            if fs::hard_link(&input.staged_path, &published).is_err() {
                let mut source =
                    File::open(&input.staged_path).map_err(|error| error.to_string())?;
                let mut target = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o400)
                    .open(&published)
                    .map_err(|error| error.to_string())?;
                let mut copied = 0u64;
                let mut buffer = [0u8; 64 * 1024];
                loop {
                    if std::time::Instant::now() >= deadline {
                        let _ = fs::remove_file(&published);
                        return Err(StepError::new(
                            FailureKind::Timeout,
                            "read-only export copy exceeded its deadline",
                        ));
                    }
                    let count = source
                        .read(&mut buffer)
                        .map_err(|error| error.to_string())?;
                    if count == 0 {
                        break;
                    }
                    copied = copied.saturating_add(count as u64);
                    if copied > input.bytes {
                        let _ = fs::remove_file(&published);
                        return Err("read-only export copy exceeded the verified byte count".into());
                    }
                    target
                        .write_all(&buffer[..count])
                        .map_err(|error| error.to_string())?;
                }
                if copied != input.bytes {
                    let _ = fs::remove_file(&published);
                    return Err("read-only export copy was truncated".into());
                }
                target.sync_all().map_err(|error| error.to_string())?;
                if hash_until(&published, deadline)? != input.sha256 {
                    let _ = fs::remove_file(&published);
                    return Err("read-only export copy digest mismatch".into());
                }
            }
        } else {
            let metadata = fs::symlink_metadata(&published).map_err(|error| error.to_string())?;
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.permissions().mode() & 0o222 != 0
                || metadata.len() != input.bytes
                || hash_until(&published, deadline)? != input.sha256
            {
                return Err("existing read-only publication conflicts with verified input".into());
            }
        }
        set_shared_input_permissions(&published)?;
        File::open(directory)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| error.to_string())?;
        let tag = self
            .resource
            .share_identity
            .as_ref()
            .ok_or("read-only share tag missing")?
            .clone();
        let run_id = self.resource.run_id.clone();
        let student_id = self.resource.student_id.clone();
        vsock::socket_deadline(
            self.channel(),
            deadline
                .saturating_duration_since(std::time::Instant::now())
                .as_secs()
                .max(1)
                .min(u64::from(u32::MAX)) as u32,
        )?;
        write_frame(
            self.channel(),
            &AgentRequest::PublishInput(PublishInputDescriptor {
                run_id: run_id.clone(),
                student_unit_id: student_id.clone(),
                tag,
                filename,
                sha256: input.sha256.clone(),
            }),
        )?;
        match read_frame::<_, AgentResponse>(self.channel())? {
            AgentResponse::InputMounted(response)
                if response.run_id == run_id
                    && response.student_unit_id == student_id
                    && response.sha256 == input.sha256
                    && response.read_only =>
            {
                Ok(thot_core::sandbox_contracts::provider::GuestInput {
                    path: response.path,
                    sha256: response.sha256,
                })
            }
            AgentResponse::ProtocolError(error) => Err(error.error_message.into()),
            _ => Err("guest input publication acknowledgment mismatch".into()),
        }
    }
    /// Detach the guest mount before host staging release.
    ///
    /// # Parameters
    /// - `self`: active guest session.
    /// - `deadline`: absolute VSOCK request deadline.
    fn detach_inputs(&mut self, deadline: std::time::Instant) -> Result<(), String> {
        if self.share_directory.is_none() {
            return Ok(());
        }
        let run_id = self.resource.run_id.clone();
        let student_id = self.resource.student_id.clone();
        vsock::socket_deadline(
            self.channel(),
            deadline
                .saturating_duration_since(std::time::Instant::now())
                .as_secs()
                .max(1)
                .min(u64::from(u32::MAX)) as u32,
        )?;
        write_frame(
            self.channel(),
            &AgentRequest::DetachInputs {
                run_id: run_id.clone(),
                student_unit_id: student_id.clone(),
            },
        )
        .map_err(|error| error.to_string())?;
        match read_frame::<_, AgentResponse>(self.channel()).map_err(|error| error.to_string())? {
            AgentResponse::InputsDetached {
                run_id,
                student_unit_id,
            } if run_id == self.resource.run_id && student_unit_id == self.resource.student_id => {
                Ok(())
            }
            AgentResponse::ProtocolError(error) => Err(error.error_message),
            _ => Err("guest input detach acknowledgment mismatch".into()),
        }
    }
    /// Shut down and remove only resources still matching the ownership record.
    ///
    /// # Parameters
    /// - `self`: live guest lifecycle state.
    /// - `ownership`: durable journal for destruction state transitions.
    fn close(&mut self, ownership: &mut dyn Ownership) -> Result<(), String> {
        if self.closed {
            return Ok(());
        }
        if self.resource.state != "removed" {
            self.resource.state = "destroying".into();
            ownership.commit(&self.resource)?;
            if self.verify_domain()? {
                run(
                    &self.config,
                    "virsh",
                    &["-c", "qemu:///session", "destroy", &self.resource.uuid],
                )?;
            }
            if self.verify_domain()? {
                return Err("owned domain remains after destruction".into());
            }
            let uuids = run(
                &self.config,
                "virsh",
                &["-c", "qemu:///session", "list", "--all", "--uuid"],
            )?;
            for uuid in uuids.lines().filter(|line| !line.trim().is_empty()) {
                let xml = run(
                    &self.config,
                    "virsh",
                    &["-c", "qemu:///session", "dumpxml", uuid.trim()],
                )?;
                let document =
                    roxmltree::Document::parse(&xml).map_err(|error| error.to_string())?;
                if document
                    .descendants()
                    .any(|node| node.attribute("file") == self.overlay().to_str())
                {
                    return Err("overlay is referenced by another guest; files preserved".into());
                }
            }
            self.stream.take();
            if let Some(share) = &self.share_directory {
                match fs::remove_dir_all(share) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.to_string()),
                }
                sync(share.parent().ok_or("missing share parent")?)?;
            }
            let overlay = self.overlay();
            let directory = overlay.parent().ok_or("missing owned directory")?;
            if directory.file_name().and_then(|name| name.to_str()) != Some(&self.resource.uuid) {
                return Err("invalid owned guest directory".into());
            }
            // Before the folder, so that an interrupted cleanup is repeated with both.
            self.remove_pool(directory)?;
            match fs::remove_dir_all(directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
            sync(directory.parent().unwrap())?;
            self.resource.state = "removed".into();
        }
        ownership.commit(&self.resource)?;
        match fs::remove_file(&self.lease_record) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        sync(self.lease_record.parent().unwrap())?;
        self.closed = true;
        Ok(())
    }
}
impl Drop for Environment {
    /// Close the protocol stream when the guest wrapper is dropped.
    ///
    /// # Parameters
    /// - `self`: guest state being dropped.
    fn drop(&mut self) {
        if !self.closed && self.verify_domain().unwrap_or(false) {
            let _ = run(
                &self.config,
                "virsh",
                &["-c", "qemu:///session", "destroy", &self.resource.uuid],
            );
        }
        // Uncommitted cleanup is reconciled from the engine's ownership record.
    }
}

/// Create a private Alpine or Debian guest clone and journal it before launch.
///
/// # Parameters
/// - `config`: resolved provider configuration.
/// - `baseline`: verified reusable baseline and cache lease.
/// - `request`: run, project, platform, student, runtime, and cancellation identity.
/// - `ownership`: durable resource journal interface.
pub fn create(
    config: &ProviderConfiguration,
    baseline: &Baseline,
    request: &StudentEnvironment,
    ownership: &mut dyn Ownership,
) -> Result<Box<dyn Guest>, StepError> {
    config.validate()?;
    crate::verify_guest_network(config)?;
    if !matches!(
        config.kind,
        thot_core::sandbox_contracts::ProviderKind::KvmAlpine
            | thot_core::sandbox_contracts::ProviderKind::KvmDebian
    ) {
        return Err("unsupported KVM provider kind".into());
    }
    crate::verify_agent(config)?;
    let baseline_directory = baseline.disk.parent().ok_or("invalid baseline path")?;
    let baseline_metadata =
        fs::symlink_metadata(&baseline.disk).map_err(|error| error.to_string())?;
    let provider_cache = match config.kind {
        thot_core::sandbox_contracts::ProviderKind::KvmAlpine => "alpine",
        thot_core::sandbox_contracts::ProviderKind::KvmDebian => "debian",
        _ => return Err("unsupported KVM provider kind".into()),
    };
    if baseline.disk.file_name().and_then(|name| name.to_str()) != Some("baseline.qcow2")
        || baseline_directory
            .file_name()
            .and_then(|name| name.to_str())
            != Some(&baseline.key)
        || baseline_directory
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            != Some(provider_cache)
        || !baseline_metadata.is_file()
        || baseline_metadata.file_type().is_symlink()
        || baseline_metadata.permissions().mode() & 0o222 != 0
    {
        return Err("baseline does not match the selected provider cache identity".into());
    }
    let runtime = request
        .runtime
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if runtime.file_name().and_then(|name| name.to_str()) != Some("runtime")
        || runtime
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
            != Some(&request.run_id)
    {
        return Err("guest runtime does not belong to this run".into());
    }
    check_space(&runtime, u64::from(config.disk_gib) * 1024 * 1024 * 1024)?;
    let uuid = uuid::Uuid::new_v4().to_string();
    let directory = runtime.join("overlays").join(&uuid);
    let share_directory =
        (config.input_mode == "share").then(|| runtime.join("shares").join(&uuid));
    let domain = format!("thot-{}", uuid);
    let leases = baseline
        .disk
        .parent()
        .and_then(Path::parent)
        .ok_or("invalid baseline cache path")?
        .join("leases")
        .join(&baseline.key);
    fs::create_dir_all(&leases).map_err(|error| error.to_string())?;
    sync(
        leases
            .parent()
            .and_then(Path::parent)
            .ok_or("invalid cache lease root")?,
    )?;
    sync(leases.parent().unwrap())?;
    let lease_record = leases.join(format!("{uuid}.json"));
    let run_root = runtime.parent().ok_or("invalid guest runtime")?;
    let cache = baseline_directory
        .ancestors()
        .nth(2)
        .ok_or("invalid baseline cache path")?;
    let resource = OwnedResource {
        run_id: request.run_id.clone(),
        project_id: request.project_id.clone(),
        platform_id: request.platform_id.clone(),
        provider: Some(config.kind),
        share_identity: share_directory.as_ref().map(|_| uuid.clone()),
        student_id: request.student_id.clone(),
        domain: domain.clone(),
        uuid: uuid.clone(),
        overlay: RelativePath::below(run_root, &directory.join("disk.qcow2"))?,
        baseline: RelativePath::below(cache, &baseline.disk)?,
        cache_key: baseline.key.clone(),
        cache_lease: RelativePath::below(cache, &lease_record)?,
        seed: RelativePath::below(run_root, &directory.join("seed.iso"))?,
        state: "intent".into(),
    };
    ownership.commit(&resource)?;
    write(
        &lease_record,
        &serde_json::to_vec(&resource).map_err(|error| error.to_string())?,
    )?;
    let mut guest = Environment {
        config: config.clone(),
        run: run_root.to_owned(),
        resource,
        stream: None,
        capabilities: vec![],
        _lease: baseline
            .lease
            .try_clone()
            .map_err(|error| error.to_string())?,
        lease_record,
        share_directory: share_directory.clone(),
        closed: false,
    };
    let result = (|| -> Result<(), StepError> {
        fs::create_dir_all(runtime.join("overlays")).map_err(|error| error.to_string())?;
        sync(&runtime)?;
        fs::create_dir(&directory).map_err(|error| error.to_string())?;
        if let Some(share) = &share_directory {
            fs::create_dir_all(share.parent().ok_or("share path has no parent")?)
                .map_err(|error| error.to_string())?;
            fs::create_dir(share).map_err(|error| error.to_string())?;
            set_guest_share_directory_permissions(share)?;
            sync(share.parent().unwrap())?;
        }
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .map_err(|error| error.to_string())?;
        sync(directory.parent().unwrap())?;
        run(
            config,
            "qemu-img",
            &[
                "create",
                "-f",
                "qcow2",
                "-F",
                "qcow2",
                "-b",
                text(&baseline.disk)?,
                text(&guest.overlay())?,
            ],
        )?;
        let listener = vsock::vsock_listener(0)?;
        let mut address: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
        let mut length = std::mem::size_of_val(&address) as libc::socklen_t;
        if unsafe {
            libc::getsockname(
                listener.as_raw_fd(),
                (&mut address as *mut libc::sockaddr_vm).cast(),
                &mut length,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().to_string().into());
        }
        let mut random = [0u8; 32];
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut random))
            .map_err(|error| error.to_string())?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut files = vec![
            serde_json::json!({"path":"/etc/thot-agent-token","permissions":"0400","content":token}),
        ];
        let mut commands = vec![
            serde_json::json!(["mkdir", "-p", "/work/student"]),
            serde_json::json!(["chown", "1001:1001", "/work/student"]),
            serde_json::json!(["chmod", "0700", "/work/student"]),
        ];
        match config.kind {
            thot_core::sandbox_contracts::ProviderKind::KvmDebian => {
                files.push(serde_json::json!({
                    "path":"/etc/thot-agent.env", "permissions":"0600",
                    "content":format!("THOT_PORT={}\nTHOT_RUN_ID={}\nTHOT_STUDENT_ID={}\nTHOT_PROVIDER={}\n", address.svm_port, request.run_id, request.student_id, config.kind.id())
                }));
                commands.push(serde_json::json!([
                    "systemctl",
                    "start",
                    "--no-block",
                    "thot-agent.service"
                ]));
                // The baseline already enables this unit. It starts after
                // cloud-final; cloud-init only queues the start after writing
                // the per-run environment file, avoiding a blocking cycle.
            }
            thot_core::sandbox_contracts::ProviderKind::KvmAlpine => {
                // The baseline already has the agent. cloud-init takes many seconds to
                // read a file of that size from the seed.
                commands.push(serde_json::json!([
                    "/usr/local/bin/thot-agent",
                    "2",
                    &address.svm_port.to_string(),
                    "/etc/thot-agent-token",
                    &request.run_id,
                    &request.student_id,
                    config.kind.id()
                ]));
            }
            _ => return Err("unsupported KVM provider kind".into()),
        }
        // The agent launches native modules with UID/GID 1001; declare that
        // group ID so libvirt's NSS lookup can resolve the demoted process.
        let mut user = serde_json::json!({
            "groups":[{"thot-student":{"gid":1001}},{"thot-credentials":{"gid":1002}}],
            "users":[{"name":"thot-student","uid":1001,"primary_group":"thot-student","shell":"/bin/bash","lock_passwd":true,"sudo":[]}],
            "write_files":files,
            "runcmd":commands
        });
        if matches!(
            config.guest_network,
            thot_core::sandbox_contracts::provider::GuestNetwork::Disabled
        ) {
            user["network"] = serde_json::json!({"config":"disabled"});
        }
        let user_path = directory.join("user-data");
        let meta_path = directory.join("meta-data");
        let network_path = directory.join("network-config");
        write(
            &user_path,
            format!(
                "#cloud-config\n{}",
                serde_json::to_string(&user).map_err(|error| error.to_string())?
            )
            .as_bytes(),
        )?;
        write(
            &meta_path,
            serde_json::json!({
                "instance-id":uuid,
                "local-hostname":domain,
                "dsmode":"local"
            })
            .to_string()
            .as_bytes(),
        )?;
        let seed_path = guest.seed();
        let mut seed_args = vec![text(&seed_path)?, text(&user_path)?, text(&meta_path)?];
        if matches!(
            config.guest_network,
            thot_core::sandbox_contracts::provider::GuestNetwork::UserNat
        ) {
            let mac = format!(
                "52:54:00:{}:{}:{}",
                &uuid.replace('-', "")[..2],
                &uuid.replace('-', "")[2..4],
                &uuid.replace('-', "")[4..6]
            );
            write(&network_path, format!("version: 2\nethernets:\n  thot0:\n    match: {{macaddress: {mac}}}\n    dhcp4: true\n    dhcp6: true\n").as_bytes())?;
            seed_args.extend(["--network-config", text(&network_path)?]);
        }
        run(config, "cloud-localds", &seed_args)?;
        fs::set_permissions(&seed_path, fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())?;
        fs::remove_file(user_path)
            .and_then(|_| fs::remove_file(meta_path))
            .map_err(|error| error.to_string())?;
        if network_path.exists() {
            fs::remove_file(network_path).map_err(|e| e.to_string())?;
        }
        sync(&directory)?;
        // Without a bus, `--osinfo generic` gives an emulated IDE disk, which starts more slowly.
        let disk = format!("{},format=qcow2,bus=virtio", guest.overlay().display());
        let seed = format!("{},device=cdrom", seed_path.display());
        let memory_backing = "source.type=memfd,access.mode=shared";
        let filesystem = guest.share_directory.as_ref().map(|path| {
            format!(
                "source={},target={},driver.type=virtiofs,readonly=yes",
                path.display(),
                guest.resource.share_identity.as_deref().unwrap_or_default()
            )
        });
        let memory = config.memory_mib.to_string();
        let cpus = config.cpus.to_string();
        let network_argument = match &config.guest_network {
            thot_core::sandbox_contracts::provider::GuestNetwork::UserNat => {
                let compact = uuid.replace('-', "");
                format!(
                    "user,model=virtio,mac=52:54:00:{}:{}:{}",
                    &compact[..2],
                    &compact[2..4],
                    &compact[4..6]
                )
            }
            network => network_argument(network)?,
        };
        let mut args = vec![
            "--connect",
            "qemu:///session",
            "--name",
            &domain,
            "--uuid",
            &uuid,
            "--import",
            "--osinfo",
            "generic",
            "--memory",
            &memory,
            "--vcpus",
            &cpus,
            "--cpu",
            "host-passthrough",
            "--disk",
            &disk,
            "--disk",
            &seed,
            "--network",
            &network_argument,
            "--vsock",
            "cid.auto=yes",
            "--graphics",
            "none",
            "--noautoconsole",
            "--transient",
            "--wait=0",
        ];
        args.extend(video_arguments(config.kind));
        if let Some(filesystem) = &filesystem {
            args.extend([
                "--memorybacking",
                memory_backing,
                "--filesystem",
                filesystem,
            ]);
        }
        run(config, "virt-install", &args)?;
        if !guest.verify_domain()? {
            return Err("guest domain did not appear".into());
        }
        guest.resource.state = "active".into();
        ownership.commit(&guest.resource)?;
        let xml = run(
            config,
            "virsh",
            &["-c", "qemu:///session", "dumpxml", &uuid],
        )?;
        let document = roxmltree::Document::parse(&xml).map_err(|error| error.to_string())?;
        validate_guest_network_xml(&config.guest_network, &xml)?;
        let cid = document
            .descendants()
            .find(|node| node.has_tag_name("cid"))
            .and_then(|node| node.attribute("address"))
            .and_then(|cid| cid.parse::<u32>().ok())
            .ok_or("guest has no assigned VSOCK CID")?;
        let (mut stream, peer) = vsock::accept_vsock(
            &listener,
            config.guest_boot_timeout_seconds,
            &request.cancel,
        )?;
        if peer != cid {
            return Err("guest VSOCK peer does not match the owned domain".into());
        }
        vsock::socket_deadline(&stream, config.guest_boot_timeout_seconds)?;
        let nonce = uuid::Uuid::new_v4().to_string();
        write_frame(
            &mut stream,
            &AgentRequest::Handshake(HandshakeRequest {
                protocol_version: ALPINE_PROTOCOL_VERSION,
                run_id: request.run_id.clone(),
                student_unit_id: request.student_id.clone(),
                expected_peer_cid: "2".into(),
                nonce: nonce.clone(),
                secret: token,
                wait_for_network: needs_internet(&config.guest_network),
            }),
        )?;
        match read_frame::<_, AgentResponse>(&mut stream)? {
            AgentResponse::Handshake(response)
                if response.protocol_version == ALPINE_PROTOCOL_VERSION
                    && response.nonce == nonce
                    && response
                        .supported_versions
                        .contains(&ALPINE_PROTOCOL_VERSION)
                    && response.native_target.as_deref() == Some(ALPINE_NATIVE_TARGET) =>
            {
                if needs_internet(&config.guest_network)
                    && response.guest_network_ready != Some(true)
                {
                    return Err("Internet-enabled guest did not obtain DHCP, a default route, and DNS before agent startup".into());
                }
                for required in [
                    "observation.raw-files",
                    "delivery.request",
                    "task.progress",
                    "files.stage",
                    "files.sha256",
                    "module.native-args-context",
                    "module.linux-x86_64-elf",
                ] {
                    if !response
                        .capabilities
                        .iter()
                        .any(|capability| capability.id == required && capability.version == 1)
                    {
                        return Err(format!("guest lacks required capability {required}@1").into());
                    }
                }
                if config.input_mode == "share"
                    && !response.capabilities.iter().any(|capability| {
                        capability.id == "virtiofs.input" && capability.version == 1
                    })
                {
                    return Err("guest agent lacks required capability virtiofs.input@1".into());
                }
                guest.capabilities = response.capabilities;
            }
            _ => return Err("guest authentication or ABI negotiation failed".into()),
        }
        guest.stream = Some(stream);
        guest.resource.state = "authenticated".into();
        ownership.commit(&guest.resource)?;
        Ok(())
    })();
    match result {
        Ok(()) => Ok(Box::new(guest)),
        Err(error) => {
            let diagnostic = if guest.stream.is_none() && error.retryable() {
                capture_cloud_init_output(&guest.config, &guest.resource.uuid, &guest.overlay())
                    .ok()
            } else {
                None
            };
            if let Err(cleanup) = guest.close(ownership) {
                // The old VM may still exist, so another one must not replace it.
                return Err(format!("{error}; cleanup requires reconciliation: {cleanup}").into());
            }
            match diagnostic {
                Some(diagnostic) if !diagnostic.is_empty() => Err(StepError::new(
                    error.kind,
                    format!("{error}; guest cloud-init output tail: {diagnostic}"),
                )),
                _ => Err(error),
            }
        }
    }
}

/// Tell whether a guest must have Internet access before its first test.
///
/// The others have no default route, so waiting for one would lose 30 seconds per student.
///
/// # Parameters
/// - `network`: network mode of the student guest.
fn needs_internet(network: &thot_core::sandbox_contracts::provider::GuestNetwork) -> bool {
    use thot_core::sandbox_contracts::provider::GuestNetwork;
    matches!(network, GuestNetwork::UserNat)
}

/// Give Debian a video card, although nothing shows its screen.
///
/// The GRUB of its image uses a graphical terminal. Without a video card, a VM with a virtio
/// disk restarts again and again before Linux starts.
///
/// # Parameters
/// - `kind`: provider of the student guest.
fn video_arguments(kind: thot_core::sandbox_contracts::ProviderKind) -> &'static [&'static str] {
    match kind {
        thot_core::sandbox_contracts::ProviderKind::KvmDebian => &["--video", "vga"],
        _ => &[],
    }
}

fn network_argument(
    network: &thot_core::sandbox_contracts::provider::GuestNetwork,
) -> Result<String, String> {
    use thot_core::sandbox_contracts::provider::GuestNetwork;
    match network {
        GuestNetwork::Disabled => Ok("none".into()),
        GuestNetwork::UserNat => Ok("user,model=virtio".into()),
        GuestNetwork::Isolated { name }
            if !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)) =>
        {
            Ok(format!("network={name}"))
        }
        GuestNetwork::Isolated { .. } => Err("invalid isolated network name".into()),
    }
}

fn validate_guest_network_xml(
    network: &thot_core::sandbox_contracts::provider::GuestNetwork,
    xml: &str,
) -> Result<(), String> {
    use thot_core::sandbox_contracts::provider::GuestNetwork;
    let document = roxmltree::Document::parse(xml).map_err(|error| error.to_string())?;
    let interfaces = document
        .descendants()
        .filter(|node| node.has_tag_name("interface"))
        .collect::<Vec<_>>();
    match network {
        GuestNetwork::Disabled if interfaces.is_empty() => Ok(()),
        GuestNetwork::Disabled => Err("offline student guest unexpectedly has a NIC".into()),
        GuestNetwork::UserNat if interfaces.len() == 1 => {
            let interface = interfaces[0];
            if interface.attribute("type") != Some("user")
                || interface
                    .descendants()
                    .any(|node| node.has_tag_name("source"))
                || interface
                    .descendants()
                    .any(|node| node.has_tag_name("port"))
            {
                return Err("Internet guest NIC is not an unforwarded userspace interface".into());
            }
            Ok(())
        }
        GuestNetwork::UserNat => Err("Internet guest must have exactly one userspace NIC".into()),
        GuestNetwork::Isolated { name } if interfaces.len() == 1 => {
            let interface = interfaces[0];
            let source = interface
                .children()
                .find(|node| node.has_tag_name("source"));
            if interface.attribute("type") != Some("network")
                || source.and_then(|node| node.attribute("network")) != Some(name.as_str())
            {
                return Err(
                    "student guest NIC does not match the selected isolated network".into(),
                );
            }
            Ok(())
        }
        GuestNetwork::Isolated { .. } => {
            Err("isolated student guest must have exactly one NIC".into())
        }
    }
}

/// Stop an unresponsive owned guest and collect bounded cloud-init log tails.
///
/// This diagnostic is read after the domain is stopped and before normal ownership
/// cleanup removes its overlay. The logs contain boot diagnostics, not the private
/// VSOCK token written by `write_files`.
///
/// # Parameters
/// - `config`: provider configuration used for bounded libvirt and guestfs commands.
/// - `uuid`: identity of the verified owned guest that did not start.
/// - `overlay`: its disk, inspected after the guest stops.
fn capture_cloud_init_output(
    config: &ProviderConfiguration,
    uuid: &str,
    overlay: &Path,
) -> Result<String, String> {
    run(config, "virsh", &["-c", "qemu:///session", "destroy", uuid])?;
    let overlay = text(overlay)?;
    run(
        config,
        "sh",
        &[
            "-c",
            "for log in /var/log/cloud-init.log /var/log/cloud-init-output.log; do printf '\\n--- %s ---\\n' \"$log\"; virt-cat -a \"$1\" \"$log\" 2>/dev/null | tail -c 4096; done",
            "sh",
            overlay,
        ],
    )
}

/// Validate lexical ownership, every existing ancestor and the independent lease identity
/// before constructing a destructor-capable environment.
pub fn reconcile(
    config: &ProviderConfiguration,
    resource: &OwnedResource,
    run_root: &Path,
    cache: &Path,
    ownership: &mut dyn Ownership,
) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let run_root = run_root.canonicalize().map_err(|e| e.to_string())?;
    let cache = cache.canonicalize().map_err(|e| e.to_string())?;
    // Saved paths are relative, so an interrupted run is recognised after its project moves.
    let overlay = resource.overlay.resolve(&run_root);
    let seed = resource.seed.resolve(&run_root);
    let uuid = uuid::Uuid::parse_str(&resource.uuid).map_err(|e| e.to_string())?;
    thot_core::sandbox_contracts::validate_sha256(&resource.cache_key)
        .map_err(|e| e.to_string())?;
    let directory = run_root.join("runtime/overlays").join(&resource.uuid);
    let share_directory = run_root.join("runtime/shares").join(&resource.uuid);
    let expected_share = (config.input_mode == "share").then(|| resource.uuid.clone());
    let provider_cache = match config.kind {
        thot_core::sandbox_contracts::ProviderKind::KvmAlpine => "alpine",
        thot_core::sandbox_contracts::ProviderKind::KvmDebian => "debian",
        _ => return Err("unsupported KVM provider kind".into()),
    };
    let baseline = cache
        .join(provider_cache)
        .join(&resource.cache_key)
        .join("baseline.qcow2");
    let lease = cache
        .join(provider_cache)
        .join("leases")
        .join(&resource.cache_key)
        .join(format!("{}.json", resource.uuid));
    if resource.provider != Some(config.kind)
        || resource.share_identity != expected_share
        || uuid.to_string() != resource.uuid
        || resource.domain != format!("thot-{uuid}")
        || run_root.file_name().and_then(|n| n.to_str()) != Some(&resource.run_id)
        || overlay != directory.join("disk.qcow2")
        || seed != directory.join("seed.iso")
        || resource.baseline.resolve(&cache) != baseline
        || resource.cache_lease.resolve(&cache) != lease
        || !["intent", "active", "authenticated", "destroying", "removed"]
            .contains(&resource.state.as_str())
    {
        return Err("unverifiable resource ownership or paths; resources preserved".into());
    }
    let check = |root: &Path, path: &Path| -> Result<(), String> {
        let mut current = root.to_path_buf();
        for part in path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .components()
        {
            current.push(part);
            match fs::symlink_metadata(&current) {
                Ok(meta)
                    if meta.file_type().is_symlink()
                        || meta.uid() != unsafe { libc::geteuid() } =>
                {
                    return Err(format!(
                        "unverifiable resource path {}; preserved",
                        current.display()
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    };
    check(&run_root, &overlay)?;
    check(&run_root, &seed)?;
    if resource.share_identity.is_some() {
        check(&run_root, &share_directory)?;
    }
    check(&cache, &baseline)?;
    check(&cache, &lease)?;
    if lease.exists() {
        let recorded: OwnedResource =
            serde_json::from_slice(&fs::read(&lease).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if recorded.run_id != resource.run_id
            || recorded.project_id != resource.project_id
            || recorded.platform_id != resource.platform_id
            || recorded.provider != resource.provider
            || recorded.share_identity != resource.share_identity
            || recorded.student_id != resource.student_id
            || recorded.uuid != resource.uuid
            || recorded.overlay != resource.overlay
            || recorded.baseline != resource.baseline
            || recorded.seed != resource.seed
        {
            return Err("lease identity mismatch; resources preserved".into());
        }
    } else if directory.exists() {
        return Err("owned files lack their cache lease record; resources preserved".into());
    }
    // Lease files may not exist when the engine died immediately after intent acknowledgment.
    let file = if baseline.parent().unwrap().join("lease").exists() {
        File::open(baseline.parent().unwrap().join("lease")).map_err(|e| e.to_string())?
    } else {
        File::open("/dev/null").map_err(|e| e.to_string())?
    };
    file.lock_shared().map_err(|e| e.to_string())?;
    let mut environment = Environment {
        config: config.clone(),
        run: run_root.clone(),
        resource: resource.clone(),
        stream: None,
        capabilities: vec![],
        _lease: file,
        lease_record: lease,
        share_directory: resource
            .share_identity
            .as_ref()
            .map(|_| run_root.join("runtime/shares").join(&resource.uuid)),
        closed: true,
    };
    check(&cache, &baseline.parent().unwrap().join("lease"))?;
    if directory.exists() {
        for entry in fs::read_dir(&directory).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let meta = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
            if !meta.is_file()
                || meta.uid() != unsafe { libc::geteuid() }
                || !["disk.qcow2", "seed.iso", "user-data", "meta-data"]
                    .contains(&entry.file_name().to_str().unwrap_or(""))
            {
                return Err("unrecognized owned-directory member; resources preserved".into());
            }
        }
    }
    if resource.share_identity.is_some() && share_directory.exists() {
        for entry in fs::read_dir(&share_directory).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let metadata = fs::symlink_metadata(entry.path()).map_err(|error| error.to_string())?;
            let name = entry.file_name();
            let name = name.to_str().unwrap_or_default();
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.permissions().mode() & 0o222 != 0
                || !name.strip_prefix("delivery-").is_some_and(|id| {
                    !id.is_empty()
                        && id.len() % 2 == 0
                        && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            {
                return Err("unrecognized owned share member; resources preserved".into());
            }
        }
    }
    if !environment.lease_record.exists() && environment.verify_domain()? {
        return Err("domain lacks an independent lease identity; resources preserved".into());
    }
    if overlay.exists() {
        let info = run(
            config,
            "qemu-img",
            &["info", "--force-share", "--output=json", text(&overlay)?],
        )?;
        let info: serde_json::Value = serde_json::from_str(&info).map_err(|e| e.to_string())?;
        if info["full-backing-filename"].as_str() != baseline.to_str() {
            return Err("owned overlay backing identity changed; resources preserved".into());
        }
    }
    if resource.state == "removed" && environment.verify_domain()? {
        return Err("removed resource unexpectedly has a domain; preserved".into());
    }
    // close() owns all effects, including durable manifest transitions and verified removal.
    environment.closed = false;
    environment.close(ownership)
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[test]
    fn network_arguments_cover_all_guest_modes() {
        use thot_core::sandbox_contracts::provider::GuestNetwork;
        assert_eq!(network_argument(&GuestNetwork::Disabled).unwrap(), "none");
        assert_eq!(
            network_argument(&GuestNetwork::UserNat).unwrap(),
            "user,model=virtio"
        );
        assert_eq!(
            network_argument(&GuestNetwork::Isolated { name: "lab".into() }).unwrap(),
            "network=lab"
        );
        assert!(
            network_argument(&GuestNetwork::Isolated {
                name: "bad name".into()
            })
            .is_err()
        );
    }

    #[test]
    fn debian_guests_have_the_video_card_that_their_boot_loader_needs() {
        use thot_core::sandbox_contracts::ProviderKind;
        assert_eq!(video_arguments(ProviderKind::KvmDebian), ["--video", "vga"]);
        assert!(video_arguments(ProviderKind::KvmAlpine).is_empty());
    }

    #[test]
    fn only_guests_with_internet_access_wait_for_it() {
        use thot_core::sandbox_contracts::provider::GuestNetwork;
        assert!(needs_internet(&GuestNetwork::UserNat));
        assert!(!needs_internet(&GuestNetwork::Disabled));
        assert!(!needs_internet(&GuestNetwork::Isolated {
            name: "lab".into()
        }));
    }

    #[test]
    fn domain_network_xml_must_match_requested_guest_mode() {
        use thot_core::sandbox_contracts::provider::GuestNetwork;
        let offline = "<domain><devices></devices></domain>";
        let user = "<domain><devices><interface type='user'><model type='virtio'/></interface></devices></domain>";
        let isolated = "<domain><devices><interface type='network'><source network='lab'/></interface></devices></domain>";
        assert!(validate_guest_network_xml(&GuestNetwork::Disabled, offline).is_ok());
        assert!(validate_guest_network_xml(&GuestNetwork::Disabled, user).is_err());
        assert!(validate_guest_network_xml(&GuestNetwork::UserNat, user).is_ok());
        assert!(validate_guest_network_xml(&GuestNetwork::UserNat, isolated).is_err());
        assert!(
            validate_guest_network_xml(&GuestNetwork::Isolated { name: "lab".into() }, isolated)
                .is_ok()
        );
        assert!(
            validate_guest_network_xml(
                &GuestNetwork::Isolated {
                    name: "other".into()
                },
                isolated
            )
            .is_err()
        );
    }
    struct NoEffects;
    impl Ownership for NoEffects {
        fn commit(&mut self, _: &OwnedResource) -> Result<(), String> {
            panic!("unverified resource must never be committed or destroyed")
        }
    }

    /// Keep a published delivery read-only while allowing the guest student UID to read it.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn shared_input_permissions_allow_cross_uid_reads_without_writes() {
        let path = std::env::temp_dir().join(format!("thot-shared-input-{}", uuid::Uuid::new_v4()));
        fs::write(&path, b"verified delivery").unwrap();

        set_shared_input_permissions(&path).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o444);
        fs::remove_file(path).unwrap();
    }

    /// Make the isolated virtiofs root traversable across host and guest UID mappings.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn guest_share_directory_is_traversable_but_host_parent_stays_private() {
        let parent = std::env::temp_dir().join(format!("thot-share-root-{}", uuid::Uuid::new_v4()));
        let share = parent.join("student-share");
        fs::create_dir_all(&share).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();

        set_guest_share_directory_permissions(&share).unwrap();

        assert_eq!(
            fs::metadata(&parent).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&share).unwrap().permissions().mode() & 0o777,
            0o755
        );
        fs::remove_dir_all(parent).unwrap();
    }

    /// A VM keeps its old paths after a move. In a copy, the old files still exist.
    #[test]
    fn files_of_a_moved_run_are_recognised_but_not_those_of_a_copy() {
        let root = std::env::temp_dir().join(format!("thot-moved-{}", uuid::Uuid::new_v4()));
        let disk = "run_test/runtime/overlays/vm/disk.qcow2";
        let (old, new) = (root.join("old/runs"), root.join("new/runs"));
        for runs in [&old, &new] {
            fs::create_dir_all(runs.join(disk).parent().unwrap()).unwrap();
            fs::write(runs.join(disk), b"disk").unwrap();
        }
        let run = new.join("run_test");
        let owned = |found: &Path| is_run_file(found.to_str().unwrap(), &new.join(disk), &run);
        assert!(owned(&new.join(disk)));
        assert!(!owned(&old.join(disk)), "the original still exists");
        fs::remove_dir_all(root.join("old")).unwrap();
        assert!(owned(&old.join(disk)));
        assert!(!owned(&old.join(disk.replace("run_test", "run_other"))));
        assert!(!owned(&old.join(disk.replace("vm", "other"))));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_the_pool_of_the_owned_overlay_folder_is_recognised() {
        let root = std::env::temp_dir().join(format!("thot-pool-{}", uuid::Uuid::new_v4()));
        let vm = "11111111-1111-4111-8111-111111111111";
        let folder = format!("run_test/runtime/overlays/{vm}");
        let (run, directory) = (root.join("new/run_test"), root.join("new").join(&folder));
        let old = root.join("old").join(&folder);
        fs::create_dir_all(&old).unwrap();
        let find = |kind: &str, name: &str, path: &Path| {
            let xml = format!(
                "<pool type='{kind}'><name>{name}</name><uuid>pool-id</uuid><source/>\
                 <target><path>{}</path></target></pool>",
                path.display()
            );
            owned_pool(&xml, vm, &directory, &run).unwrap()
        };
        assert_eq!(find("dir", vm, &directory).as_deref(), Some("pool-id"));
        assert_eq!(find("dir", "default", &directory), None);
        assert_eq!(find("logical", vm, &directory), None);
        assert_eq!(find("dir", vm, directory.parent().unwrap()), None);
        assert_eq!(find("dir", vm, &directory.join("inside")), None);
        assert_eq!(find("dir", vm, &old), None, "the original still exists");
        fs::remove_dir_all(root.join("old")).unwrap();
        assert_eq!(find("dir", vm, &old).as_deref(), Some("pool-id"));

        let no_path = format!("<pool type='dir'><name>{vm}</name><uuid>pool-id</uuid></pool>");
        assert_eq!(owned_pool(&no_path, vm, &directory, &run), Ok(None));
        let other_folder = directory.with_file_name("other");
        let xml = format!(
            "<pool type='dir'><name>{vm}</name><uuid>pool-id</uuid>\
             <target><path>{}</path></target></pool>",
            other_folder.display()
        );
        assert_eq!(owned_pool(&xml, vm, &other_folder, &run), Ok(None));
        assert!(owned_pool("<pool", vm, &directory, &run).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn forged_and_symlinked_resource_paths_are_preserved() {
        let root = std::env::temp_dir().join(format!("thot-reconcile-{}", uuid::Uuid::new_v4()));
        let run = root.join("run_test");
        let cache = root.join("cache");
        fs::create_dir_all(run.join("runtime/overlays")).unwrap();
        fs::create_dir(&cache).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let key = "a".repeat(64);
        let directory = run.join("runtime/overlays").join(&id);
        let overlays = format!("runtime/overlays/{id}");
        let saved = |path: String| RelativePath::try_from(path).unwrap();
        let mut resource = OwnedResource {
            run_id: "run_test".into(),
            project_id: "project-test".into(),
            platform_id: "platform-test".into(),
            provider: Some(thot_core::sandbox_contracts::ProviderKind::KvmAlpine),
            share_identity: None,
            student_id: "student".into(),
            domain: format!("thot-{id}"),
            uuid: id.clone(),
            overlay: saved("foreign".into()),
            seed: saved(format!("{overlays}/seed.iso")),
            baseline: saved(format!("alpine/{key}/baseline.qcow2")),
            cache_lease: saved(format!("alpine/leases/{key}/{id}.json")),
            cache_key: key,
            state: "active".into(),
        };
        let config = ProviderConfiguration {
            kind: thot_core::sandbox_contracts::ProviderKind::KvmAlpine,
            provider_settings: thot_core::sandbox_contracts::provider::ProviderSettings::Alpine {
                no_kvmapf: true,
            },
            image: thot_core::sandbox_contracts::provider::ResolvedImage {
                url: "https://example.invalid/image".into(),
                version: "test".into(),
                sha512: "b".repeat(128),
                source: thot_core::sandbox_contracts::provider::ImageSource::ProjectUrl,
                notice: None,
            },
            cpus: 1,
            memory_mib: 512,
            disk_gib: 8,
            packages: vec![],
            agent: root.join("agent"),
            agent_sha256: "c".repeat(64),
            build: "test".into(),
            host_timeout_seconds: 1,
            preparation_timeout_seconds: 1,
            guest_boot_timeout_seconds: 1,
            guest_network: thot_core::sandbox_contracts::provider::GuestNetwork::Disabled,
            firmware: "bios".into(),
            input_mode: "transfer".into(),
            allow_sharing: false,
            network_mappings: Default::default(),
            preparation_scripts: Vec::new(),
            files: Default::default(),
        };
        let mut wrong_provider = resource.clone();
        wrong_provider.provider = Some(thot_core::sandbox_contracts::ProviderKind::KvmDebian);
        assert!(reconcile(&config, &wrong_provider, &run, &cache, &mut NoEffects).is_err());
        fs::write(run.join("foreign"), b"unowned").unwrap();
        assert!(
            reconcile(&config, &resource, &run, &cache, &mut NoEffects)
                .unwrap_err()
                .contains("preserved")
        );
        assert_eq!(fs::read(run.join("foreign")).unwrap(), b"unowned");
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("disk.qcow2"), b"foreign disk").unwrap();
        std::os::unix::fs::symlink(&outside, &directory).unwrap();
        resource.overlay = saved(format!("{overlays}/disk.qcow2"));
        assert!(
            reconcile(&config, &resource, &run, &cache, &mut NoEffects)
                .unwrap_err()
                .contains("preserved")
        );
        assert_eq!(
            fs::read(outside.join("disk.qcow2")).unwrap(),
            b"foreign disk"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
