//! Purpose: Read declared native output files from one completed guest attempt.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-14.

use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};
use thot_core::sandbox_protocol::AgentResponse;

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
    prepare_at(Path::new("/run/thot"), output_id, 1001, 1001)
}

/// Prepare an output directory below a private runtime root for a specified owner.
///
/// # Parameters
/// - `base`: trusted Thot runtime root.
/// - `output_id`: 64-character hexadecimal identity bound to the native attempt.
/// - `uid`: owner UID assigned to the student module process.
/// - `gid`: owner GID assigned to the student module process.
fn prepare_at(base: &Path, output_id: &str, uid: u32, gid: u32) -> Result<(), String> {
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
    let encoded = std::ffi::CString::new(directory.as_os_str().as_encoded_bytes())
        .map_err(|error| error.to_string())?;
    if unsafe { libc::chown(encoded.as_ptr(), uid, gid) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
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
        Path::new("/run/thot/outputs/attempts"),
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

        prepare_at(&base, &output_id, uid, gid).unwrap();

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
        assert!(prepare_at(Path::new("/tmp"), "../outside", 1001, 1001).is_err());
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
}
