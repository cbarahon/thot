use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};
use thot_core::sandbox_protocol::{AgentResponse, CaptureReference};
pub fn directory(id: &str) -> Result<std::path::PathBuf, String> {
    if id.len() != 32 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid capture handle".into());
    }
    Ok(Path::new("/work/.thot/captures").join(id))
}
pub fn prepare() -> Result<(String, String), String> {
    let id = uuid_id()?;
    let path = directory(&id)?;
    fs::create_dir_all(&path).map_err(|error| error.to_string())?;
    let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    if unsafe { libc::chown(name.as_ptr(), 1001, 1001) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
        .map_err(|error| error.to_string())?;
    Ok((id, path.display().to_string()))
}
fn uuid_id() -> Result<String, String> {
    let mut random = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut random))
        .map_err(|error| error.to_string())?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}
pub fn seal(
    id: &str,
    limits: &thot_core::native_test::CaptureOptions,
    result: thot_core::native_test::CaptureResult,
) -> Result<CaptureReference, String> {
    let root = directory(id)?;
    let inspect = |name: &str, limit: usize| -> Result<(u64, String), String> {
        let path = root.join(name);
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .map_err(|error| error.to_string())?;
        let meta = file.metadata().map_err(|error| error.to_string())?;
        if !meta.is_file() || meta.len() > limit as u64 {
            return Err("invalid captured stream".into());
        }
        let mut digest = Sha256::new();
        std::io::copy(&mut file, &mut digest).map_err(|error| error.to_string())?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o400))
            .map_err(|error| error.to_string())?;
        Ok((meta.len(), format!("{:x}", digest.finalize())))
    };
    let (stdout_bytes, stdout_sha256) = inspect("stdout", limits.stdout_bytes)?;
    let (stderr_bytes, stderr_sha256) = inspect("stderr", limits.stderr_bytes)?;
    let path = std::ffi::CString::new(root.as_os_str().as_encoded_bytes()).unwrap();
    if unsafe { libc::chown(path.as_ptr(), 0, 0) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    fs::set_permissions(root, fs::Permissions::from_mode(0o500))
        .map_err(|error| error.to_string())?;
    Ok(CaptureReference {
        id: id.into(),
        stdout_bytes,
        stderr_bytes,
        stdout_sha256,
        stderr_sha256,
        stdout_truncated: result.stdout_truncated,
        stderr_truncated: result.stderr_truncated,
    })
}
pub fn read(id: &str, stderr: bool, offset: u64) -> Result<AgentResponse, String> {
    let path = directory(id)?.join(if stderr { "stderr" } else { "stdout" });
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    if offset > size {
        return Err("capture offset exceeds stream".into());
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| error.to_string())?;
    let mut bytes = vec![0; 65536];
    let count = file.read(&mut bytes).map_err(|error| error.to_string())?;
    bytes.truncate(count);
    Ok(AgentResponse::CaptureChunk {
        bytes,
        complete: offset + count as u64 == size,
    })
}

/// Persist agent-captured bytes under an agent-owned handle.
pub fn store(
    stdout: &[u8],
    stderr: &[u8],
    stdout_truncated: bool,
    stderr_truncated: bool,
) -> Result<CaptureReference, String> {
    let id = uuid_id()?;
    let path = directory(&id)?;
    let parent = path.parent().ok_or("capture root missing")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    fs::create_dir(&path).map_err(|e| e.to_string())?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    fs::write(path.join("stdout"), stdout).map_err(|e| e.to_string())?;
    fs::write(path.join("stderr"), stderr).map_err(|e| e.to_string())?;
    Ok(CaptureReference {
        id,
        stdout_bytes: stdout.len() as u64,
        stderr_bytes: stderr.len() as u64,
        stdout_sha256: format!("{:x}", Sha256::digest(stdout)),
        stderr_sha256: format!("{:x}", Sha256::digest(stderr)),
        stdout_truncated,
        stderr_truncated,
    })
}
