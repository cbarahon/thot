//! Run-scoped snapshots of provider inputs with content deduplication and leases.
use crate::{
    DeliveryAgent, DeliveryError, DeliveryInfo, DeliveryLimits, InputManifest, ManifestEntry,
    RetrievedDelivery,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};
use thiserror::Error;
use thot_core::test_binding::InputKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocatorScheme {
    File,
    GdriveId,
    ProviderName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceRef {
    pub scheme: LocatorScheme,
    pub selector: String,
}

#[derive(Debug, Clone, Copy)]
pub struct SourceConfig {
    pub default_scheme: LocatorScheme,
    pub allow_gdrive: bool,
}

#[derive(Debug, Error)]
pub enum IntakeError {
    #[error("resource locator: {0}")]
    Locator(String),
    #[error("input acquisition failed: {0}")]
    Acquire(String),
    #[error("input integrity check failed: {0}")]
    Integrity(String),
    #[error("input pool I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("input pool lock is poisoned")]
    Poisoned,
}

/// Parse a file locator without interpreting it as an arbitrary host path.
/// Bare names use the configured source for legacy local/Drive projects.
pub fn resolve_locator(
    raw: &str,
    kind: InputKind,
    sources: SourceConfig,
) -> Result<ResourceRef, IntakeError> {
    if !matches!(kind, InputKind::File | InputKind::Directory) {
        return Err(IntakeError::Locator(format!(
            "file locator cannot be used for {kind:?}"
        )));
    }
    let (scheme, selector) = if let Some(value) = raw.strip_prefix("file:") {
        (LocatorScheme::File, value)
    } else if let Some(value) = raw.strip_prefix("gdrive:") {
        if !sources.allow_gdrive {
            return Err(IntakeError::Locator(
                "Google Drive is not enabled for this source".into(),
            ));
        }
        (LocatorScheme::GdriveId, value)
    } else if raw.contains("://") || raw.starts_with('/') || raw.starts_with('~') {
        return Err(IntakeError::Locator(
            "absolute paths and URL locators are not accepted as file resources".into(),
        ));
    } else {
        (sources.default_scheme, raw)
    };
    let valid = match scheme {
        LocatorScheme::File | LocatorScheme::ProviderName => {
            !selector.is_empty()
                && selector != "."
                && selector != ".."
                && !selector.contains('/')
                && !selector.contains('\\')
                && !selector.chars().any(char::is_control)
        }
        LocatorScheme::GdriveId => {
            !selector.is_empty()
                && selector
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        }
    };
    if !valid {
        return Err(IntakeError::Locator(
            "unsafe or empty resource selector".into(),
        ));
    }
    Ok(ResourceRef {
        scheme,
        selector: selector.to_owned(),
    })
}

struct PoolState {
    root: PathBuf,
    limits: DeliveryLimits,
    sources: HashMap<String, Weak<LeaseInner>>,
    objects: HashMap<String, Weak<LeaseInner>>,
}

impl Drop for PoolState {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub struct ArtifactPool {
    state: Arc<Mutex<PoolState>>,
}

impl ArtifactPool {
    /// Create a private, unique directory owned by this run. `root` must not exist.
    pub fn new(root: impl Into<PathBuf>, limits: DeliveryLimits) -> Result<Self, IntakeError> {
        let root = root.into();
        if let Some(parent) = root.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::create_dir(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self {
            state: Arc::new(Mutex::new(PoolState {
                root,
                limits,
                sources: HashMap::new(),
                objects: HashMap::new(),
            })),
        })
    }

    /// Acquire a pinned snapshot. Repeated acquisition of the same inventory
    /// revision shares the lease; identical bytes from different locators dedupe.
    pub fn acquire(
        &self,
        agent: &mut dyn DeliveryAgent,
        resource: &ResourceRef,
        expected: &DeliveryInfo,
    ) -> Result<InputLease, IntakeError> {
        let source_key = source_key(resource, expected);
        {
            let state = self.state.lock().map_err(|_| IntakeError::Poisoned)?;
            if let Some(lease) = state.sources.get(&source_key).and_then(Weak::upgrade) {
                return Ok(InputLease {
                    inner: lease,
                    info: expected.clone(),
                });
            }
        }
        let root = {
            let state = self.state.lock().map_err(|_| IntakeError::Poisoned)?;
            state.root.clone()
        };
        let stage_dir = root.join("staging").join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&stage_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&stage_dir, fs::Permissions::from_mode(0o700))?;
        }
        let destination = stage_dir.join("input");
        let retrieved = match resource.scheme {
            LocatorScheme::File | LocatorScheme::ProviderName => {
                agent.get_for_execution(&resource.selector, &destination)
            }
            LocatorScheme::GdriveId => {
                agent.get_by_id_for_execution(&resource.selector, &destination)
            }
        }
        .map_err(|error| {
            let _ = fs::remove_dir_all(&stage_dir);
            IntakeError::Acquire(redact_provider_error(error))
        })?;
        let acquired =
            match self.verify_and_adopt(agent, retrieved, expected, &source_key, &stage_dir) {
                Ok(value) => value,
                Err(error) => {
                    let _ = fs::remove_dir_all(&stage_dir);
                    return Err(error);
                }
            };
        Ok(acquired)
    }

    fn verify_and_adopt(
        &self,
        agent: &mut dyn DeliveryAgent,
        retrieved: RetrievedDelivery,
        expected: &DeliveryInfo,
        source_key: &str,
        stage_dir: &Path,
    ) -> Result<InputLease, IntakeError> {
        if &retrieved.info != expected {
            let _ = agent.release(&retrieved);
            return Err(IntakeError::Integrity(
                "provider metadata or revision changed after inventory".into(),
            ));
        }
        let stage_root = match stage_dir.canonicalize() {
            Ok(path) => path,
            Err(error) => {
                let _ = agent.release(&retrieved);
                return Err(error.into());
            }
        };
        let acquired_path = match retrieved.path.canonicalize() {
            Ok(path) => path,
            Err(error) => {
                let _ = agent.release(&retrieved);
                return Err(error.into());
            }
        };
        if !acquired_path.starts_with(&stage_root) {
            let _ = agent.release(&retrieved);
            return Err(IntakeError::Integrity(
                "delivery agent returned a path outside its private staging directory".into(),
            ));
        }
        let limits = match self.state.lock() {
            Ok(state) => state.limits.clone(),
            Err(_) => {
                let _ = agent.release(&retrieved);
                return Err(IntakeError::Poisoned);
            }
        };
        if retrieved.info.size_bytes > limits.max_bytes {
            let _ = agent.release(&retrieved);
            return Err(IntakeError::Integrity(
                "input exceeds configured byte limit".into(),
            ));
        }
        let actual_bytes = match super::tree_size_and_modified(
            &retrieved.path,
            super::max_tree_entries(limits.max_files),
        ) {
            Ok((bytes, _)) => bytes,
            Err(error) => {
                let _ = agent.release(&retrieved);
                return Err(IntakeError::Integrity(error.to_string()));
            }
        };
        let actual_files = match super::tree_file_count(&retrieved.path, limits.max_files) {
            Ok(files) => files,
            Err(error) => {
                let _ = agent.release(&retrieved);
                return Err(IntakeError::Integrity(error.to_string()));
            }
        };
        if actual_bytes != retrieved.info.size_bytes
            || actual_bytes > limits.max_bytes
            || actual_files > limits.max_files
        {
            let _ = agent.release(&retrieved);
            return Err(IntakeError::Integrity(
                "acquired content does not match inventory size or configured limits".into(),
            ));
        }
        let manifest = if acquired_path.is_dir() {
            match super::build_input_manifest(&acquired_path, &limits) {
                Ok(manifest) => manifest,
                Err(error) => {
                    let _ = agent.release(&retrieved);
                    return Err(IntakeError::Integrity(error.to_string()));
                }
            }
        } else {
            InputManifest {
                version: 1,
                sha256: retrieved.sha256.to_ascii_lowercase(),
                size_bytes: retrieved.info.size_bytes,
                file_count: 1,
                entries: vec![ManifestEntry {
                    path: retrieved.info.name.clone(),
                    kind: "file".into(),
                    size_bytes: retrieved.info.size_bytes,
                    sha256: Some(retrieved.sha256.to_ascii_lowercase()),
                }],
            }
        };
        if manifest.sha256 != retrieved.sha256.to_ascii_lowercase() {
            let _ = agent.release(&retrieved);
            return Err(IntakeError::Integrity(
                "acquired bytes do not match the provider digest".into(),
            ));
        }
        let digest = retrieved.sha256.to_ascii_lowercase();
        if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            let _ = agent.release(&retrieved);
            return Err(IntakeError::Integrity(
                "provider returned an invalid SHA-256 digest".into(),
            ));
        }
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(_) => {
                let _ = agent.release(&retrieved);
                return Err(IntakeError::Poisoned);
            }
        };
        if let Some(existing) = state.objects.get(&digest).and_then(Weak::upgrade) {
            state
                .sources
                .insert(source_key.to_owned(), Arc::downgrade(&existing));
            drop(state);
            agent
                .release(&retrieved)
                .map_err(|error| IntakeError::Acquire(redact_provider_error(error)))?;
            let _ = fs::remove_dir_all(stage_dir);
            return Ok(InputLease {
                inner: existing,
                info: retrieved.info,
            });
        }
        let object_path = state.root.join("objects").join(&digest);
        if let Err(error) =
            fs::create_dir_all(object_path.parent().expect("object path has parent"))
        {
            let _ = agent.release(&retrieved);
            return Err(error.into());
        }
        if let Err(error) = fs::rename(&acquired_path, &object_path) {
            let _ = agent.release(&retrieved);
            return Err(error.into());
        }
        if let Err(error) = make_read_only(&object_path) {
            let _ = make_writable(&object_path);
            if object_path.is_dir() {
                let _ = fs::remove_dir_all(&object_path);
            } else {
                let _ = fs::remove_file(&object_path);
            }
            let _ = agent.release(&retrieved);
            return Err(error);
        }
        // Release removes only the delivery agent's stage path. It is now absent;
        // ownership of the moved object is transferred to the pool.
        if let Err(error) = agent.release(&retrieved) {
            let _ = make_writable(&object_path);
            if object_path.is_dir() {
                let _ = fs::remove_dir_all(&object_path);
            } else {
                let _ = fs::remove_file(&object_path);
            }
            return Err(IntakeError::Acquire(redact_provider_error(error)));
        }
        let _ = fs::remove_dir_all(stage_dir);
        let pool = Arc::clone(&self.state);
        let inner = Arc::new(LeaseInner {
            path: object_path,
            sha256: digest.clone(),
            manifest,
            state: pool,
            digest: digest.clone(),
            source_key: source_key.to_owned(),
        });
        state
            .sources
            .insert(source_key.to_owned(), Arc::downgrade(&inner));
        state.objects.insert(digest, Arc::downgrade(&inner));
        Ok(InputLease {
            inner,
            info: retrieved.info,
        })
    }

    /// Release one consumer's lease and report a failure if its final object
    /// could not be removed from pool storage.
    pub fn release(&self, lease: InputLease) -> Result<(), IntakeError> {
        let is_last = Arc::strong_count(&lease.inner) == 1;
        let path = lease.inner.path.clone();
        drop(lease);
        if is_last && path.exists() {
            return Err(IntakeError::Acquire(
                "could not remove an unreferenced immutable input".into(),
            ));
        }
        Ok(())
    }
}

struct LeaseInner {
    path: PathBuf,
    sha256: String,
    manifest: InputManifest,
    state: Arc<Mutex<PoolState>>,
    digest: String,
    source_key: String,
}

impl Drop for LeaseInner {
    fn drop(&mut self) {
        let _ = make_writable(&self.path);
        if self.path.is_dir() {
            let _ = fs::remove_dir_all(&self.path);
        } else {
            let _ = fs::remove_file(&self.path);
        }
        if let Ok(mut state) = self.state.lock() {
            state.objects.remove(&self.digest);
            state.sources.remove(&self.source_key);
        }
    }
}

#[derive(Clone)]
pub struct InputLease {
    inner: Arc<LeaseInner>,
    info: DeliveryInfo,
}

impl InputLease {
    pub fn path(&self) -> &Path {
        &self.inner.path
    }
    pub fn sha256(&self) -> &str {
        &self.inner.sha256
    }
    pub fn info(&self) -> &DeliveryInfo {
        &self.info
    }
    pub fn manifest(&self) -> &InputManifest {
        &self.inner.manifest
    }
    /// Release this consumer's reference. Shared consumers keep the object until
    /// their final lease is dropped.
    pub fn release(self) {
        drop(self);
    }
}

fn source_key(resource: &ResourceRef, info: &DeliveryInfo) -> String {
    let key = if let (Some(id), Some(revision)) = (&info.provider_id, &info.revision) {
        format!("{}:{id}:{revision}", scheme_name(resource.scheme))
    } else {
        format!(
            "{}:{}:{}:{}:{}",
            scheme_name(resource.scheme),
            resource.selector,
            info.size_bytes,
            info.modified_at.as_deref().unwrap_or(""),
            info.created_at.as_deref().unwrap_or("")
        )
    };
    format!("{:x}", Sha256::digest(key.as_bytes()))
}

fn scheme_name(scheme: LocatorScheme) -> &'static str {
    match scheme {
        LocatorScheme::File => "file",
        LocatorScheme::GdriveId => "gdrive-id",
        LocatorScheme::ProviderName => "provider-name",
    }
}

fn redact_provider_error(error: DeliveryError) -> String {
    match error {
        DeliveryError::Authorization(_) => "provider authorization failed".into(),
        DeliveryError::Remote(_) => "remote provider request failed".into(),
        DeliveryError::Source(message) => message,
        DeliveryError::Configuration(message) => message,
        DeliveryError::Io(_) => "provider I/O failed".into(),
    }
}

fn make_read_only(path: &Path) -> Result<(), IntakeError> {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(IntakeError::Integrity("symlink in acquired input".into()));
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            make_read_only(&entry?.path())?;
        }
        #[cfg(unix)]
        fs::set_permissions(path, fs::Permissions::from_mode(0o500))?;
    } else if metadata.is_file() {
        #[cfg(unix)]
        fs::set_permissions(path, fs::Permissions::from_mode(0o400))?;
    } else {
        return Err(IntakeError::Integrity(
            "special file in acquired input".into(),
        ));
    }
    Ok(())
}

fn make_writable(path: &Path) -> Result<(), std::io::Error> {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    if !path.exists() {
        return Ok(());
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        #[cfg(unix)]
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(path)? {
            make_writable(&entry?.path())?;
        }
    } else if metadata.is_file() {
        #[cfg(unix)]
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Scheme defaults preserve existing local-folder and Drive-name projects.
pub fn source_config(default_scheme: LocatorScheme) -> SourceConfig {
    SourceConfig {
        default_scheme,
        allow_gdrive: true,
    }
}

/// Return an existing selector in a manifest-like form for safe plan output.
pub fn locator_display(reference: &ResourceRef) -> String {
    match reference.scheme {
        LocatorScheme::File => format!("file:{}", reference.selector),
        LocatorScheme::GdriveId => format!("gdrive:{}", reference.selector),
        LocatorScheme::ProviderName => "provider-name:[redacted]".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LocalFilesystemAgent;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn resolves_explicit_and_legacy_locators_without_accepting_paths() {
        let local = source_config(LocatorScheme::File);
        assert_eq!(
            resolve_locator("submission.ova", InputKind::File, local)
                .unwrap()
                .scheme,
            LocatorScheme::File
        );
        assert_eq!(
            resolve_locator("gdrive:abc_123", InputKind::File, local)
                .unwrap()
                .scheme,
            LocatorScheme::GdriveId
        );
        assert!(resolve_locator("/etc/passwd", InputKind::File, local).is_err());
        assert!(resolve_locator("../secret", InputKind::File, local).is_err());
        assert!(resolve_locator("https://example.test/a", InputKind::File, local).is_err());
        assert_eq!(
            resolve_locator(
                "student.ova",
                InputKind::File,
                source_config(LocatorScheme::ProviderName)
            )
            .unwrap()
            .scheme,
            LocatorScheme::ProviderName
        );
        assert!(resolve_locator("https://example.test", InputKind::Url, local).is_err());
    }

    #[test]
    fn local_lease_is_immutable_shared_and_released_after_last_consumer() {
        let root = std::env::temp_dir().join(format!("thot-pool-test-{}", uuid::Uuid::new_v4()));
        let source_root = root.join("source");
        let pool_root = root.join("pool");
        fs::create_dir_all(&source_root).unwrap();
        let source_file = source_root.join("submission.ova");
        fs::write(&source_file, b"original bytes").unwrap();
        let limits = DeliveryLimits {
            max_bytes: 4096,
            max_files: 16,
        };
        let mut agent = LocalFilesystemAgent::with_limits(&root, "source", &limits).unwrap();
        let expected = agent.list().unwrap().remove(0);
        let pool = ArtifactPool::new(&pool_root, limits).unwrap();
        let resource = resolve_locator(
            "submission.ova",
            InputKind::File,
            source_config(LocatorScheme::File),
        )
        .unwrap();
        let first = pool.acquire(&mut agent, &resource, &expected).unwrap();
        assert_eq!(fs::read(first.path()).unwrap(), b"original bytes");
        assert_eq!(
            fs::metadata(first.path()).unwrap().permissions().mode() & 0o222,
            0
        );

        fs::write(&source_file, b"changed after intake").unwrap();
        assert_eq!(fs::read(first.path()).unwrap(), b"original bytes");
        let second = pool.acquire(&mut agent, &resource, &expected).unwrap();
        assert_eq!(first.path(), second.path());
        let frozen_path = first.path().to_path_buf();
        drop(first);
        assert!(frozen_path.exists());
        drop(second);
        assert!(!frozen_path.exists());
        drop(pool);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn content_identical_locators_share_one_pool_object() {
        let root = std::env::temp_dir().join(format!("thot-pool-dedupe-{}", uuid::Uuid::new_v4()));
        let source_root = root.join("source");
        fs::create_dir_all(&source_root).unwrap();
        fs::write(source_root.join("one"), b"same").unwrap();
        fs::write(source_root.join("two"), b"same").unwrap();
        let limits = DeliveryLimits {
            max_bytes: 4096,
            max_files: 16,
        };
        let mut agent = LocalFilesystemAgent::with_limits(&root, "source", &limits).unwrap();
        let files = agent.list().unwrap();
        let pool = ArtifactPool::new(root.join("pool"), limits).unwrap();
        let config = source_config(LocatorScheme::File);
        let one = pool
            .acquire(
                &mut agent,
                &resolve_locator("one", InputKind::File, config).unwrap(),
                &files[0],
            )
            .unwrap();
        let two = pool
            .acquire(
                &mut agent,
                &resolve_locator("two", InputKind::File, config).unwrap(),
                &files[1],
            )
            .unwrap();
        assert_eq!(one.path(), two.path());
        assert_eq!(one.info(), &files[0]);
        assert_eq!(two.info(), &files[1]);
        drop((one, two, pool));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn directory_manifest_digest_is_repeatable_and_empty_directories_are_included() {
        let root = std::env::temp_dir().join(format!("thot-pool-tree-{}", uuid::Uuid::new_v4()));
        let source_root = root.join("source");
        let submission = source_root.join("submission");
        fs::create_dir_all(submission.join("empty")).unwrap();
        fs::create_dir_all(submission.join("nested")).unwrap();
        fs::write(submission.join("nested/data"), b"tree content").unwrap();
        let limits = DeliveryLimits {
            max_bytes: 4096,
            max_files: 16,
        };
        let mut agent = LocalFilesystemAgent::with_limits(&root, "source", &limits).unwrap();
        let expected = agent.list().unwrap().remove(0);
        let pool = ArtifactPool::new(root.join("pool"), limits).unwrap();
        let input = resolve_locator(
            "submission",
            InputKind::Directory,
            source_config(LocatorScheme::File),
        )
        .unwrap();
        assert!(expected.mime_type.as_deref() == Some("inode/directory"));
        let manifest_digest = crate::digest_tree(&submission).unwrap();
        let lease = pool.acquire(&mut agent, &input, &expected).unwrap();
        assert_eq!(lease.sha256(), manifest_digest);
        assert!(
            lease
                .manifest()
                .entries
                .iter()
                .any(|entry| entry.path == "empty" && entry.kind == "directory")
        );
        assert!(
            lease
                .manifest()
                .entries
                .iter()
                .any(|entry| entry.path == "nested/data" && entry.sha256.is_some())
        );
        assert_eq!(crate::digest_tree(lease.path()).unwrap(), manifest_digest);
        drop(lease);
        drop(pool);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_a_local_source_that_changed_after_inventory() {
        let root = std::env::temp_dir().join(format!("thot-pool-change-{}", uuid::Uuid::new_v4()));
        let source_root = root.join("source");
        fs::create_dir_all(&source_root).unwrap();
        fs::write(source_root.join("input"), b"before").unwrap();
        let limits = DeliveryLimits {
            max_bytes: 4096,
            max_files: 16,
        };
        let mut agent = LocalFilesystemAgent::with_limits(&root, "source", &limits).unwrap();
        let expected = agent.list().unwrap().remove(0);
        fs::write(source_root.join("input"), b"changed content").unwrap();
        let pool = ArtifactPool::new(root.join("pool"), limits).unwrap();
        let locator =
            resolve_locator("input", InputKind::File, source_config(LocatorScheme::File)).unwrap();
        let error = match pool.acquire(&mut agent, &locator, &expected) {
            Ok(_) => panic!("a changed source revision must not be acquired"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("changed after inventory")
                || error.to_string().contains("changed while")
        );
        assert_eq!(
            fs::read(source_root.join("input")).unwrap(),
            b"changed content"
        );
        drop(pool);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lease_keeps_pool_storage_alive_after_pool_handle_is_dropped() {
        let root =
            std::env::temp_dir().join(format!("thot-pool-lifetime-{}", uuid::Uuid::new_v4()));
        let source_root = root.join("source");
        fs::create_dir_all(&source_root).unwrap();
        fs::write(source_root.join("input"), b"kept while leased").unwrap();
        let limits = DeliveryLimits {
            max_bytes: 4096,
            max_files: 16,
        };
        let mut agent = LocalFilesystemAgent::with_limits(&root, "source", &limits).unwrap();
        let expected = agent.list().unwrap().remove(0);
        let pool_root = root.join("pool");
        let pool = ArtifactPool::new(&pool_root, limits).unwrap();
        let locator =
            resolve_locator("input", InputKind::File, source_config(LocatorScheme::File)).unwrap();
        let lease = pool.acquire(&mut agent, &locator, &expected).unwrap();
        let object_path = lease.path().to_path_buf();
        drop(pool);
        assert_eq!(fs::read(&object_path).unwrap(), b"kept while leased");
        drop(lease);
        assert!(!pool_root.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
