//! Purpose: Read declared native output files from one completed guest attempt.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-14.

use crate::layout::layout;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};
use thot_core::{guest_folders::remove_tree, sandbox_protocol::AgentResponse};

const MAX_CHUNK_BYTES: usize = 64 * 1024;
const MAX_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;

/// Create a private output directory writable only by the student task identity.
///
/// The parents are searchable but not listable, while the attempt directory is
/// owned by the isolated module UID and remains unreadable to sibling attempts.
///
/// # Parameters
/// - `output_id`: 64-character hexadecimal identity bound to the native attempt.
pub fn prepare(output_id: &str) -> Result<(), String> {
    prepare_at(&layout().folders.runtime, output_id, layout().user)
}

/// Prepare an output directory below a private runtime root for the account of the tests.
///
/// # Parameters
/// - `base`: trusted Thot runtime root.
/// - `output_id`: 64-character hexadecimal identity bound to the native attempt.
/// - `user`: account of the tests, if it is not the one of the agent.
fn prepare_at(base: &Path, output_id: &str, user: Option<u32>) -> Result<(), String> {
    if output_id.len() != 64 || !output_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid native output directory identity".into());
    }
    let outputs = base.join("outputs");
    let attempts = outputs.join("attempts");
    for path in [base, outputs.as_path(), attempts.as_path()] {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.to_string()),
        }
        let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err("native output parent is not a trusted directory".into());
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o711))
            .map_err(|error| error.to_string())?;
    }

    let directory = attempts.join(output_id);
    fs::create_dir(&directory).map_err(|error| error.to_string())?;
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
        .map_err(|error| error.to_string())?;
    user.map_or(Ok(()), |user| crate::layout::own(&directory, user))
        .map_err(|error| error.to_string())
}

/// Read a bounded chunk from one previously declared native output file.
///
/// # Parameters
/// - `output_id`: 64-character hexadecimal identity of the attempt output directory.
/// - `path`: safe path relative to that attempt's output directory.
/// - `offset`: byte offset from which to read.
/// - `max_bytes`: frozen per-file size ceiling from the native operation contract.
pub fn read(
    output_id: &str,
    path: &str,
    offset: u64,
    max_bytes: u64,
) -> Result<AgentResponse, String> {
    read_from(
        &layout().folders.outputs(),
        output_id,
        path,
        offset,
        max_bytes,
    )
}

/// Read a chunk beneath an explicit output root after rejecting links and unsafe paths.
///
/// # Parameters
/// - `base`: fixed root containing native attempt output directories.
/// - `output_id`: 64-character hexadecimal identity of the attempt output directory.
/// - `path`: safe path relative to that attempt's output directory.
/// - `offset`: byte offset from which to read.
/// - `max_bytes`: per-file size ceiling from the frozen native operation contract.
fn read_from(
    base: &Path,
    output_id: &str,
    path: &str,
    offset: u64,
    max_bytes: u64,
) -> Result<AgentResponse, String> {
    if output_id.len() != 64
        || !output_id.bytes().all(|byte| byte.is_ascii_hexdigit())
        || max_bytes == 0
        || max_bytes > MAX_OUTPUT_BYTES
        || path.is_empty()
        || Path::new(path).is_absolute()
        || Path::new(path)
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("invalid native output handle or limit".into());
    }
    let canonical_base = base.canonicalize().map_err(|error| error.to_string())?;
    let output_root = canonical_base.join(output_id);
    let archives = output_root.with_extension("archives");
    let output_root = if archives.join(path).is_file() {
        archives
    } else {
        output_root
    };
    let canonical_root = output_root
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if canonical_root.parent() != Some(canonical_base.as_path()) {
        return Err("native output directory escaped its root".into());
    }
    let output_path = canonical_root.join(path);
    let canonical_path = output_path
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err("native output file escaped its attempt directory".into());
    }
    let mut components = PathBuf::new();
    for component in Path::new(path).components() {
        let Component::Normal(value) = component else {
            return Err("unsafe native output path".into());
        };
        components.push(value);
        let metadata = fs::symlink_metadata(canonical_root.join(&components))
            .map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink()
            || (components != Path::new(path) && !metadata.is_dir())
        {
            return Err("native output path contains a link or non-directory".into());
        }
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&canonical_path)
        .map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > max_bytes || offset > metadata.len() {
        return Err("native output file violates its declared size".into());
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| error.to_string())?;
    let mut bytes = vec![0; MAX_CHUNK_BYTES];
    let count = file.read(&mut bytes).map_err(|error| error.to_string())?;
    bytes.truncate(count);
    Ok(AgentResponse::OutputChunk {
        output_id: output_id.into(),
        path: path.into(),
        offset,
        complete: offset + count as u64 == metadata.len(),
        bytes,
    })
}

/// Folder where one process can write its files.
///
/// In a virtual machine it is a small file system, so the process cannot write more than it
/// declared. A normal user cannot mount one: the size is then checked when the process ends.
pub struct AttemptOutput {
    root: PathBuf,
    retained: bool,
}

impl AttemptOutput {
    pub fn prepare(
        id: &str,
        specs: &[thot_core::native_test::OutputSpec],
        max_files: u64,
    ) -> Result<Self, String> {
        prepare(id)?;
        let root = layout().folders.outputs().join(id);
        let output = Self {
            root,
            retained: false,
        };
        let Some(user) = layout().user else {
            return Ok(output);
        };
        let path = std::ffi::CString::new(output.root.as_os_str().as_encoded_bytes())
            .map_err(|e| e.to_string())?;
        let bytes = specs
            .iter()
            .map(|spec| spec.max_bytes.next_multiple_of(4096))
            .sum::<u64>();
        let options = std::ffi::CString::new(format!(
            "size={bytes},nr_inodes={},mode=0700,uid={user},gid={user}",
            max_files + 128
        ))
        .map_err(|e| e.to_string())?;
        if unsafe {
            libc::mount(
                c"tmpfs".as_ptr(),
                path.as_ptr(),
                c"tmpfs".as_ptr(),
                libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                options.as_ptr().cast(),
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(output)
    }

    pub fn write_agent_file(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o400)
            .open(self.root.join(name))
            .and_then(|mut file| file.write_all(bytes))
            .map_err(|error| format!("cannot publish child result: {error}"))
    }

    pub fn seal(
        mut self,
        specs: &[thot_core::native_test::OutputSpec],
        outputs: &std::collections::BTreeMap<String, thot_core::native_test::StandaloneOutput>,
    ) -> Result<thot_core::native_test::OutputManifest, String> {
        let path = std::ffi::CString::new(self.root.as_os_str().as_encoded_bytes())
            .map_err(|e| e.to_string())?;
        // Freeze what the process produced before inspecting any pathname. Without a mounted
        // folder nothing changes it either, because all its processes have been stopped.
        if layout().user.is_some()
            && unsafe {
                libc::mount(
                    std::ptr::null(),
                    path.as_ptr(),
                    std::ptr::null(),
                    libc::MS_REMOUNT
                        | libc::MS_RDONLY
                        | libc::MS_NOSUID
                        | libc::MS_NODEV
                        | libc::MS_NOEXEC,
                    std::ptr::null(),
                )
            } != 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let manifest = collect(&self.root, specs, outputs)?;
        self.retained = true;
        Ok(manifest)
    }
}

impl Drop for AttemptOutput {
    fn drop(&mut self) {
        if !self.retained {
            discard(&self.root);
        }
    }
}

pub fn discard(path: &Path) {
    if layout().user.is_some()
        && let Ok(name) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
    {
        unsafe { libc::umount2(name.as_ptr(), libc::MNT_DETACH) };
    }
    let _ = remove_tree(path);
    let _ = remove_tree(&path.with_extension("archives"));
}

fn collect(
    root: &Path,
    specs: &[thot_core::native_test::OutputSpec],
    outputs: &std::collections::BTreeMap<String, thot_core::native_test::StandaloneOutput>,
) -> Result<thot_core::native_test::OutputManifest, String> {
    use sha2::{Digest, Sha256};
    use thot_core::native_test::{OutputFile, OutputManifest, StandaloneOutputKind};
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let relative = path.strip_prefix(root).map_err(|error| error.to_string())?;
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            let inside_output = specs.iter().any(|spec| {
                let declared = outputs
                    .get(&spec.role)
                    .map_or(spec.path.as_str(), |output| output.path.as_str());
                relative == Path::new(declared)
                    || (kind.is_dir() && Path::new(declared).starts_with(relative))
                    || outputs.get(&spec.role).is_some_and(|output| {
                        output.kind == StandaloneOutputKind::Directory
                            && relative.starts_with(declared)
                    })
            });
            if !inside_output || !(kind.is_dir() || kind.is_file()) {
                return Err(
                    "artifact tree contains an undeclared path or unsupported file type".into(),
                );
            }
            if kind.is_dir() {
                pending.push(path);
            }
        }
    }
    let mut files = Vec::new();
    for spec in specs {
        let directory = outputs
            .get(&spec.role)
            .filter(|output| output.kind == StandaloneOutputKind::Directory);
        let source = directory.map_or(spec.path.as_str(), |output| output.path.as_str());
        let Some(path) = confined(root, source)? else {
            if spec.required {
                return Err(format!("required artifact {source} is missing"));
            }
            continue;
        };
        let path = if let Some(output) = directory {
            let archives = root.with_extension("archives");
            let destination = archives.join(&spec.path);
            fs::create_dir_all(destination.parent().ok_or("invalid archive path")?)
                .map_err(|e| e.to_string())?;
            archive(
                &path,
                &destination,
                output.max_files.unwrap_or(1024),
                spec.max_bytes,
            )?;
            destination
        } else {
            path
        };
        let mut file = regular_file(&path, spec.max_bytes)?;
        let mut hash = Sha256::new();
        let size_bytes = std::io::copy(&mut file, &mut hash).map_err(|e| e.to_string())?;
        files.push(OutputFile {
            path: spec.path.clone(),
            role: spec.role.clone(),
            size_bytes,
            sha256: format!("{:x}", hash.finalize()),
        });
    }
    OutputManifest::from_files(files)
}

fn confined(root: &Path, relative: &str) -> Result<Option<PathBuf>, String> {
    thot_core::on_demand::validate_local_path(relative, "artifact path")?;
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        path.push(part);
        match path.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => {
                return Err("artifact path contains a symbolic link".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(Some(path))
}

fn regular_file(path: &Path, max_bytes: u64) -> Result<fs::File, String> {
    use std::os::unix::fs::MetadataExt;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > max_bytes {
        return Err("artifact is linked, oversized, or not a regular file".into());
    }
    Ok(file)
}

fn archive(root: &Path, path: &Path, max_files: u32, max_bytes: u64) -> Result<(), String> {
    if !root.is_dir() {
        return Err("declared artifact directory is not a directory".into());
    }
    let mut archive = tar::Builder::new(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| e.to_string())?,
    );
    let mut pending = vec![root.to_path_buf()];
    let mut files = 0;
    let mut budget = max_bytes
        .checked_sub(1024)
        .ok_or("artifact archive limit too small")?;
    while let Some(directory) = pending.pop() {
        let mut entries = fs::read_dir(directory)
            .map_err(|e| e.to_string())?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        entries.sort();
        for entry in entries {
            if entry
                .symlink_metadata()
                .map_err(|e| e.to_string())?
                .is_dir()
            {
                pending.push(entry);
                continue;
            }
            files += 1;
            if files > max_files {
                return Err("artifact directory exceeds its file count limit".into());
            }
            let mut file = regular_file(&entry, budget)?;
            let length = file.metadata().map_err(|e| e.to_string())?.len();
            let relative = entry.strip_prefix(root).map_err(|e| e.to_string())?;
            // Use the ustar header directly so a long path cannot add unbudgeted headers.
            let mut header = tar::Header::new_ustar();
            header.set_path(relative).map_err(|e| e.to_string())?;
            header.set_mode(0o644);
            header.set_size(length);
            header.set_cksum();
            budget = budget
                .checked_sub(512 + length.next_multiple_of(512))
                .ok_or("artifact archive exceeds byte limit")?;
            archive
                .append(&header, &mut file)
                .map_err(|e| e.to_string())?;
        }
    }
    archive.finish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    //! Purpose: Exercise path and size checks for guest output retrieval.

    use super::*;

    /// Create attempt output storage with private ownership and searchable parents.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn prepares_private_output_directory_for_the_task_owner() {
        use std::os::unix::fs::MetadataExt;

        let base = std::env::temp_dir().join(format!("thot-output-prep-{}", std::process::id()));
        let output_id = "c".repeat(64);
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };

        prepare_at(&base, &output_id, None).unwrap();

        assert_eq!(
            fs::metadata(&base).unwrap().permissions().mode() & 0o777,
            0o711
        );
        assert_eq!(
            fs::metadata(base.join("outputs/attempts"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o711
        );
        let attempt = fs::metadata(base.join("outputs/attempts").join(output_id)).unwrap();
        assert_eq!(attempt.permissions().mode() & 0o777, 0o700);
        assert_eq!((attempt.uid(), attempt.gid()), (uid, gid));
        fs::remove_dir_all(base).unwrap();
    }

    /// Reject output identities that could escape the attempt output namespace.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn rejects_invalid_output_directory_identity() {
        assert!(prepare_at(Path::new("/tmp"), "../outside", None).is_err());
    }

    /// Read output files in bounded chunks while preserving their offset identity.
    #[test]
    fn reads_output_chunks_with_offsets() {
        let base = std::env::temp_dir().join(format!("thot-output-test-{}", std::process::id()));
        let output_id = "a".repeat(64);
        let root = base.join(&output_id);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("capture.png"), b"capture-bytes").unwrap();
        let response = read_from(&base, &output_id, "capture.png", 0, 64).unwrap();
        assert!(matches!(
            response,
            AgentResponse::OutputChunk {
                complete: true,
                offset: 0,
                ..
            }
        ));
        let response = read_from(&base, &output_id, "capture.png", 7, 64).unwrap();
        assert!(
            matches!(response, AgentResponse::OutputChunk { complete: true, offset: 7, bytes, .. } if bytes == b"-bytes")
        );
        fs::remove_dir_all(base).unwrap();
    }

    /// Reject traversal, symlink files, and output files larger than their declaration.
    #[test]
    fn rejects_unsafe_or_oversized_output_files() {
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir().join(format!("thot-output-safe-{}", std::process::id()));
        let output_id = "b".repeat(64);
        let root = base.join(&output_id);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("large.bin"), b"more than declared").unwrap();
        fs::write(base.join("outside.bin"), b"outside").unwrap();
        symlink(base.join("outside.bin"), root.join("link.bin")).unwrap();
        assert!(read_from(&base, &output_id, "../outside.bin", 0, 64).is_err());
        assert!(read_from(&base, &output_id, "link.bin", 0, 64).is_err());
        assert!(read_from(&base, &output_id, "large.bin", 0, 4).is_err());
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn standalone_artifacts_reject_missing_links_and_undeclared_paths() {
        use thot_core::native_test::OutputSpec;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("fixture.bin");
        let specs = [OutputSpec {
            role: "fixture".into(),
            path: "fixture.bin".into(),
            required: true,
            max_bytes: 10,
        }];
        let declarations = Default::default();
        assert!(collect(temp.path(), &specs, &declarations).is_err());
        std::os::unix::fs::symlink("/dev/null", &path).unwrap();
        assert!(collect(temp.path(), &specs, &declarations).is_err());
        fs::remove_file(&path).unwrap();
        fs::write(&path, [0xa5]).unwrap();
        fs::hard_link(&path, temp.path().join("extra")).unwrap();
        assert!(collect(temp.path(), &specs, &declarations).is_err());
        fs::remove_file(temp.path().join("extra")).unwrap();
        let manifest = collect(temp.path(), &specs, &declarations).unwrap();
        assert_eq!(manifest.files[0].size_bytes, 1);
        assert_eq!(
            manifest.files[0].sha256,
            "6922e93e3827642ce4b883c756b31abf80036649d3614bf5fcb3adda43b8ea32"
        );
    }
    #[test]
    fn standalone_directory_output_is_bounded_and_archived_deterministically() {
        use thot_core::native_test::{
            StandaloneOutput, StandaloneOutputKind, standalone_transfer_specs,
        };
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("attempt");
        fs::create_dir_all(root.join("tree/sub")).unwrap();
        fs::write(root.join("tree/sub/raw"), [0, 0xff]).unwrap();
        let mut outputs = std::collections::BTreeMap::from([(
            "tree".to_owned(),
            StandaloneOutput {
                path: "tree".into(),
                kind: StandaloneOutputKind::Directory,
                max_files: Some(1),
                max_bytes: 4096,
                required: true,
            },
        )]);
        let specs = standalone_transfer_specs(&outputs).unwrap();
        let manifest = collect(&root, &specs, &outputs).unwrap();
        assert_eq!(manifest.files[0].path, "tree.tar");
        let archive = root.with_extension("archives").join("tree.tar");
        let mut archive_file = tar::Archive::new(fs::File::open(&archive).unwrap());
        let mut entries = archive_file.entries().unwrap();
        let mut entry = entries.next().unwrap().unwrap();
        assert_eq!(entry.path().unwrap(), Path::new("sub/raw"));
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, [0, 0xff]);
        assert!(entries.next().is_none());
        fs::remove_file(&archive).unwrap();
        assert_eq!(collect(&root, &specs, &outputs).unwrap(), manifest);
        fs::remove_file(&archive).unwrap();
        fs::write(root.join("tree/extra"), []).unwrap();
        assert!(
            collect(&root, &specs, &outputs)
                .unwrap_err()
                .contains("file count")
        );
        outputs.insert(
            "conflict".to_owned(),
            StandaloneOutput {
                path: "tree.tar".into(),
                kind: StandaloneOutputKind::File,
                max_files: None,
                max_bytes: 4096,
                required: true,
            },
        );
        assert!(standalone_transfer_specs(&outputs).is_err());
    }
}
