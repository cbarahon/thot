//! Purpose: Provide confined local and host-authenticated Drive delivery intake for Thot runs.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
pub mod confined;
pub mod drive;
pub mod inventory;
pub mod matching;

/// Time limit of a download, and the signal with which another thread stops it.
#[derive(Debug, Clone)]
pub struct Stop {
    pub deadline: Instant,
    pub cancel: Arc<AtomicBool>,
}

/// Why a download stopped before its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    Cancelled,
    TimedOut,
}

impl Stop {
    /// Start counting the time of a download now.
    ///
    /// # Parameters
    /// - `limit`: longest time that the download may take.
    /// - `cancel`: signal shared with the thread that can cancel it.
    pub fn after(limit: Duration, cancel: Arc<AtomicBool>) -> Self {
        Self {
            deadline: Instant::now() + limit,
            cancel,
        }
    }

    /// Fail if the download has to stop now.
    pub fn check(&self) -> Result<(), Stopped> {
        if self.cancel.load(Ordering::SeqCst) {
            Err(Stopped::Cancelled)
        } else if Instant::now() >= self.deadline {
            Err(Stopped::TimedOut)
        } else {
            Ok(())
        }
    }
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Cancelled => "the download was cancelled",
            Self::TimedOut => "acquisition timed out",
        })
    }
}

impl std::error::Error for Stopped {}

impl Stopped {
    /// Tell whether an I/O error only says that the download had to stop.
    pub(crate) fn in_error(error: &std::io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref().copied()
    }
}

/// Reader that fails as soon as the download has to stop.
pub(crate) struct Stoppable<'a, R> {
    pub(crate) input: R,
    pub(crate) stop: &'a Stop,
}

impl<R: std::io::Read> std::io::Read for Stoppable<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.stop.check().map_err(std::io::Error::other)?;
        self.input.read(buffer)
    }
}

/// Byte-count and digest identity for a published run-scoped staged file.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Receipt {
    /// Exact number of verified bytes.
    pub bytes: u64,
    /// SHA-256 of those bytes.
    pub sha256: String,
}

/// Place of one assigned submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Submission<'a> {
    /// Source named by the assignment.
    pub source: &'a str,
    /// Folder of a local source, relative to the instance.
    pub source_directory: Option<&'a str>,
    pub locator: &'a str,
    /// The submission is a folder, not a file.
    pub directory: bool,
}

/// What can be known about a submission without copying it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubmissionState {
    /// Size of a file. A folder has none, because the saved size is the one of its archive.
    pub bytes: Option<u64>,
    /// Date of the last change. For a folder, the newest one of its content.
    pub modified_at: Option<String>,
    /// Checksum given by the provider, with its algorithm.
    pub checksum: Option<String>,
}

/// Look at submissions where the students left them.
pub trait SubmissionInfo {
    /// Describe a submission, or return nothing when it is not there.
    ///
    /// An error means that the source cannot be read, so nothing is known.
    fn current(&self, submission: &Submission) -> Result<Option<SubmissionState>, String>;

    /// Calculate the SHA-256 that an acquisition would save now.
    ///
    /// Nothing is returned when the source cannot give it without a download.
    fn sha256(&self, submission: &Submission) -> Result<Option<String>, String>;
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
