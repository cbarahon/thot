//! Purpose: Provide confined local and host-authenticated Drive delivery intake for Thot runs.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
pub mod confined;
pub mod drive;
pub mod inventory;
pub mod matching;

/// Byte-count and digest identity for a published run-scoped staged file.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Receipt {
    /// Exact number of verified bytes.
    pub bytes: u64,
    /// SHA-256 of those bytes.
    pub sha256: String,
}

/// Rehash a retained staged file with bounded memory before replay or recovery.
///
/// # Parameters
/// - `path`: confined run-scoped staging path.
/// - `expected`: byte count and SHA-256 recorded by the acquisition transaction.
pub fn verify_staged(path: &Path, expected: &Receipt) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() != expected.bytes
        || metadata.permissions().mode() & 0o222 != 0
    {
        return Err("retained staged file type or size changed".into());
    }
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    if format!("{:x}", digest.finalize()) != expected.sha256 {
        return Err("retained staged file digest changed".into());
    }
    Ok(())
}
pub struct LocalFilesystemAgent {
    root: PathBuf,
    limits: thot_core::DeliveryLimits,
}
impl LocalFilesystemAgent {
    /// Create an instance-scoped local acquisition agent with bounded delivery limits.
    ///
    /// # Parameters
    /// - `project`: canonical v1 project root.
    /// - `source`: permitted root selector; currently the project root only.
    /// - `limits`: frozen byte and file ceilings.
    pub fn with_limits(
        project: &Path,
        source: &str,
        limits: &thot_core::DeliveryLimits,
    ) -> Result<Self, String> {
        if source != "."
            || limits.max_files == 0
            || limits.max_files > 100_000
            || limits.max_bytes == 0
            || limits.max_bytes > 64 * 1024 * 1024 * 1024
        {
            return Err("invalid local acquisition limits or root".into());
        }
        Ok(Self {
            root: project.canonicalize().map_err(|e| e.to_string())?,
            limits: limits.clone(),
        })
    }
}
