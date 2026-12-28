//! Purpose: Choose the disk image of a run and remember the last one prepared.
//! Author: Carlos; created 2026-12-28; last edited 2026-12-28.
//!
//! Every system has a folder in the cache, such as `alpine`. Its `images` folder has one record
//! for the latest official image and one for each address used, and images downloaded only to
//! calculate their digest, until the baseline is prepared.

use crate::cache::{download_https, fingerprint};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Instant, SystemTime},
};
use thot_core::sandbox_contracts::provider::{ImageRequest, ImageSource, ResolvedImage};

/// Name of the record of the latest official image.
const LATEST: &str = "latest";
const DOWNLOAD_PREFIX: &str = ".download-";

/// An image chosen before on this computer.
#[derive(Serialize, Deserialize)]
struct Record {
    /// `latest`, or the address in the configuration.
    request: String,
    image: ResolvedImage,
    /// Whether a baseline was prepared with it.
    prepared: bool,
    /// What the server said about the file when it was downloaded. See [`fingerprint`].
    #[serde(default)]
    fingerprint: Option<String>,
}

/// Choose the exact image of a run.
///
/// # Parameters
/// - `root`: cache folder of the system.
/// - `request`: image asked for in the configuration.
/// - `deadline`: time when the search and any download must stop.
/// - `cancel`: run cancellation signal.
/// - `latest`: finds the latest official image of the system.
pub fn resolve(
    root: &Path,
    request: &ImageRequest<'_>,
    deadline: Instant,
    cancel: &AtomicBool,
    latest: impl FnOnce() -> Result<ResolvedImage, String>,
) -> Result<ResolvedImage, String> {
    let (name, found) = match (request.url, request.sha512) {
        (None, Some(_)) => return Err("an image digest needs the address of its image".into()),
        (Some(url), Some(sha512)) => {
            let image = ResolvedImage {
                url: url.into(),
                version: version(request, url),
                sha512: sha512.into(),
                source: ImageSource::ProjectUrl,
                notice: None,
            };
            image.validate()?;
            return Ok(image);
        }
        (Some(url), None) => {
            let current = fingerprint(url, deadline, cancel);
            let download = |partial: &Path| download_https(url, None, partial, deadline, cancel);
            (url, unverified(root, request, url, current, download))
        }
        (None, None) => (LATEST, latest()),
    };
    let error = match found {
        Ok(image) => {
            image.validate()?;
            return Ok(image);
        }
        Err(error) => error,
    };
    if cancel.load(Ordering::SeqCst) {
        return Err("the run was cancelled while its image was being chosen".into());
    }
    match load(root, name).filter(|record| record.prepared) {
        Some(record) => Ok(ResolvedImage {
            source: ImageSource::LastPrepared,
            notice: Some(format!(
                "Thot could not get the image from its server, so it uses the last one prepared on this computer. {error}"
            )),
            ..record.image
        }),
        None => Err(format!(
            "cannot get the image of the platform, and none has been prepared on this computer yet. Check the Internet connection, or set platform.image_url to another address. {error}"
        )),
    }
}

/// Name an image given by address.
fn version(request: &ImageRequest<'_>, url: &str) -> String {
    request.version.map_or_else(
        || url.rsplit('/').next().unwrap_or(url).to_owned(),
        str::to_owned,
    )
}

/// Get the digest of an address that has none in the configuration.
///
/// # Parameters
/// - `current`: what the server says about the file now. See [`fingerprint`].
/// - `download`: saves the file and returns its digest.
fn unverified(
    root: &Path,
    request: &ImageRequest<'_>,
    url: &str,
    current: Option<String>,
    download: impl FnOnce(&Path) -> Result<String, String>,
) -> Result<ResolvedImage, String> {
    let known = load(root, url)
        .filter(|record| current.is_some() && record.fingerprint == current)
        .map(|record| record.image.sha512);
    let sha512 = match known {
        Some(sha512) => sha512,
        None => {
            let folder = folder(root)?;
            remove_partial_downloads(&folder)?;
            let partial = folder.join(format!("{DOWNLOAD_PREFIX}{}", uuid::Uuid::new_v4()));
            let sha512 = download(&partial)?;
            fs::rename(&partial, downloaded(root, &sha512)).map_err(|error| error.to_string())?;
            sha512
        }
    };
    let image = ResolvedImage {
        url: url.into(),
        version: version(request, url),
        source: ImageSource::ProjectUrl,
        notice: Some(format!(
            "platform.image_sha512 is not set, so Thot cannot check that this is the image you expect. To always use this one, set it to {sha512}"
        )),
        sha512,
    };
    let prepared = load(root, url)
        .is_some_and(|record| record.prepared && record.image.sha512 == image.sha512);
    save(
        root,
        &Record {
            request: url.into(),
            image: image.clone(),
            prepared,
            fingerprint: current,
        },
    )?;
    Ok(image)
}

/// Put the image of a run in `destination`, from an earlier download or from its address.
///
/// # Parameters
/// - `root`: cache folder of the system.
/// - `image`: image saved in the plan.
/// - `destination`: new private file.
/// - `deadline`: preparation deadline.
/// - `cancel`: run cancellation signal.
pub fn obtain(
    root: &Path,
    image: &ResolvedImage,
    destination: &Path,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let saved = downloaded(root, &image.sha512);
    if fs::symlink_metadata(&saved).is_ok_and(|metadata| metadata.is_file()) {
        if crate::hash(&saved, true)? == image.sha512 {
            return fs::rename(&saved, destination).map_err(|error| error.to_string());
        }
        fs::remove_file(&saved).map_err(|error| error.to_string())?;
    }
    download_https(
        &image.url,
        Some(&image.sha512),
        destination,
        deadline,
        cancel,
    )
    .map(drop)
}

/// Remember that a baseline was prepared with an image, for a run without Internet access.
///
/// # Parameters
/// - `root`: cache folder of the system.
/// - `image`: image saved in the plan.
pub fn record_prepared(root: &Path, image: &ResolvedImage) -> Result<(), String> {
    let request = match image.source {
        ImageSource::Latest => LATEST,
        ImageSource::ProjectUrl => &image.url,
        // It is already recorded: that is where it came from.
        ImageSource::LastPrepared => return Ok(()),
    };
    // The baseline has its own copy.
    match fs::remove_file(downloaded(root, &image.sha512)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(error.to_string());
        }
        _ => {}
    }
    let fingerprint = load(root, request)
        .filter(|record| record.image.sha512 == image.sha512)
        .and_then(|record| record.fingerprint);
    save(
        root,
        &Record {
            request: request.into(),
            image: image.clone(),
            prepared: true,
            fingerprint,
        },
    )
}

/// Return the folder of records and downloads, and create it if it is missing.
fn folder(root: &Path) -> Result<PathBuf, String> {
    let folder = root.join("images");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .map_err(|error| format!("{}: {error}", folder.display()))?;
    Ok(folder)
}

fn downloaded(root: &Path, sha512: &str) -> PathBuf {
    root.join("images").join(format!("{sha512}.qcow2"))
}

fn record_path(root: &Path, request: &str) -> PathBuf {
    root.join("images")
        .join(format!("{:x}.json", Sha256::digest(request)))
}

/// Read a record. One that cannot be read is the same as none: it is only a memory aid.
fn load(root: &Path, request: &str) -> Option<Record> {
    let record: Record =
        serde_json::from_slice(&fs::read(record_path(root, request)).ok()?).ok()?;
    (record.request == request && record.image.validate().is_ok()).then_some(record)
}

fn save(root: &Path, record: &Record) -> Result<(), String> {
    let folder = folder(root)?;
    let temporary = folder.join(format!(".record-{}", uuid::Uuid::new_v4()));
    crate::write(
        &temporary,
        &serde_json::to_vec_pretty(record).map_err(|error| error.to_string())?,
    )?;
    fs::rename(&temporary, record_path(root, &record.request))
        .map_err(|error| error.to_string())?;
    crate::sync(&folder)
}

/// Remove downloads left by an engine that was stopped. Only one run is active per account.
fn remove_partial_downloads(folder: &Path) -> Result<(), String> {
    for entry in fs::read_dir(folder).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(DOWNLOAD_PREFIX))
        {
            fs::remove_file(entry.path()).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

/// A prepared system in the cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedBaseline {
    /// Folder of the baseline. It can be deleted when no run uses it.
    pub path: PathBuf,
    /// Version of its image, if it was recorded.
    pub version: Option<String>,
    /// Space that it takes on disk.
    pub bytes: u64,
    pub last_used: Option<SystemTime>,
    pub in_use: bool,
}

/// List the baselines of one system, the least recently used first.
///
/// # Parameters
/// - `root`: cache folder of the system.
pub fn baselines(root: &Path) -> Result<Vec<CachedBaseline>, String> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", root.display())),
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        let Some(key) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        let mut bytes = 0;
        for file in fs::read_dir(&path).map_err(|error| error.to_string())? {
            let metadata = file
                .and_then(|file| file.metadata())
                .map_err(|error| error.to_string())?;
            bytes += metadata.blocks() * 512;
        }
        let version = fs::read(path.join("preparation.json"))
            .ok()
            .and_then(|record| serde_json::from_slice::<serde_json::Value>(&record).ok())
            .and_then(|record| Some(record["release"].as_str()?.to_owned()));
        let last_used = fs::metadata(root.join("locks").join(format!("{key}.lock")))
            .and_then(|metadata| metadata.modified())
            .ok();
        // A guest holds a shared lock while it uses the disk.
        let in_use =
            fs::File::open(path.join("lease")).is_ok_and(|lease| lease.try_lock().is_err());
        found.push(CachedBaseline {
            version,
            bytes,
            last_used,
            in_use,
            path,
        });
    }
    found.sort_by(|a, b| (a.last_used, &a.path).cmp(&(b.last_used, &b.path)));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Cache(PathBuf);
    impl Cache {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("thot-images-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Cache {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn image(source: ImageSource) -> ResolvedImage {
        ResolvedImage {
            url: "https://example.invalid/system-1.qcow2".into(),
            version: "1".into(),
            sha512: "a".repeat(128),
            source,
            notice: None,
        }
    }

    fn choose(
        cache: &Cache,
        request: &ImageRequest<'_>,
        latest: Result<ResolvedImage, String>,
    ) -> Result<ResolvedImage, String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        resolve(&cache.0, request, deadline, &AtomicBool::new(false), || {
            latest
        })
    }

    #[test]
    fn offline_run_uses_the_last_prepared_image_and_says_so() {
        let cache = Cache::new();
        let request = ImageRequest::default();
        let offline = || Err("server not found".to_owned());

        let error = choose(&cache, &request, offline()).unwrap_err();
        assert!(error.contains("none has been prepared"), "{error}");
        assert!(error.contains("server not found"), "{error}");

        let latest = image(ImageSource::Latest);
        assert_eq!(
            choose(&cache, &request, Ok(latest.clone())),
            Ok(latest.clone())
        );
        // Choosing an image does not mean that it could be prepared.
        assert!(choose(&cache, &request, offline()).is_err());

        record_prepared(&cache.0, &latest).unwrap();
        let chosen = choose(&cache, &request, offline()).unwrap();
        assert_eq!(chosen.source, ImageSource::LastPrepared);
        assert_eq!((&chosen.url, &chosen.sha512), (&latest.url, &latest.sha512));
        assert!(chosen.summary().contains("last image prepared"));
        assert!(chosen.summary().contains("server not found"));

        // The next runs without Internet access find it too.
        record_prepared(&cache.0, &chosen).unwrap();
        assert_eq!(choose(&cache, &request, offline()), Ok(chosen));
    }

    #[test]
    fn address_with_digest_needs_no_server() {
        let cache = Cache::new();
        let digest = "b".repeat(128);
        let mut request = ImageRequest {
            url: Some("https://example.invalid/images/exam.qcow2"),
            sha512: Some(&digest),
            version: None,
        };
        let chosen = choose(&cache, &request, Err("not asked".into())).unwrap();
        assert_eq!(chosen.version, "exam.qcow2");
        assert_eq!(chosen.source, ImageSource::ProjectUrl);
        assert_eq!(chosen.notice, None);
        request.version = Some("exam 2026");
        let chosen = choose(&cache, &request, Err("not asked".into())).unwrap();
        assert_eq!(chosen.version, "exam 2026");
        request.url = None;
        assert!(choose(&cache, &request, Err("not asked".into())).is_err());
    }

    #[test]
    fn address_without_digest_warns_and_records_the_digest() {
        let cache = Cache::new();
        let url = "https://example.invalid/images/exam.qcow2";
        let request = ImageRequest {
            url: Some(url),
            ..Default::default()
        };
        let digest = "c".repeat(128);
        let get = |current: Option<&str>, digest: Option<&str>| {
            unverified(
                &cache.0,
                &request,
                url,
                current.map(str::to_owned),
                |partial| {
                    fs::write(partial, b"disk").unwrap();
                    digest.map(str::to_owned).ok_or("downloaded".to_owned())
                },
            )
        };
        let chosen = get(Some("v1"), Some(&digest)).unwrap();
        assert_eq!(chosen.sha512, digest);
        assert!(chosen.summary().contains("image_sha512 is not set"));
        assert!(chosen.summary().contains(&digest));
        // The preparation finds the file, instead of downloading it again.
        assert!(downloaded(&cache.0, &digest).is_file());

        // The same file on the server is not downloaded again. A different one is.
        assert_eq!(get(Some("v1"), None), Ok(chosen));
        assert!(get(Some("v2"), None).is_err());
        assert!(get(None, None).is_err());
        let changed = get(Some("v2"), Some(&"d".repeat(128))).unwrap();
        assert_eq!(changed.sha512, "d".repeat(128));
        // The unfinished downloads of the failed attempts are gone.
        let partial = fs::read_dir(cache.0.join("images"))
            .unwrap()
            .filter(|file| {
                let name = file.as_ref().unwrap().file_name();
                name.to_str().unwrap().starts_with(DOWNLOAD_PREFIX)
            });
        assert_eq!(partial.count(), 0);
    }

    #[test]
    fn cancelled_search_does_not_use_another_image() {
        let cache = Cache::new();
        record_prepared(&cache.0, &image(ImageSource::Latest)).unwrap();
        let error = resolve(
            &cache.0,
            &ImageRequest::default(),
            Instant::now() + Duration::from_secs(5),
            &AtomicBool::new(true),
            || Err("cancelled".into()),
        )
        .unwrap_err();
        assert!(error.contains("cancelled"), "{error}");
    }

    #[test]
    fn earlier_download_is_used_once_and_checked() {
        let cache = Cache::new();
        let content = b"disk";
        let mut wanted = image(ImageSource::ProjectUrl);
        wanted.sha512 = format!("{:x}", sha2::Sha512::digest(content));
        folder(&cache.0).unwrap();
        let saved = downloaded(&cache.0, &wanted.sha512);
        let destination = cache.0.join("image.qcow2");
        let get = || {
            let deadline = Instant::now() + Duration::from_secs(5);
            // The address does not exist, so a download would fail.
            obtain(
                &cache.0,
                &wanted,
                &destination,
                deadline,
                &AtomicBool::new(false),
            )
        };
        fs::write(&saved, content).unwrap();
        get().unwrap();
        assert_eq!(fs::read(&destination).unwrap(), content);
        assert!(!saved.exists());

        fs::remove_file(&destination).unwrap();
        fs::write(&saved, b"changed").unwrap();
        assert!(get().is_err());
        assert!(!saved.exists() && !destination.exists());
    }

    #[test]
    fn baselines_are_listed_with_their_use() {
        let cache = Cache::new();
        assert_eq!(baselines(&cache.0.join("missing")), Ok(Vec::new()));
        fs::create_dir(cache.0.join("locks")).unwrap();
        fs::create_dir(cache.0.join("images")).unwrap();
        for (name, age) in [("a", 10), ("b", 20)] {
            let key = name.repeat(64);
            let folder = cache.0.join(&key);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("lease"), b"").unwrap();
            fs::write(folder.join("baseline.qcow2"), [1; 9000]).unwrap();
            fs::write(
                folder.join("preparation.json"),
                r#"{"release":"3.25.1-r0"}"#,
            )
            .unwrap();
            fs::File::create(cache.0.join("locks").join(format!("{key}.lock")))
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
        }
        let lease = fs::File::open(cache.0.join("a".repeat(64)).join("lease")).unwrap();
        lease.lock_shared().unwrap();
        let found = baselines(&cache.0).unwrap();
        let summary = found
            .iter()
            .map(|baseline| (baseline.path.ends_with("a".repeat(64)), baseline.in_use))
            .collect::<Vec<_>>();
        assert_eq!(summary, [(false, false), (true, true)]);
        assert_eq!(found[0].version.as_deref(), Some("3.25.1-r0"));
        assert!(found[0].bytes >= 9000);
    }
}
