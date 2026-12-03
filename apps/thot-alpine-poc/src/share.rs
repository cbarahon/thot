//! Unit-private virtiofs exports and reboot-recoverable ownership journals.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::Read,
    os::fd::{AsRawFd, FromRawFd},
    path::{Path, PathBuf},
    process::Command,
};
use thot_core::{
    native_test::{OutputManifest, OutputSpec},
    sandbox_contracts::ArtifactReference,
    sandbox_protocol::{ExchangeDescriptor, InputProjection},
};
use thot_delivery::{InputLease, ManifestEntry};

const INPUT_TAG_PREFIX: &str = "thot-in-";
const OUTPUT_TAG_PREFIX: &str = "thot-out-";
const INPUT_MOUNT: &str = "/run/thot/inputs";
const OUTPUT_MOUNT: &str = "/run/thot/outputs";

#[derive(Debug, Clone)]
pub struct ExchangeLimits {
    pub output_bytes: u64,
    pub output_inodes: u32,
}

pub struct ExchangeInput {
    pub slot: String,
    pub name: String,
    pub legacy_paths: Vec<String>,
    pub lease: InputLease,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExchangeJournal {
    version: u32,
    run_id: String,
    unit_id: String,
    domain: String,
    root: PathBuf,
    output_root: PathBuf,
    input_tag: String,
    output_tag: String,
    output_source: String,
    input_manifest_sha256: String,
    output_bytes: u64,
    output_inodes: u32,
    input_projections: Vec<InputProjection>,
    mounted: bool,
}

pub struct UnitExchange {
    journal: ExchangeJournal,
    closed: bool,
}

impl Drop for UnitExchange {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        let domains = Command::new("virsh")
            .args(["list", "--all", "--name"])
            .output();
        let Ok(domains) = domains else { return };
        if !domains.status.success() {
            return;
        }
        let names = String::from_utf8_lossy(&domains.stdout);
        if names.lines().any(|name| name.trim() == self.journal.domain) {
            return;
        }
        if unmount_output(&self.journal.output_root, &self.journal.output_source).is_ok()
            && remove_exchange_root(&self.journal.root).is_ok()
        {
            self.closed = true;
        }
    }
}

impl UnitExchange {
    pub fn descriptor(&self) -> ExchangeDescriptor {
        ExchangeDescriptor {
            run_id: self.journal.run_id.clone(),
            student_unit_id: self.journal.unit_id.clone(),
            input_tag: self.journal.input_tag.clone(),
            output_tag: self.journal.output_tag.clone(),
            input_mount_path: INPUT_MOUNT.into(),
            output_mount_path: OUTPUT_MOUNT.into(),
            input_manifest_sha256: self.journal.input_manifest_sha256.clone(),
            input_projections: self.journal.input_projections.clone(),
        }
    }

    pub fn output_root(&self) -> &Path {
        &self.journal.output_root
    }

    pub fn attach_exchange(&self, args: &mut Vec<String>) -> Result<(), String> {
        let input = self.journal.root.join("input");
        let paths = [&input, &self.journal.output_root];
        if paths.iter().any(|path| {
            let value = path.to_string_lossy();
            value.contains(',') || value.contains('=')
        }) {
            return Err("virtiofs source paths may not contain comma or equals characters".into());
        }
        args.extend([
            "--memorybacking".into(),
            "source.type=memfd,access.mode=shared".into(),
            "--filesystem".into(),
            format!(
                "source={},target={},driver.type=virtiofs,readonly=on",
                input.display(),
                self.journal.input_tag
            ),
            "--filesystem".into(),
            format!(
                "source={},target={},driver.type=virtiofs",
                self.journal.output_root.display(),
                self.journal.output_tag
            ),
        ]);
        Ok(())
    }
}

pub fn probe_exchange(output_bytes: u64, output_inodes: u32) -> Result<(), String> {
    if output_bytes == 0
        || output_bytes > 2 * 1024 * 1024 * 1024
        || output_inodes == 0
        || output_inodes > 100_000
    {
        return Err("virtiofs output quota must be 1 byte..2 GiB and 1..100,000 inodes".into());
    }
    if unsafe { libc::geteuid() } != 0 {
        return Err(
            "opt-in virtiofs requires root privileges to create and remove per-unit quota tmpfs mounts".into(),
        );
    }
    if !Path::new("/usr/libexec/virtiofsd").is_file()
        && !Path::new("/usr/lib/virtiofsd").is_file()
        && !command_exists("virtiofsd")
    {
        return Err("virtiofsd is unavailable".into());
    }
    for tool in ["mount", "umount"] {
        if !command_exists(tool) {
            return Err(format!(
                "required virtiofs quota tool `{tool}` is unavailable"
            ));
        }
    }
    if !command_exists("virsh") || !command_exists("virt-install") {
        return Err("libvirt tools required for virtiofs attachment are unavailable".into());
    }
    let available_kib = fs::read_to_string("/proc/meminfo")
        .map_err(|error| error.to_string())?
        .lines()
        .find_map(|line| {
            line.strip_prefix("MemAvailable:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
        .ok_or("cannot determine available host memory")?;
    if available_kib < output_bytes.saturating_add(512 * 1024 * 1024) / 1024 {
        return Err(
            "insufficient available memory for the configured virtiofs output quota".into(),
        );
    }
    Ok(())
}

struct ExchangeBuildGuard {
    root: PathBuf,
    output_root: PathBuf,
    output_source: String,
    mounted: bool,
    active: bool,
}

impl Drop for ExchangeBuildGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        if self.mounted {
            let _ = unmount_output(&self.output_root, &self.output_source);
        }
        let _ = remove_exchange_root(&self.root);
    }
}

pub fn prepare_exchange(
    root: &Path,
    run_id: &str,
    unit_id: &str,
    domain: &str,
    inputs: &[ExchangeInput],
    limits: &ExchangeLimits,
) -> Result<UnitExchange, String> {
    probe_exchange(limits.output_bytes, limits.output_inodes)?;
    let safe_id = safe_component(unit_id)?;
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    set_mode(root, 0o711)?;
    let root = fs::canonicalize(root)
        .map_err(|error| format!("cannot canonicalize exchange root: {error}"))?
        .join(format!("thot-exchange-{safe_id}"));
    fs::create_dir(&root).map_err(|error| error.to_string())?;
    set_mode(&root, 0o711)?;
    let mut guard = ExchangeBuildGuard {
        root: root.clone(),
        output_root: root.join("output"),
        output_source: format!("thot-output-{safe_id}"),
        mounted: false,
        active: true,
    };
    let input_root = root.join("input");
    let output_root = root.join("output");
    let short = format!("{:x}", Sha256::digest(unit_id.as_bytes()));
    let input_tag = format!("{INPUT_TAG_PREFIX}{}", &short[..16]);
    let output_tag = format!("{OUTPUT_TAG_PREFIX}{}", &short[..16]);
    let journal_path = root.join("owner.json");
    let mut journal = ExchangeJournal {
        version: 1,
        run_id: run_id.into(),
        unit_id: unit_id.into(),
        domain: domain.into(),
        root: root.clone(),
        output_root: output_root.clone(),
        input_tag: input_tag.clone(),
        output_tag: output_tag.clone(),
        output_source: format!("thot-output-{safe_id}"),
        input_manifest_sha256: String::new(),
        output_bytes: limits.output_bytes,
        output_inodes: limits.output_inodes,
        input_projections: Vec::new(),
        mounted: false,
    };
    write_journal(&journal_path, &journal)?;
    fs::create_dir(&input_root).map_err(|error| error.to_string())?;
    fs::create_dir(&output_root).map_err(|error| error.to_string())?;
    let mut entries = Vec::<ManifestEntry>::new();
    for input in inputs {
        let slot = safe_component(&input.slot)?;
        let lease = &input.lease;
        let slot_root = input_root.join(&slot);
        fs::create_dir(&slot_root).map_err(|error| error.to_string())?;
        let source_is_dir = fs::symlink_metadata(lease.path())
            .map_err(|error| error.to_string())?
            .is_dir();
        let target = if source_is_dir {
            slot_root.join("content")
        } else {
            slot_root.join(safe_filename(&input.name)?)
        };
        copy_lease(lease.path(), &target)?;
        verify_export(&target, lease)?;
        let relative = if source_is_dir {
            PathBuf::from(&slot).join("content")
        } else {
            PathBuf::from(&slot).join(safe_filename(&input.name)?)
        };
        for destination in &input.legacy_paths {
            validate_projection_destination(destination)?;
            journal.input_projections.push(InputProjection {
                source_relative_path: relative.clone(),
                destination: destination.into(),
                is_directory: source_is_dir,
            });
        }
        let manifest = lease.manifest();
        for item in &manifest.entries {
            let suffix = if source_is_dir {
                if item.path.is_empty() {
                    format!("{slot}/content")
                } else {
                    format!("{slot}/content/{}", item.path)
                }
            } else {
                format!("{slot}/{}", safe_filename(&input.name)?)
            };
            entries.push(ManifestEntry {
                path: suffix,
                kind: item.kind.clone(),
                size_bytes: item.size_bytes,
                sha256: item.sha256.clone(),
            });
        }
    }
    write_journal(&journal_path, &journal)?;
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    let manifest_payload = serde_json::to_vec(&serde_json::json!({"version":1,"entries":&entries}))
        .map_err(|error| error.to_string())?;
    let manifest_sha256 = format!("{:x}", Sha256::digest(&manifest_payload));
    let manifest = serde_json::json!({
        "version": 1,
        "sha256": manifest_sha256,
        "entries": &entries
    });
    journal.input_manifest_sha256.clone_from(&manifest_sha256);
    write_journal(&journal_path, &journal)?;
    fs::write(
        input_root.join(".thot-manifest.json"),
        serde_json::to_vec(&manifest).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    set_tree_mode(&input_root, 0o555, 0o444)?;

    let mount = Command::new("mount")
        .args(["-t", "tmpfs", "-o"])
        .arg(format!(
            "size={},nr_inodes={},mode=0770,uid=1001,gid=1001,nodev,nosuid,noexec",
            limits.output_bytes, limits.output_inodes
        ))
        .arg(&journal.output_source)
        .arg(&output_root)
        .output()
        .map_err(|error| error.to_string())?;
    if !mount.status.success() {
        return Err(format!(
            "cannot create bounded output tmpfs: {}",
            String::from_utf8_lossy(&mount.stderr).trim()
        ));
    }
    guard.mounted = true;
    journal.mounted = true;
    write_journal(&journal_path, &journal)?;
    guard.active = false;
    Ok(UnitExchange {
        journal,
        closed: false,
    })
}

pub fn guest_input_path(slot: &str, name: &str, is_directory: bool) -> Result<String, String> {
    let slot = safe_component(slot)?;
    let path = if is_directory {
        format!("/run/thot/inputs/{slot}/content")
    } else {
        format!("/run/thot/inputs/{slot}/{}", safe_filename(name)?)
    };
    Ok(path)
}

fn safe_filename(value: &str) -> Result<&str, String> {
    let path = Path::new(value);
    if value.is_empty()
        || value == "."
        || value == ".."
        || path.file_name().and_then(|name| name.to_str()) != Some(value)
        || value.chars().any(char::is_control)
    {
        return Err("delivery filename is not a safe guest path component".into());
    }
    Ok(value)
}

fn validate_projection_destination(value: &str) -> Result<(), String> {
    let path = Path::new(value);
    if !path.is_absolute()
        || !path.starts_with("/work")
        || path == Path::new("/work")
        || path.components().any(|component| {
            !matches!(
                component,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
    {
        return Err("input projection destination must be a safe path below /work".into());
    }
    Ok(())
}

pub fn close_exchange(mut exchange: UnitExchange, domains: &HashSet<String>) -> Result<(), String> {
    if domains.contains(&exchange.journal.domain) {
        return Err(format!(
            "virtiofs exchange remains attached to domain {}",
            exchange.journal.domain
        ));
    }
    unmount_output(
        &exchange.journal.output_root,
        &exchange.journal.output_source,
    )?;
    remove_exchange_root(&exchange.journal.root)?;
    exchange.closed = true;
    Ok(())
}

pub fn collect_outputs(
    exchange: &UnitExchange,
    task_id: &str,
    manifest: &OutputManifest,
    specs: &[OutputSpec],
    repository: &mut thot_engine::sandbox_repository::ProjectRunRepository,
) -> Result<Vec<ArtifactReference>, String> {
    manifest.validate().map_err(str::to_owned)?;
    if task_id.is_empty()
        || !task_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || manifest.files.len() > exchange.journal.output_inodes as usize
    {
        return Err("invalid output task identity or file count".into());
    }
    let task_root = open_directory_chain(exchange.output_root(), &["attempts", task_id])?;
    let mut total_bytes = 0u64;
    let mut artifacts = Vec::with_capacity(manifest.files.len());
    for file in &manifest.files {
        let spec = specs
            .iter()
            .find(|spec| spec.role == file.role && spec.path == file.path)
            .ok_or_else(|| format!("output `{}` is not declared", file.path))?;
        if file.size_bytes > spec.max_bytes {
            return Err(format!(
                "output `{}` exceeds its declared size limit",
                file.path
            ));
        }
        total_bytes = total_bytes.saturating_add(file.size_bytes);
        if total_bytes > exchange.journal.output_bytes {
            return Err("student output files exceed the exchange byte quota".into());
        }
        let mut source = open_file_beneath(&task_root, &file.path)?;
        let metadata = source.metadata().map_err(|error| error.to_string())?;
        use std::os::unix::fs::MetadataExt;
        if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() != file.size_bytes {
            return Err(format!(
                "output `{}` is not a private regular file",
                file.path
            ));
        }
        artifacts.push(repository.put_artifact_stream(
            &mut source,
            output_media_type(&file.path),
            file.size_bytes,
            &file.sha256,
            spec.max_bytes,
        )?);
    }
    for spec in specs {
        if spec.required
            && !manifest
                .files
                .iter()
                .any(|file| file.role == spec.role && file.path == spec.path)
        {
            return Err(format!("required output `{}` is missing", spec.role));
        }
    }
    Ok(artifacts)
}

fn open_directory_chain(root: &Path, children: &[&str]) -> Result<std::fs::File, String> {
    use std::os::unix::ffi::OsStrExt;
    let root = std::ffi::CString::new(root.as_os_str().as_bytes())
        .map_err(|_| "output root contains a NUL byte")?;
    let descriptor = unsafe {
        libc::open(
            root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let mut directory = unsafe { std::fs::File::from_raw_fd(descriptor) };
    for child in children {
        if child.is_empty()
            || !child
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err("unsafe output directory component".into());
        }
        let child = std::ffi::CString::new(*child).map_err(|_| "invalid output path")?;
        let descriptor = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                child.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if descriptor < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        directory = unsafe { std::fs::File::from_raw_fd(descriptor) };
    }
    Ok(directory)
}

fn open_file_beneath(root: &std::fs::File, relative: &str) -> Result<std::fs::File, String> {
    use std::os::unix::ffi::OsStrExt;
    let path = Path::new(relative);
    let components = path.components().collect::<Vec<_>>();
    if components.is_empty()
        || components
            .iter()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err("output manifest path is not a safe relative path".into());
    }
    let mut directory = root.try_clone().map_err(|error| error.to_string())?;
    for component in &components[..components.len() - 1] {
        let name = std::ffi::CString::new(component.as_os_str().as_bytes())
            .map_err(|_| "output path contains a NUL byte")?;
        let descriptor = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if descriptor < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        directory = unsafe { std::fs::File::from_raw_fd(descriptor) };
    }
    let name = std::ffi::CString::new(
        components
            .last()
            .expect("nonempty components")
            .as_os_str()
            .as_bytes(),
    )
    .map_err(|_| "output path contains a NUL byte")?;
    let descriptor = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(unsafe { std::fs::File::from_raw_fd(descriptor) })
}

fn output_media_type(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
    {
        Some("json") => "application/json",
        Some("pdf") => "application/pdf",
        Some("txt" | "log" | "csv") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn validate_journal(path: &Path, journal: &ExchangeJournal) -> Result<(), String> {
    let owner = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if owner.file_type().is_symlink() || !owner.is_dir() {
        return Err(format!(
            "exchange journal root is not a real directory: {}",
            path.display()
        ));
    }
    let expected_short = format!("{:x}", Sha256::digest(journal.unit_id.as_bytes()));
    let expected_short = &expected_short[..16];
    if journal.version != 1
        || journal.root != path
        || journal.output_root != path.join("output")
        || journal.input_tag != format!("{INPUT_TAG_PREFIX}{expected_short}")
        || journal.output_tag != format!("{OUTPUT_TAG_PREFIX}{expected_short}")
        || journal.output_source != format!("thot-output-{}", safe_component(&journal.unit_id)?)
        || journal.output_bytes == 0
        || journal.output_bytes > 2 * 1024 * 1024 * 1024
        || journal.output_inodes == 0
        || journal.output_inodes > 100_000
        || journal.domain.is_empty()
        || !journal
            .domain
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(format!(
            "exchange journal ownership mismatch at {}",
            path.display()
        ));
    }
    for projection in &journal.input_projections {
        validate_projection_destination(
            projection
                .destination
                .to_str()
                .ok_or("invalid projection path")?,
        )?;
        if projection.source_relative_path.as_os_str().is_empty()
            || projection.source_relative_path.is_absolute()
            || projection
                .source_relative_path
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err("exchange journal contains an unsafe input projection".into());
        }
    }
    Ok(())
}

pub fn recover_exchanges(root: &Path, domains: &HashSet<String>) -> Result<usize, String> {
    if !root.exists() {
        return Ok(0);
    }
    let mut recovered = 0;
    for entry in fs::read_dir(root).map_err(|error| error.to_string())? {
        let path = entry.map_err(|error| error.to_string())?.path();
        if !path.is_dir()
            || !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("thot-exchange-"))
        {
            continue;
        }
        let journal_path = path.join("owner.json");
        if fs::symlink_metadata(&journal_path)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err(format!(
                "exchange journal may not be a symlink: {}",
                journal_path.display()
            ));
        }
        let bytes = match fs::read(&journal_path) {
            Ok(bytes) => bytes,
            Err(_) => continue,
        };
        let journal: ExchangeJournal = serde_json::from_slice(&bytes).map_err(|error| {
            format!(
                "invalid exchange journal {}: {error}",
                journal_path.display()
            )
        })?;
        validate_journal(&path, &journal)?;
        if domains.contains(&journal.domain) {
            continue;
        }
        unmount_output(&journal.output_root, &journal.output_source)?;
        remove_exchange_root(&journal.root)?;
        recovered += 1;
    }
    Ok(recovered)
}

fn copy_lease(source: &Path, destination: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() {
        return Err("input lease unexpectedly contains a symlink".into());
    }
    if metadata.is_file() {
        let mut input = File::open(source).map_err(|error| error.to_string())?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(destination)
            .map_err(|error| error.to_string())?;
        std::io::copy(&mut input, &mut output).map_err(|error| error.to_string())?;
        output.sync_all().map_err(|error| error.to_string())?;
        return Ok(());
    }
    if !metadata.is_dir() {
        return Err("input lease contains an unsupported file type".into());
    }
    fs::create_dir(destination).map_err(|error| error.to_string())?;
    for entry in fs::read_dir(source).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        copy_lease(&entry.path(), &destination.join(entry.file_name()))?;
    }
    Ok(())
}

fn verify_export(path: &Path, lease: &InputLease) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if metadata.is_file() {
        let digest = hash_file(path)?;
        if digest != lease.sha256() {
            return Err("virtiofs export copy differs from its immutable input lease".into());
        }
        return Ok(());
    }
    for entry in &lease.manifest().entries {
        if entry.kind != "file" {
            continue;
        }
        let relative = Path::new(&entry.path);
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err("input lease manifest contains an unsafe path".into());
        }
        let file = path.join(relative);
        let actual = hash_file(&file)?;
        if Some(actual.as_str()) != entry.sha256.as_deref() {
            return Err(format!(
                "virtiofs export content digest mismatch at {}",
                entry.path
            ));
        }
    }
    Ok(())
}

fn hash_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn set_tree_mode(root: &Path, directory_mode: u32, file_mode: u32) -> Result<(), String> {
    for entry in fs::read_dir(root).map_err(|error| error.to_string())? {
        let path = entry.map_err(|error| error.to_string())?.path();
        if fs::symlink_metadata(&path)
            .map_err(|error| error.to_string())?
            .is_dir()
        {
            set_tree_mode(&path, directory_mode, file_mode)?;
            set_mode(&path, directory_mode)?;
        } else {
            set_mode(&path, file_mode)?;
        }
    }
    set_mode(root, directory_mode)
}

fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| error.to_string())
}

fn remove_exchange_root(root: &Path) -> Result<(), String> {
    fn writable(path: &Path) -> Result<(), String> {
        let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            set_mode(path, 0o700)?;
            for entry in fs::read_dir(path).map_err(|error| error.to_string())? {
                writable(&entry.map_err(|error| error.to_string())?.path())?;
            }
        }
        Ok(())
    }
    if root.exists() {
        writable(root)?;
        fs::remove_dir_all(root).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn unmount_output(path: &Path, expected_source: &str) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let mounts = fs::read_to_string("/proc/self/mountinfo").map_err(|error| error.to_string())?;
    let expected = path.to_string_lossy().replace(' ', "\\040");
    let Some(mounted) = mounts
        .lines()
        .find(|line| line.split_whitespace().nth(4) == Some(expected.as_str()))
    else {
        return Ok(());
    };
    let fields = mounted.split_whitespace().collect::<Vec<_>>();
    let separator = fields.iter().position(|field| *field == "-");
    if !separator.is_some_and(|index| {
        fields.get(index + 1) == Some(&"tmpfs") && fields.get(index + 2) == Some(&expected_source)
    }) {
        return Err(format!(
            "refusing to unmount unexpected filesystem at {}",
            path.display()
        ));
    }
    let output = Command::new("umount")
        .arg(path)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "cannot unmount bounded output tmpfs {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn command_exists(command: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|path| path.join(command).is_file()))
}

fn safe_component(value: &str) -> Result<String, String> {
    let readable = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character
            } else {
                '-'
            }
        })
        .take(40)
        .collect::<String>();
    if value.is_empty() {
        Err("unit ID does not produce a safe exchange path".into())
    } else {
        let digest = format!("{:x}", Sha256::digest(value.as_bytes()));
        Ok(format!("{readable}-{}", &digest[..16]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_names_are_bounded_and_do_not_escape_storage() {
        assert_eq!(
            safe_component("run-123-student-1").unwrap(),
            format!(
                "run-123-student-1-{}",
                &format!("{:x}", Sha256::digest("run-123-student-1"))[..16]
            )
        );
        assert!(!safe_component("../../etc/passwd").unwrap().contains('/'));
        assert!(safe_component("///").is_ok());
        assert_ne!(
            safe_component("a/b").unwrap(),
            safe_component("a-b").unwrap()
        );
    }

    #[test]
    fn output_quota_arguments_include_bytes_and_inode_bounds() {
        let options = format!("size={},nr_inodes={}", 64 * 1024 * 1024, 1024);
        assert!(options.contains("size=67108864"));
        assert!(options.contains("nr_inodes=1024"));
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temporary = path.with_extension(format!("pending-{}", uuid::Uuid::new_v4()));
    let mut file = File::create(&temporary).map_err(|error| error.to_string())?;
    use std::io::Write;
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    drop(file);
    fs::rename(temporary, path).map_err(|error| error.to_string())?;
    if let Some(parent) = path.parent() {
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn write_journal(path: &Path, journal: &ExchangeJournal) -> Result<(), String> {
    atomic_write(
        path,
        &serde_json::to_vec(journal).map_err(|error| error.to_string())?,
    )
}
