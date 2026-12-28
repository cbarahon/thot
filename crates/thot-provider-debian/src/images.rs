//! Purpose: Find the latest official Debian cloud image.
//! Author: Carlos; created 2026-12-28; last edited 2026-12-28.

use std::{path::Path, sync::atomic::AtomicBool, time::Instant};
use thot_core::sandbox_contracts::provider::{ImageRequest, ImageSource, ResolvedImage};
use thot_provider_kvm::{cache::fetch_text, images};

/// Describes the current stable release of Debian.
const RELEASE: &str = "https://deb.debian.org/debian/dists/stable/Release";
const SERVER: &str = "https://cloud.debian.org/images/cloud";

/// Choose the image of a run. See `SandboxProvider::resolve_image`.
pub(super) fn resolve(
    request: &ImageRequest<'_>,
    cache: &Path,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<ResolvedImage, String> {
    images::resolve(&cache.join("debian"), request, deadline, cancel, || {
        latest(|url| fetch_text(url, deadline, cancel))
    })
}

/// Find the newest image of the stable release and its digest.
///
/// # Parameters
/// - `fetch`: reads a text file from a server.
fn latest(fetch: impl Fn(&str) -> Result<String, String>) -> Result<ResolvedImage, String> {
    let release = fetch(RELEASE)?;
    let (name, number) = (release_name(&release)?, release_number(&release)?);
    let image = format!("debian-{number}-genericcloud-amd64");
    let version = image_version(&fetch(&format!("{SERVER}/{name}/latest/{image}.json"))?)?;
    // The content of `latest` changes. The folder of the version does not.
    let folder = format!("{SERVER}/{name}/{version}");
    let file = format!("{image}-{version}.qcow2");
    let digests = fetch(&format!("{folder}/SHA512SUMS"))?;
    let sha512 = digests
        .lines()
        .filter_map(|line| line.split_once("  "))
        .find_map(|(digest, name)| (name == file).then(|| digest.to_owned()))
        .ok_or_else(|| format!("{folder}/SHA512SUMS has no digest for {file}"))?;
    Ok(ResolvedImage {
        url: format!("{folder}/{file}"),
        version: format!("{number}-{name}-{version}"),
        sha512,
        source: ImageSource::Latest,
        notice: None,
    })
}

/// Read a field of a Debian `Release` file.
fn field<'a>(release_file: &'a str, name: &str) -> Result<&'a str, String> {
    release_file
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
        .map(str::trim)
        .ok_or_else(|| format!("{RELEASE} has no {name}"))
}

/// Read the name of the stable release, such as `trixie`.
fn release_name(release_file: &str) -> Result<String, String> {
    let name = field(release_file, "Codename")?;
    if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return Err(format!("{RELEASE} has an unknown Codename: {name:?}"));
    }
    Ok(name.to_owned())
}

/// Read the main number of the stable release, such as `13` for 13.8.
fn release_number(release_file: &str) -> Result<u32, String> {
    let version = field(release_file, "Version")?;
    version
        .split('.')
        .next()
        .and_then(|number| number.parse().ok())
        .ok_or_else(|| format!("{RELEASE} has an unknown Version: {version:?}"))
}

/// Read the version of an image, such as `20261217-2695`, from the file published next to it.
fn image_version(json: &str) -> Result<String, String> {
    let description: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| format!("the description of the Debian image is not valid: {error}"))?;
    description["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|item| item["data"]["info"]["version"].as_str())
        // It becomes part of an address.
        .filter(|version| {
            !version.is_empty()
                && version
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'-')
        })
        .map(str::to_owned)
        .ok_or_else(|| "the description of the Debian image has no known version".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// First lines of the file of the server on 2026-12-28.
    const STABLE: &str = include_str!("../testdata/debian-stable-release.txt");
    const DESCRIPTION: &str = r#"{"apiVersion":"v1","items":[
        {"kind":"Build","data":{"info":{"arch":"amd64","release":"trixie","release_id":"13","version":"20261217-2695"},"packages":[]}},
        {"kind":"Upload","data":{"provider":"cloud.debian.org"}}]}"#;

    #[test]
    fn debian_release_name_comes_from_the_release_file() {
        assert_eq!(release_name(STABLE), Ok("trixie".into()));
        assert_eq!(release_number(STABLE), Ok(13));
        assert!(release_name("Suite: stable\n").is_err());
        assert!(release_name("Codename: ../other\n").is_err());
    }

    #[test]
    fn image_version_comes_from_its_description() {
        assert_eq!(image_version(DESCRIPTION), Ok("20261217-2695".into()));
        assert!(image_version("<html>").is_err());
        assert!(image_version(&DESCRIPTION.replace("20261217-2695", "../1")).is_err());
    }

    #[test]
    fn latest_image_has_a_permanent_address_and_the_digest_of_the_server() {
        let digest = "a".repeat(128);
        let image = latest(|url| {
            Ok(match url.rsplit('/').next().unwrap() {
                "Release" => STABLE.to_owned(),
                "debian-13-genericcloud-amd64.json" => DESCRIPTION.to_owned(),
                "SHA512SUMS" => format!(
                    "{}  debian-13-generic-amd64-20261217-2695.qcow2\n{digest}  debian-13-genericcloud-amd64-20261217-2695.qcow2\n",
                    "b".repeat(128)
                ),
                other => return Err(other.to_owned()),
            })
        })
        .unwrap();
        assert_eq!(
            image.url,
            "https://cloud.debian.org/images/cloud/trixie/20261217-2695/debian-13-genericcloud-amd64-20261217-2695.qcow2"
        );
        assert_eq!(image.version, "13-trixie-20261217-2695");
        assert_eq!(image.sha512, digest);
        image.validate().unwrap();
    }
}
