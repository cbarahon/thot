//! Purpose: Find the latest official Alpine image.
//! Author: Carlos; created 2026-12-28; last edited 2026-12-28.

use std::{path::Path, sync::atomic::AtomicBool, time::Instant};
use thot_core::sandbox_contracts::provider::{ImageRequest, ImageSource, ResolvedImage};
use thot_provider_kvm::{cache::fetch_text, images};

const SERVER: &str = "https://dl-cdn.alpinelinux.org/alpine";

/// File name of a cloud image, with the parts that order it by age.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ImageName {
    version: [u32; 3],
    revision: u32,
    file: String,
}

/// Choose the image of a run. See `SandboxProvider::resolve_image`.
pub(super) fn resolve(
    request: &ImageRequest<'_>,
    cache: &Path,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<ResolvedImage, String> {
    images::resolve(&cache.join("alpine"), request, deadline, cancel, || {
        latest(|url| fetch_text(url, deadline, cancel))
    })
}

/// Find the newest image and its digest.
///
/// # Parameters
/// - `fetch`: reads a text file from the server.
fn latest(fetch: impl Fn(&str) -> Result<String, String>) -> Result<ResolvedImage, String> {
    let list = format!("{SERVER}/latest-stable/releases/cloud/");
    let image = newest_image(&fetch(&list)?).ok_or_else(|| {
        format!("{list}: the list has no x86_64 cloud image with a name that Thot knows")
    })?;
    let [major, minor, patch] = image.version;
    // `latest-stable` changes with each release. The folder of the release does not.
    let url = format!("{SERVER}/v{major}.{minor}/releases/cloud/{}", image.file);
    let digest = fetch(&format!("{url}.sha512"))?;
    let sha512 = digest
        .split_whitespace()
        .next()
        .ok_or_else(|| format!("{url}.sha512: the file is empty"))?
        .to_owned();
    Ok(ResolvedImage {
        url,
        version: format!("{major}.{minor}.{patch}-r{}", image.revision),
        sha512,
        source: ImageSource::Latest,
        notice: None,
    })
}

/// Find the newest image that starts with BIOS in the list of files of the server.
///
/// # Parameters
/// - `listing`: web page with the names between quotation marks.
fn newest_image(listing: &str) -> Option<ImageName> {
    listing.split('"').filter_map(image_name).max()
}

/// Read a file name, with or without the text that names had before Alpine 3.24.2.
///
/// `generic_alpine-3.24.1-x86_64-bios-cloudinit-r0.qcow2` became
/// `alpine-3.24.2-x86_64-cloudinit-r0.qcow2`, which starts with BIOS and with UEFI.
fn image_name(file: &str) -> Option<ImageName> {
    let name = file.strip_suffix(".qcow2")?;
    let name = name.strip_prefix("generic_").unwrap_or(name);
    let (version, rest) = name.strip_prefix("alpine-")?.split_once("-x86_64-")?;
    let rest = rest.strip_prefix("bios-").unwrap_or(rest);
    let number = |text: &str| {
        text.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| text.parse::<u32>().ok())?
    };
    let version = version
        .split('.')
        .map(number)
        .collect::<Option<Vec<_>>>()?
        .try_into()
        .ok()?;
    Some(ImageName {
        version,
        revision: number(rest.strip_prefix("cloudinit-r")?)?,
        file: file.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists of the server on 2026-12-28, only with the x86_64 disk images.
    const OLD_AND_NEW_NAMES: &str = include_str!("../testdata/alpine-3.24-cloud.html");
    const NEW_NAMES: &str = include_str!("../testdata/alpine-3.25-cloud.html");

    #[test]
    fn newest_alpine_image_is_found_with_old_and_new_names() {
        let newest = |listing| newest_image(listing).map(|image| image.file);
        assert_eq!(
            newest(NEW_NAMES).as_deref(),
            Some("alpine-3.25.1-x86_64-cloudinit-r0.qcow2")
        );
        assert_eq!(
            newest(OLD_AND_NEW_NAMES).as_deref(),
            Some("alpine-3.24.4-x86_64-cloudinit-r0.qcow2")
        );
        let only_old = OLD_AND_NEW_NAMES
            .lines()
            .filter(|line| line.contains("generic_"))
            .collect::<String>();
        assert_eq!(
            newest(&only_old).as_deref(),
            Some("generic_alpine-3.24.1-x86_64-bios-cloudinit-r0.qcow2")
        );
        assert_eq!(newest("<html>maintenance</html>"), None);
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        let listing = r#""alpine-3.9.0-x86_64-cloudinit-r9.qcow2" "alpine-3.10.0-x86_64-cloudinit-r2.qcow2" "alpine-3.10.0-x86_64-cloudinit-r10.qcow2""#;
        let newest = newest_image(listing).unwrap();
        assert_eq!((newest.version, newest.revision), ([3, 10, 0], 10));
    }

    #[test]
    fn latest_image_has_a_permanent_address_and_the_digest_of_the_server() {
        let digest = "a".repeat(128);
        let image = latest(|url| {
            Ok(if url.ends_with(".sha512") {
                format!("{digest}\n")
            } else {
                NEW_NAMES.to_owned()
            })
        })
        .unwrap();
        assert_eq!(
            image.url,
            "https://dl-cdn.alpinelinux.org/alpine/v3.25/releases/cloud/alpine-3.25.1-x86_64-cloudinit-r0.qcow2"
        );
        assert_eq!(image.version, "3.25.1-r0");
        assert_eq!(image.sha512, digest);
        image.validate().unwrap();
    }
}
