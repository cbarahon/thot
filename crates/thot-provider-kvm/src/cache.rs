//! Purpose: Shared verified image download primitives for Thot's KVM providers.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

use std::{
    fs::{self, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

/// Download an HTTPS image and verify its expected SHA-512 before cache publication.
///
/// Redirects remain HTTPS only, the transfer writes to a caller-owned private build
/// path, and mismatched bytes are removed before returning an error.
///
/// # Parameters
/// - `url`: pinned HTTPS source URL.
/// - `expected_sha512`: lowercase SHA-512 digest from the profile.
/// - `destination`: new private file path in the cache build directory.
pub fn download_https(url: &str, expected_sha512: &str, destination: &Path) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("KVM image download requires HTTPS".into());
    }
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(url)
        .send()
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?;
    let mut image = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(destination)
        .map_err(|error| error.to_string())?;
    std::io::copy(&mut response, &mut image).map_err(|error| error.to_string())?;
    image.sync_all().map_err(|error| error.to_string())?;
    if super::hash(destination, true)? != expected_sha512 {
        let _ = fs::remove_file(destination);
        return Err("downloaded KVM image SHA-512 does not match the profile".into());
    }
    Ok(())
}
