//! Purpose: Shared bounded HTTPS image acquisition for Thot's KVM providers.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

use sha2::Digest;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// Download an HTTPS image and verify its expected SHA-512 before cache publication.
///
/// Redirects remain HTTPS only, the transfer is bounded to 8 GiB, writes to a
/// caller-owned private build path, and removes partial or mismatched bytes.
///
/// # Parameters
/// - `url`: pinned HTTPS source URL.
/// - `expected_sha512`: lowercase SHA-512 digest from the profile.
/// - `destination`: new private file path in the cache build directory.
/// - `deadline`: absolute deadline shared with provider preparation.
/// - `cancel`: run cancellation signal checked during streaming.
pub fn download_https(
    url: &str,
    expected_sha512: &str,
    destination: &Path,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<(), String> {
    const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
    if !url.starts_with("https://") {
        return Err("KVM image download requires HTTPS".into());
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || cancel.load(Ordering::SeqCst) {
        return Err("KVM image download cancelled or past its deadline".into());
    }
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .connect_timeout(remaining.min(Duration::from_secs(15)))
        .timeout(remaining)
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(url)
        .send()
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?;
    if response
        .content_length()
        .is_some_and(|size| size > MAX_IMAGE_BYTES)
    {
        return Err("Debian cloud image exceeds the 8 GiB download bound".into());
    }
    let mut image = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(destination)
        .map_err(|error| error.to_string())?;
    let mut digest = sha2::Sha512::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut bytes = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            let _ = fs::remove_file(destination);
            return Err("KVM image download cancelled".into());
        }
        if Instant::now() >= deadline {
            let _ = fs::remove_file(destination);
            return Err("KVM image download exceeded its deadline".into());
        }
        let count = match response.read(&mut buffer) {
            Ok(count) => count,
            Err(error) => {
                let _ = fs::remove_file(destination);
                return Err(error.to_string());
            }
        };
        if count == 0 {
            break;
        }
        bytes = bytes.saturating_add(count as u64);
        if bytes > MAX_IMAGE_BYTES {
            let _ = fs::remove_file(destination);
            return Err("Debian cloud image exceeds the 8 GiB download bound".into());
        }
        digest.update(&buffer[..count]);
        if let Err(error) = image.write_all(&buffer[..count]) {
            let _ = fs::remove_file(destination);
            return Err(error.to_string());
        }
    }
    if let Err(error) = image.sync_all() {
        let _ = fs::remove_file(destination);
        return Err(error.to_string());
    }
    if format!("{:x}", digest.finalize()) != expected_sha512 {
        let _ = fs::remove_file(destination);
        return Err("downloaded KVM image SHA-512 does not match the profile".into());
    }
    Ok(())
}
