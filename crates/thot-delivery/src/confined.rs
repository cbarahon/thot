//! Purpose: Confine local delivery intake to one instance and atomically stage immutable copies.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
use crate::{Stop, Stoppable, Stopped};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::OpenOptionsExt,
    },
    path::Path,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Missing,
    InvalidInput,
    Inaccessible,
    PlatformError,
    TimedOut,
    Cancelled,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failure {
    pub outcome: Outcome,
    pub reason: String,
    /// The same request can work later, for example after a network folder comes back.
    #[serde(default)]
    transient: bool,
}

impl Failure {
    fn new(outcome: Outcome, reason: impl Into<String>) -> Self {
        Self {
            outcome,
            reason: reason.into(),
            transient: false,
        }
    }

    /// Tell whether trying again can help.
    pub fn retryable(&self) -> bool {
        self.transient
    }
}

impl From<Stopped> for Failure {
    fn from(stopped: Stopped) -> Self {
        let outcome = match stopped {
            Stopped::Cancelled => Outcome::Cancelled,
            Stopped::TimedOut => Outcome::TimedOut,
        };
        Self::new(outcome, stopped.to_string())
    }
}

/// Classify a filesystem error without treating inaccessible paths as missing work.
///
/// # Parameters
/// - `error`: operating-system error raised while opening or staging an assignment.
fn failure(error: std::io::Error) -> Failure {
    if let Some(stopped) = Stopped::in_error(&error) {
        return stopped.into();
    }
    let transient = matches!(
        error.raw_os_error(),
        Some(
            libc::EIO
                | libc::EAGAIN
                | libc::ESTALE
                | libc::ETIMEDOUT
                | libc::ECONNRESET
                | libc::ECONNREFUSED
                | libc::EHOSTDOWN
                | libc::EHOSTUNREACH
                | libc::ENETUNREACH
        )
    );
    let outcome = match error.raw_os_error() {
        Some(libc::ENOENT) => Outcome::PlatformError,
        Some(libc::EACCES | libc::EPERM) => Outcome::Inaccessible,
        Some(libc::ELOOP | libc::ENOTDIR) => Outcome::InvalidInput,
        _ => Outcome::PlatformError,
    };
    Failure {
        outcome,
        reason: error.to_string(),
        transient,
    }
}
/// Open an assigned file or folder without following links.
///
/// # Parameters
/// - `instance`: canonical project root held as the traversal boundary.
/// - `group`: selected instance ID.
/// - `source`: validated local source directory below the instance deliveries root.
/// - `locator`: `file:` locator relative to that source.
/// - `directory`: whether the submission is a folder.
/// - `stop`: time limit and cancellation signal.
fn open(
    instance: &Path,
    group: &str,
    source: &str,
    locator: &str,
    directory: bool,
    stop: &Stop,
) -> Result<File, Failure> {
    let invalid = |reason: &str| Failure::new(Outcome::InvalidInput, reason);
    thot_core::on_demand::validate_local_path(source, "source").map_err(|error| invalid(&error))?;
    let relative = locator
        .strip_prefix("file:")
        .ok_or_else(|| invalid("expected file locator"))?;
    thot_core::on_demand::validate_local_path(relative, "locator")
        .map_err(|error| invalid(&error))?;
    if source != "deliveries" && !source.starts_with("deliveries/") {
        return Err(invalid("source escapes instance deliveries"));
    }
    thot_core::on_demand::validate_id(group, "group").map_err(|error| invalid(&error))?;
    let mut opened = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(instance)
        .map_err(|error| Failure {
            outcome: Outcome::Inaccessible,
            ..failure(error)
        })?;
    let combined = format!("instances/{group}/{source}/{relative}");
    let parts: Vec<_> = combined.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        stop.check()?;
        let part = std::ffi::CString::new(*part).map_err(|_| invalid("NUL in locator"))?;
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if index + 1 == parts.len() && !directory {
                0
            } else {
                libc::O_DIRECTORY
            };
        let fd = unsafe { libc::openat(opened.as_raw_fd(), part.as_ptr(), flags) };
        if fd < 0 {
            let cause = std::io::Error::last_os_error();
            let absent = cause.raw_os_error() == Some(libc::ENOENT);
            let mut error = failure(cause);
            // Only confirmed absence below an accessible source means missing work.
            if absent {
                error.outcome = if index < 2 + source.split('/').count() {
                    Outcome::Inaccessible
                } else {
                    Outcome::Missing
                };
            }
            return Err(error);
        }
        opened = unsafe { File::from_raw_fd(fd) };
    }
    if !directory && !opened.metadata().map_err(failure)?.is_file() {
        return Err(invalid("assigned delivery is not a regular file"));
    }
    Ok(opened)
}

/// Write a date so that two dates of the same file system can be compared.
fn date(time: std::time::SystemTime) -> String {
    let (sign, difference) = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(after) => (1, after),
        Err(before) => (-1, before.duration()),
    };
    chrono::DateTime::from_timestamp_nanos(sign * difference.as_nanos() as i64).to_rfc3339()
}

/// Find the newest date in a folder. Its subfolders count too, so a deleted file is noticed.
fn newest(directory: &File, stop: &Stop) -> std::io::Result<std::time::SystemTime> {
    let mut newest = directory.metadata()?.modified()?;
    for entry in fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd()))? {
        stop.check().map_err(std::io::Error::other)?;
        let entry = entry?;
        let modified = if entry.file_type()?.is_dir() {
            let folder = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(entry.path())?;
            self::newest(&folder, stop)?
        } else {
            entry.metadata()?.modified()?
        };
        newest = newest.max(modified);
    }
    Ok(newest)
}

/// Data written to calculate its digest, and not kept.
#[derive(Default)]
struct DigestOnly(Sha256);

impl Write for DigestOnly {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.0.update(buffer);
        Ok(buffer.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Acquire a confined local assignment into a read-only, digest-verified run copy.
///
/// # Parameters
/// - `instance`: canonical instance root held as the traversal boundary.
/// - `group`: selected instance ID.
/// - `source`: validated local source directory below the instance deliveries root.
/// - `locator`: `file:` locator relative to that source.
/// - `destination`: run-scoped staged file path that must not already exist.
/// - `max_bytes`: maximum accepted file size.
/// - `stop`: time limit and cancellation signal.
pub fn acquire(
    instance: &Path,
    group: &str,
    source: &str,
    locator: &str,
    destination: &Path,
    max_bytes: u64,
    stop: &Stop,
) -> Result<(u64, String), Failure> {
    let invalid = |reason: &str| Failure::new(Outcome::InvalidInput, reason);
    let directory = open(instance, group, source, locator, false, stop)?;
    if directory.metadata().map_err(failure)?.len() > max_bytes {
        return Err(invalid("delivery exceeds max_bytes"));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| invalid("missing staging directory"))?;
    fs::create_dir_all(parent).map_err(failure)?;
    let temporary = parent.join(format!(".partial-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(failure)?;
        let mut digest = Sha256::new();
        let mut total = 0u64;
        let mut buffer = [0; 65536];
        let mut input = Stoppable {
            input: directory,
            stop,
        };
        loop {
            let count = input.read(&mut buffer).map_err(failure)?;
            if count == 0 {
                break;
            }
            total = total.saturating_add(count as u64);
            if total > max_bytes {
                return Err(invalid("delivery exceeds max_bytes"));
            }
            output.write_all(&buffer[..count]).map_err(failure)?;
            digest.update(&buffer[..count]);
        }
        let hash = format!("{:x}", digest.finalize());
        use std::os::unix::fs::PermissionsExt;
        output
            .set_permissions(fs::Permissions::from_mode(0o400))
            .and_then(|_| output.sync_all())
            .map_err(failure)?;
        let mut verification = Sha256::new();
        std::io::copy(
            &mut Stoppable {
                input: File::open(&temporary).map_err(failure)?,
                stop,
            },
            &mut verification,
        )
        .map_err(failure)?;
        if hash != format!("{:x}", verification.finalize()) {
            return Err(invalid("staging digest mismatch"));
        }
        fs::hard_link(&temporary, destination).map_err(failure)?;
        fs::remove_file(&temporary).map_err(failure)?;
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(failure)?;
        Ok((total, hash))
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// Acquire a local directory as a bounded deterministic tar stream.
///
/// Every directory and file is opened relative to its verified parent descriptor with
/// `O_NOFOLLOW`. Symbolic links and special files are rejected instead of archived.
pub fn acquire_directory(
    instance: &Path,
    group: &str,
    source: &str,
    locator: &str,
    destination: &Path,
    limits: &thot_core::DeliveryLimits,
    stop: &Stop,
) -> Result<(u64, String), Failure> {
    use std::collections::BTreeSet;

    let invalid = |reason: &str| Failure::new(Outcome::InvalidInput, reason);
    let directory = open(instance, group, source, locator, true, stop)?;
    let parent = destination
        .parent()
        .ok_or_else(|| invalid("missing staging directory"))?;
    fs::create_dir_all(parent).map_err(failure)?;
    let temporary = parent.join(format!(".partial-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(failure)?;
        let mut builder = tar::Builder::new(output);
        let mut total_bytes = 0u64;
        let mut total_files = 0usize;
        let mut total_entries = 0usize;
        let mut seen = BTreeSet::new();
        append_directory(
            &mut builder,
            &directory,
            "",
            &mut total_bytes,
            &mut total_files,
            &mut total_entries,
            &mut seen,
            limits,
            stop,
        )
        .map_err(failure)?;
        let output = builder.into_inner().map_err(failure)?;
        output.sync_all().map_err(failure)?;
        let archive_bytes = output.metadata().map_err(failure)?.len();
        let archive_limit = limits.max_bytes.saturating_add(
            (limits.max_files as u64)
                .saturating_mul(1024)
                .saturating_add(1024 * 1024),
        );
        if archive_bytes > archive_limit {
            return Err(invalid(
                "directory archive exceeds the bounded transfer size",
            ));
        }
        use std::os::unix::fs::PermissionsExt;
        output
            .set_permissions(fs::Permissions::from_mode(0o400))
            .map_err(failure)?;
        let mut digest = Sha256::new();
        std::io::copy(
            &mut Stoppable {
                input: File::open(&temporary).map_err(failure)?,
                stop,
            },
            &mut digest,
        )
        .map_err(failure)?;
        let hash = format!("{:x}", digest.finalize());
        fs::hard_link(&temporary, destination).map_err(failure)?;
        fs::remove_file(&temporary).map_err(failure)?;
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(failure)?;
        Ok((archive_bytes, hash))
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn append_directory<W: Write>(
    builder: &mut tar::Builder<W>,
    directory: &File,
    prefix: &str,
    total_bytes: &mut u64,
    total_files: &mut usize,
    total_entries: &mut usize,
    seen: &mut std::collections::BTreeSet<String>,
    limits: &thot_core::DeliveryLimits,
    stop: &Stop,
) -> std::io::Result<()> {
    use std::{
        os::unix::{fs::MetadataExt, io::FromRawFd},
        path::PathBuf,
    };
    let entries_path = format!("/proc/self/fd/{}", directory.as_raw_fd());
    let mut entries = fs::read_dir(entries_path)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        stop.check().map_err(std::io::Error::other)?;
        let name = entry.file_name().into_string().map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "directory contains a non-UTF-8 name",
            )
        })?;
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\0')
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "directory contains an unsafe entry name",
            ));
        }
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if path.len() > 255 || !seen.insert(path.clone()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "directory path is too long or duplicated",
            ));
        }
        *total_entries = total_entries.saturating_add(1);
        if *total_entries > limits.max_files.saturating_mul(2).saturating_add(1024) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "directory entry count exceeds limit",
            ));
        }
        let component = std::ffi::CString::new(name.as_str()).map_err(std::io::Error::other)?;
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                component.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let child = unsafe { File::from_raw_fd(fd) };
        let metadata = child.metadata()?;
        if metadata.is_dir() {
            let mut header = tar::Header::new_ustar();
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_mode(0o555);
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_cksum();
            builder.append_data(
                &mut header,
                PathBuf::from(format!("{path}/")),
                std::io::empty(),
            )?;
            append_directory(
                builder,
                &child,
                &path,
                total_bytes,
                total_files,
                total_entries,
                seen,
                limits,
                stop,
            )?;
        } else if metadata.is_file() {
            *total_files = total_files.saturating_add(1);
            *total_bytes = total_bytes.saturating_add(metadata.len());
            if *total_files > limits.max_files || *total_bytes > limits.max_bytes {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "directory exceeds delivery limits",
                ));
            }
            let mut header = tar::Header::new_ustar();
            header.set_size(metadata.len());
            header.set_mode(metadata.mode() & 0o555);
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_cksum();
            builder.append_data(
                &mut header,
                PathBuf::from(path),
                Stoppable { input: child, stop },
            )?;
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "directory contains a symlink or special file",
            ));
        }
    }
    Ok(())
}

impl crate::LocalFilesystemAgent {
    /// Describe a submission without copying it, or return nothing when it is not there.
    ///
    /// # Parameters
    /// - `group`: selected instance ID.
    /// - `submission`: place of the submission in a local source.
    /// - `stop`: time limit and cancellation signal.
    pub fn state(
        &self,
        group: &str,
        submission: &crate::Submission,
        stop: &Stop,
    ) -> Result<Option<crate::SubmissionState>, Failure> {
        let source = submission.source_directory.unwrap_or_default();
        let opened = open(
            &self.root,
            group,
            source,
            submission.locator,
            submission.directory,
            stop,
        );
        let file = match opened {
            Err(error) if error.outcome == Outcome::Missing => return Ok(None),
            opened => opened?,
        };
        let metadata = file.metadata().map_err(failure)?;
        let modified = if submission.directory {
            newest(&file, stop)
        } else {
            metadata.modified()
        };
        Ok(Some(crate::SubmissionState {
            bytes: (!submission.directory).then_some(metadata.len()),
            modified_at: Some(date(modified.map_err(failure)?)),
            checksum: None,
        }))
    }

    /// Calculate the digest that an acquisition would save now, without keeping a copy.
    ///
    /// # Parameters
    /// - `group`: selected instance ID.
    /// - `submission`: place of the submission in a local source.
    /// - `stop`: time limit and cancellation signal.
    pub fn sha256(
        &self,
        group: &str,
        submission: &crate::Submission,
        stop: &Stop,
    ) -> Result<String, Failure> {
        let source = submission.source_directory.unwrap_or_default();
        let input = open(
            &self.root,
            group,
            source,
            submission.locator,
            submission.directory,
            stop,
        )?;
        let mut output = DigestOnly::default();
        if submission.directory {
            let mut builder = tar::Builder::new(output);
            append_directory(
                &mut builder,
                &input,
                "",
                &mut 0,
                &mut 0,
                &mut 0,
                &mut Default::default(),
                &self.limits,
                stop,
            )
            .map_err(failure)?;
            output = builder.into_inner().map_err(failure)?;
        } else {
            std::io::copy(&mut Stoppable { input, stop }, &mut output).map_err(failure)?;
        }
        Ok(format!("{:x}", output.0.finalize()))
    }

    /// Acquire one assignment using this agent's configured root and byte limit.
    ///
    /// # Parameters
    /// - `self`: local agent bound to the project root and delivery limits.
    /// - `group`: selected instance ID.
    /// - `source`: validated local source path.
    /// - `locator`: relative `file:` assignment locator.
    /// - `destination`: exclusive run staging path.
    /// - `stop`: time limit and cancellation signal.
    pub fn acquire_assignment(
        &self,
        group: &str,
        source: &str,
        locator: &str,
        destination: &Path,
        stop: &Stop,
    ) -> Result<(u64, String), Failure> {
        acquire(
            &self.root,
            group,
            source,
            locator,
            destination,
            self.limits.max_bytes,
            stop,
        )
    }

    /// Acquire a directory assignment as a verified archive within configured limits.
    pub fn acquire_directory_assignment(
        &self,
        group: &str,
        source: &str,
        locator: &str,
        destination: &Path,
        stop: &Stop,
    ) -> Result<(u64, String), Failure> {
        acquire_directory(
            &self.root,
            group,
            source,
            locator,
            destination,
            &self.limits,
            stop,
        )
    }
}

/// Browse exactly one directory. Returned locators remain relative to this source.
/// Holding each ancestor descriptor prevents symlink traversal and tree inventories.
/// List one local source directory without following links or descending into subdirectories.
///
/// # Parameters
/// - `project`: canonical project directory.
/// - `group`: selected instance ID.
/// - `source`: local deliveries source path.
/// - `relative`: optional source-relative directory to list.
/// - `max_entries`: maximum number of returned entries.
pub fn browse(
    project: &Path,
    group: &str,
    source: &str,
    relative: Option<&str>,
    max_entries: usize,
) -> Result<Vec<BrowseEntry>, Failure> {
    let invalid = |reason: &str| Failure::new(Outcome::InvalidInput, reason);
    thot_core::on_demand::validate_id(group, "group").map_err(|e| invalid(&e))?;
    thot_core::on_demand::validate_local_path(source, "source").map_err(|e| invalid(&e))?;
    if source != "deliveries" && !source.starts_with("deliveries/") {
        return Err(invalid("source escapes instance deliveries"));
    }
    if let Some(relative) = relative {
        thot_core::on_demand::validate_local_path(relative, "directory")
            .map_err(|e| invalid(&e))?;
    }
    let mut directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(project)
        .map_err(failure)?;
    let combined = format!(
        "instances/{group}/{source}{}",
        relative.map(|p| format!("/{p}")).unwrap_or_default()
    );
    for component in combined.split('/') {
        let component =
            std::ffi::CString::new(component).map_err(|_| invalid("NUL in directory"))?;
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                component.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_DIRECTORY,
            )
        };
        if fd < 0 {
            return Err(failure(std::io::Error::last_os_error()));
        }
        directory = unsafe { File::from_raw_fd(fd) };
    }
    let mut entries = Vec::new();
    for entry in
        fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd())).map_err(failure)?
    {
        if entries.len() >= max_entries {
            return Err(invalid("directory exceeds entry limit"));
        }
        let entry = entry.map_err(failure)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| invalid("non-UTF-8 source name"))?;
        let kind = entry.file_type().map_err(failure)?;
        if !kind.is_file() && !kind.is_dir() {
            return Err(invalid("source contains symlink or special file"));
        }
        entries.push(BrowseEntry {
            locator: format!(
                "file:{}{}",
                relative.map(|p| format!("{p}/")).unwrap_or_default(),
                name
            ),
            directory: kind.is_dir(),
        });
    }
    entries.sort_by(|a, b| a.locator.cmp(&b.locator));
    Ok(entries)
}
#[derive(Debug, Serialize, Deserialize)]
pub struct BrowseEntry {
    pub locator: String,
    pub directory: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{Arc, atomic::AtomicBool},
        time::Duration,
    };

    fn stop(seconds: u64) -> Stop {
        Stop::after(
            Duration::from_secs(seconds),
            Arc::new(AtomicBool::new(false)),
        )
    }

    fn root() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("thot-confined-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("instances/demo/deliveries/a b/deep")).unwrap();
        fs::write(
            root.join("instances/demo/deliveries/a b/deep/script.sh"),
            b"\xff\x00test",
        )
        .unwrap();
        root
    }
    fn get(root: &Path, locator: &str) -> Result<(u64, String), Failure> {
        acquire(
            root,
            "demo",
            "deliveries",
            locator,
            &root.join("stage/input"),
            100,
            &stop(2),
        )
    }
    #[test]
    fn exact_nested_assignment_is_binary_safe_and_browse_is_one_level() {
        let root = root();
        let result = get(&root, "file:a b/deep/script.sh").unwrap();
        assert_eq!(result.0, 6);
        assert_eq!(fs::read(root.join("stage/input")).unwrap(), b"\xff\x00test");
        let entries = browse(&root, "demo", "deliveries", None, 10).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].directory);
        assert_eq!(entries[0].locator, "file:a b");
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn rejects_traversal_links_special_files_and_byte_overflow() {
        let root = root();
        assert!(matches!(
            get(&root, "file:../secret").unwrap_err().outcome,
            Outcome::InvalidInput
        ));
        std::os::unix::fs::symlink("a b", root.join("instances/demo/deliveries/link")).unwrap();
        assert!(matches!(
            get(&root, "file:link/deep/script.sh").unwrap_err().outcome,
            Outcome::InvalidInput
        ));
        let fifo = root.join("instances/demo/deliveries/fifo");
        let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(matches!(
            get(&root, "file:fifo").unwrap_err().outcome,
            Outcome::InvalidInput
        ));
        assert!(
            acquire(
                &root,
                "demo",
                "deliveries",
                "file:a b/deep/script.sh",
                &root.join("stage/tiny"),
                2,
                &stop(1)
            )
            .is_err()
        );
        assert!(!root.join("stage/tiny").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn source_unavailable_is_distinct_from_confirmed_missing_assignment() {
        let root = root();
        assert!(matches!(
            get(&root, "file:absent").unwrap_err().outcome,
            Outcome::Missing
        ));
        fs::remove_dir_all(root.join("instances/demo/deliveries")).unwrap();
        assert!(matches!(
            get(&root, "file:absent").unwrap_err().outcome,
            Outcome::Inaccessible
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn directory_acquisition_is_deterministic_bounded_and_rejects_links() {
        let root = root();
        fs::write(
            root.join("instances/demo/deliveries/a b/second.txt"),
            b"second",
        )
        .unwrap();
        let limits = thot_core::DeliveryLimits {
            max_bytes: 64,
            max_files: 4,
        };
        let first = acquire_directory(
            &root,
            "demo",
            "deliveries",
            "file:a b",
            &root.join("stage/first.tar"),
            &limits,
            &stop(2),
        )
        .unwrap();
        let second = acquire_directory(
            &root,
            "demo",
            "deliveries",
            "file:a b",
            &root.join("stage/second.tar"),
            &limits,
            &stop(2),
        )
        .unwrap();
        assert_eq!(first, second);
        let mut archive = tar::Archive::new(File::open(root.join("stage/first.tar")).unwrap());
        let names = archive
            .entries()
            .unwrap()
            .map(|entry| {
                entry
                    .unwrap()
                    .path()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        assert!(names.contains(&"deep/script.sh".to_owned()));
        assert!(names.contains(&"second.txt".to_owned()));
        for (limit, expected) in [
            (
                thot_core::DeliveryLimits {
                    max_bytes: 2,
                    max_files: 4,
                },
                "size",
            ),
            (
                thot_core::DeliveryLimits {
                    max_bytes: 64,
                    max_files: 1,
                },
                "files",
            ),
        ] {
            let destination = root.join(format!("stage/over-{expected}.tar"));
            assert!(
                acquire_directory(
                    &root,
                    "demo",
                    "deliveries",
                    "file:a b",
                    &destination,
                    &limit,
                    &stop(2),
                )
                .is_err()
            );
            assert!(!destination.exists());
        }

        std::os::unix::fs::symlink(
            "second.txt",
            root.join("instances/demo/deliveries/a b/link"),
        )
        .unwrap();
        assert!(
            acquire_directory(
                &root,
                "demo",
                "deliveries",
                "file:a b",
                &root.join("stage/linked.tar"),
                &limits,
                &stop(2),
            )
            .is_err()
        );
        assert!(!root.join("stage/linked.tar").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancel_and_time_limit_have_their_own_outcomes_and_leave_no_files() {
        let root = root();
        let cancelled = Stop::after(Duration::from_secs(9), Arc::new(AtomicBool::new(true)));
        let late = stop(0);
        let limits = thot_core::DeliveryLimits {
            max_bytes: 64,
            max_files: 4,
        };
        for (signal, outcome) in [(&cancelled, Outcome::Cancelled), (&late, Outcome::TimedOut)] {
            let destination = root.join("stage/stopped");
            let file = acquire(
                &root,
                "demo",
                "deliveries",
                "file:a b/deep/script.sh",
                &destination,
                100,
                signal,
            );
            let directory = acquire_directory(
                &root,
                "demo",
                "deliveries",
                "file:a b",
                &destination,
                &limits,
                signal,
            );
            for result in [file, directory] {
                let failure = result.unwrap_err();
                assert_eq!(failure.outcome, outcome);
                assert!(!failure.retryable());
            }
            assert!(fs::read_dir(root.join("stage")).map_or(0, |entries| entries.count()) == 0);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_faults_of_the_storage_are_retryable() {
        assert!(failure(std::io::Error::from_raw_os_error(libc::EIO)).retryable());
        assert!(failure(std::io::Error::from_raw_os_error(libc::ESTALE)).retryable());
        assert!(!failure(std::io::Error::from_raw_os_error(libc::ENOENT)).retryable());
        assert!(!failure(std::io::Error::other("connection reset by peer")).retryable());
    }

    #[test]
    fn state_and_digest_agree_with_the_acquired_copy() {
        let root = root();
        let deliveries = root.join("instances/demo/deliveries");
        fs::create_dir_all(deliveries.join("tree/inner")).unwrap();
        fs::write(deliveries.join("work.bin"), b"content").unwrap();
        fs::write(deliveries.join("tree/inner/a.txt"), b"a").unwrap();
        fs::write(deliveries.join("tree/b.txt"), b"b").unwrap();
        let limits = thot_core::DeliveryLimits {
            max_bytes: 1024,
            max_files: 10,
        };
        let agent = crate::LocalFilesystemAgent::with_limits(&root, ".", &limits).unwrap();
        let stop = stop(10);
        let place = |locator, directory| crate::Submission {
            source: "submissions",
            source_directory: Some("deliveries"),
            locator,
            directory,
        };

        let file = place("file:work.bin", false);
        let copy = agent
            .acquire_assignment("demo", "deliveries", file.locator, &root.join("c1"), &stop)
            .unwrap();
        assert_eq!(agent.sha256("demo", &file, &stop).unwrap(), copy.1);
        let state = agent.state("demo", &file, &stop).unwrap().unwrap();
        assert_eq!(state.bytes, Some(7));

        let tree = place("file:tree", true);
        let copy = agent
            .acquire_directory_assignment(
                "demo",
                "deliveries",
                tree.locator,
                &root.join("c2"),
                &stop,
            )
            .unwrap();
        assert_eq!(agent.sha256("demo", &tree, &stop).unwrap(), copy.1);
        let before = agent.state("demo", &tree, &stop).unwrap().unwrap();
        // The clock of the file system can advance in steps of some milliseconds.
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::remove_file(deliveries.join("tree/inner/a.txt")).unwrap();
        let after = agent.state("demo", &tree, &stop).unwrap().unwrap();
        assert_ne!(before.modified_at, after.modified_at);

        let absent = place("file:absent.bin", false);
        assert_eq!(agent.state("demo", &absent, &stop).unwrap(), None);
        fs::rename(&deliveries, root.join("elsewhere")).unwrap();
        assert!(agent.state("demo", &file, &stop).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
