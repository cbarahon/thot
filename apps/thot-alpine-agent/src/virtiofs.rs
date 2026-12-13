//! Purpose: Mount Thot's per-student input export read-only and verify published bytes.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
    process::Command,
};
use thot_core::sandbox_protocol::{InputMountedResponse, PublishInputDescriptor};

const MOUNT: &str = "/run/thot-inputs";

/// Mount the authenticated input export read-only and verify one published file.
///
/// # Parameters
/// - `input`: tag, filename and digest supplied by the authenticated host.
/// - `run`: run identity bound to the current agent session.
/// - `student`: student identity bound to the current agent session.
pub fn publish_input(
    input: PublishInputDescriptor,
    run: &str,
    student: &str,
) -> Result<InputMountedResponse, String> {
    if input.run_id != run
        || input.student_unit_id != student
        || input.tag.len() > 64
        || !input
            .tag
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || input.filename.is_empty()
        || input.filename.contains('/')
        || input.filename.starts_with('.')
        || !input
            .filename
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        || input.sha256.len() != 64
        || !input.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("invalid input publication identity".into());
    }
    fs::create_dir_all(MOUNT).map_err(|error| error.to_string())?;
    if !mounted(Path::new(MOUNT))? {
        let output = Command::new("mount")
            .args([
                "-t",
                "virtiofs",
                "-o",
                "ro,nosuid,nodev,noexec",
                &input.tag,
                MOUNT,
            ])
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "read-only virtiofs mount failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    let options = fs::read_to_string("/proc/mounts").map_err(|error| error.to_string())?;
    let mount = options
        .lines()
        .find(|line| line.split_whitespace().nth(1) == Some(MOUNT))
        .ok_or("virtiofs mount did not appear")?;
    let fields = mount.split_whitespace().collect::<Vec<_>>();
    if fields.len() < 4 || fields[0] != input.tag || !fields[3].split(',').any(|flag| flag == "ro")
    {
        return Err("input export is not mounted read-only from the expected tag".into());
    }
    let path = Path::new(MOUNT).join(&input.filename);
    let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("published input is not a regular file".into());
    }
    let mut file = File::open(&path).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    let digest = format!("{:x}", hasher.finalize());
    if digest != input.sha256 {
        return Err("published input digest mismatch".into());
    }
    Ok(InputMountedResponse {
        run_id: run.into(),
        student_unit_id: student.into(),
        sha256: digest,
        path,
        read_only: true,
    })
}

/// Unmount the fixed guest input mount after consumers have finished.
///
/// # Parameters
/// This helper takes no parameters; the mount location is fixed by the guest contract.
pub fn detach_inputs() -> Result<(), String> {
    if mounted(Path::new(MOUNT))? {
        let output = Command::new("umount")
            .arg(MOUNT)
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "input export unmount failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    Ok(())
}

/// Check whether the fixed path is currently a mount point.
///
/// # Parameters
/// - `path`: guest-local path to search in the kernel mount table.
fn mounted(path: &Path) -> Result<bool, String> {
    let mounts = fs::read_to_string("/proc/mounts").map_err(|error| error.to_string())?;
    let path = path.to_str().ok_or("mount path is not UTF-8")?;
    Ok(mounts
        .lines()
        .any(|line| line.split_whitespace().nth(1) == Some(path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reject forged session identity and path components before invoking mount.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn input_publication_rejects_identity_and_traversal() {
        let input = |run_id: &str, filename: &str| PublishInputDescriptor {
            run_id: run_id.into(),
            student_unit_id: "student-a".into(),
            tag: "aabbccdd".into(),
            filename: filename.into(),
            sha256: "a".repeat(64),
        };
        assert!(publish_input(input("other-run", "ova"), "run-a", "student-a").is_err());
        assert!(publish_input(input("run-a", "../ova"), "run-a", "student-a").is_err());
        assert!(publish_input(input("run-a", ".manifest"), "run-a", "student-a").is_err());
    }
}
