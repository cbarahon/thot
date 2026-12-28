//! Purpose: Shared bounded HTTPS downloads for Thot's KVM providers.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-28.

use sha2::Digest;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Lists and digests are far smaller. This only protects the memory of the host.
const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;
/// Longest wait for a list or a digest, so that an unreachable server is noticed soon.
const TEXT_TIMEOUT: Duration = Duration::from_secs(30);

/// Create a client limited to HTTPS and to the time that is left.
fn client(
    deadline: Instant,
    longest: Option<Duration>,
    cancel: &AtomicBool,
) -> Result<reqwest::blocking::Client, String> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || cancel.load(Ordering::SeqCst) {
        return Err("image download cancelled or past its deadline".into());
    }
    let remaining = longest.map_or(remaining, |longest| remaining.min(longest));
    reqwest::blocking::Client::builder()
        .https_only(true)
        .connect_timeout(remaining.min(Duration::from_secs(15)))
        .timeout(remaining)
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|error| error.to_string())
}

/// Explain a failed request, including the cause that `reqwest` leaves out of its message.
fn request_error(error: reqwest::Error) -> String {
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(error) = cause {
        text = format!("{text}: {error}");
        cause = error.source();
    }
    text
}

/// Read a small text file, such as a list of images or a digest.
///
/// # Parameters
/// - `url`: HTTPS address.
/// - `deadline`: time when the request must stop. It never takes more than 30 seconds.
/// - `cancel`: run cancellation signal, checked before the request.
pub fn fetch_text(url: &str, deadline: Instant, cancel: &AtomicBool) -> Result<String, String> {
    let response = client(deadline, Some(TEXT_TIMEOUT), cancel)?
        .get(url)
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(request_error)?;
    let mut text = String::new();
    response
        .take(MAX_TEXT_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|error| format!("{url}: {error}"))?;
    if text.len() as u64 > MAX_TEXT_BYTES {
        return Err(format!("{url}: the file is too large to be a list"));
    }
    Ok(text)
}

/// What a server says about the content of an address, to know if it changed.
///
/// # Returns
/// The `ETag` and the size, or nothing when the server does not give both.
pub fn fingerprint(url: &str, deadline: Instant, cancel: &AtomicBool) -> Option<String> {
    let response = client(deadline, Some(TEXT_TIMEOUT), cancel)
        .ok()?
        .head(url)
        .send()
        .and_then(|response| response.error_for_status())
        .ok()?;
    let header = |name| response.headers().get(name)?.to_str().ok();
    Some(format!("{} {}", header("etag")?, header("content-length")?))
}

/// Download a file and calculate its SHA-512. Partial or wrong files are removed.
///
/// Redirects must stay on HTTPS and the file can have at most 8 GiB.
///
/// # Parameters
/// - `url`: HTTPS source URL.
/// - `expected_sha512`: lowercase digest that the file must have, when it is known.
/// - `destination`: new private file.
/// - `deadline`: absolute deadline shared with provider preparation.
/// - `cancel`: run cancellation signal checked during streaming.
///
/// # Returns
/// The calculated digest.
pub fn download_https(
    url: &str,
    expected_sha512: Option<&str>,
    destination: &Path,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err("KVM image download requires HTTPS".into());
    }
    let response = client(deadline, None, cancel)?
        .get(url)
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(request_error)?;
    if response
        .content_length()
        .is_some_and(|size| size > MAX_IMAGE_BYTES)
    {
        return Err(format!("{url}: the image is larger than 8 GiB"));
    }
    let mut image = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(destination)
        .map_err(|error| error.to_string())?;
    let result =
        save(response, &mut image, deadline, cancel).and_then(|digest| match expected_sha512 {
            Some(expected) if expected != digest => Err(format!(
                "{url}: the downloaded image does not have the expected SHA-512 digest. Expected {expected}, found {digest}"
            )),
            _ => Ok(digest),
        });
    if result.is_err() {
        let _ = fs::remove_file(destination);
    }
    result
}

/// Copy a download to disk and return its SHA-512.
fn save(
    mut source: impl Read,
    file: &mut fs::File,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let mut digest = sha2::Sha512::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut bytes = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("image download cancelled".into());
        }
        if Instant::now() >= deadline {
            return Err("image download exceeded its deadline".into());
        }
        let count = source
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        bytes = bytes.saturating_add(count as u64);
        if bytes > MAX_IMAGE_BYTES {
            return Err("the image is larger than 8 GiB".into());
        }
        digest.update(&buffer[..count]);
        file.write_all(&buffer[..count])
            .map_err(|error| error.to_string())?;
    }
    file.sync_all().map_err(|error| error.to_string())?;
    Ok(format!("{:x}", digest.finalize()))
}
