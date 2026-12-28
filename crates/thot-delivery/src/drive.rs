//! Purpose: Authenticate to Google Drive and acquire assigned files into private Thot staging.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

use crate::{Stop, Stoppable, Stopped};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::blocking::{Client, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::TcpListener,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, sync_channel},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;

const READONLY_SCOPE: &str = "https://www.googleapis.com/auth/drive.readonly";
const MAX_ERROR_BYTES: usize = 4096;

/// Validated direct Drive folder identity used by a frozen source definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveFolder {
    /// Opaque provider folder ID extracted from an HTTPS Drive folder URL.
    pub id: String,
    /// Canonical URL retained in the frozen source identity.
    pub url: String,
}

/// A file assignment made by ID, optionally constrained by its displayed name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignedDriveFile {
    /// Opaque Google Drive file ID from the group instance.
    pub id: String,
    /// Expected display name, when supplied by the instructor.
    pub name: Option<String>,
}

/// Direct child file metadata returned by the Drive API.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeliveryInfo {
    /// Provider file name.
    pub name: String,
    /// Provider reported uncompressed file size.
    pub size_bytes: u64,
    /// Provider creation timestamp, if available.
    pub created_at: Option<String>,
    /// Provider modification timestamp, if available.
    pub modified_at: Option<String>,
    /// Opaque Google Drive file ID.
    pub provider_id: String,
    /// Stable revision identity, when returned.
    pub revision: Option<String>,
    /// MIME type reported by the provider.
    pub mime_type: String,
    /// Provider checksum and algorithm, when available.
    pub source_checksum: Option<String>,
}

/// Verified local receipt for one downloaded Drive file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Receipt {
    /// Provider identity and metadata frozen at acquisition.
    pub info: DeliveryInfo,
    /// Number of downloaded bytes.
    pub bytes: u64,
    /// SHA-256 of the exact staged bytes.
    pub sha256: String,
    /// Private run-scoped path published after verification.
    pub path: PathBuf,
}

/// Classified failure from Drive authorization, metadata, or file acquisition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// An assigned ID is absent from the authorized folder.
    Missing,
    /// The provider object is not an ordinary file or conflicts with the assignment.
    InvalidInput,
    /// Consent or account access is unavailable.
    Authorization,
    /// Drive returned an operational response or transport failure.
    Operational,
    /// Local staging failed or violated its limits.
    Staging,
    /// The request exceeded its deadline.
    TimedOut,
    /// The run was cancelled during the request.
    Cancelled,
}

/// Failure details without OAuth tokens or request headers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failure {
    /// Stable classification for assessment and reporting.
    pub kind: FailureKind,
    /// Redacted diagnostic suitable for the run record.
    pub reason: String,
    /// The same request can work later, for example after a lost connection.
    #[serde(default)]
    transient: bool,
}

impl Failure {
    /// Tell whether trying again can help.
    pub fn retryable(&self) -> bool {
        self.transient
    }
}

impl From<Stopped> for Failure {
    fn from(stopped: Stopped) -> Self {
        let kind = match stopped {
            Stopped::Cancelled => FailureKind::Cancelled,
            Stopped::TimedOut => FailureKind::TimedOut,
        };
        failure(kind, stopped.to_string())
    }
}

/// How often a download looks at its cancellation signal while it waits for Google.
const STOP_CHECK: Duration = Duration::from_millis(50);

/// Wait for a value from the thread that talks to Google, or until the download has to stop.
///
/// # Parameters
/// - `stop`: time limit and cancellation signal.
/// - `values`: channel filled by that thread.
fn wait<T>(stop: &Stop, values: &Receiver<Result<T, Failure>>) -> Result<Option<T>, Failure> {
    loop {
        stop.check()?;
        match values.recv_timeout(STOP_CHECK) {
            Ok(value) => return value.map(Some),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
        }
    }
}

/// Do a blocking request in its own thread, so that cancelling does not wait for it.
///
/// A request that is abandoned ends by itself at its own time limit and changes nothing.
///
/// # Parameters
/// - `stop`: time limit and cancellation signal.
/// - `request`: blocking work.
fn interruptible<T: Send + 'static>(
    stop: &Stop,
    request: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    let (sender, receiver) = sync_channel(1);
    std::thread::spawn(move || {
        let _ = sender.send(request());
    });
    wait(stop, &receiver)?.ok_or_else(|| {
        failure(
            FailureKind::Operational,
            "the Google Drive request ended without an answer",
        )
    })
}

/// Classify a request that got no usable answer from Google.
///
/// # Parameters
/// - `error`: failure of the HTTP client.
fn lost(error: impl std::fmt::Display) -> Failure {
    Failure {
        transient: true,
        ..failure(FailureKind::Operational, error.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Credentials {
    client_id: String,
    #[serde(default)]
    client_secret: String,
    access_token: String,
    refresh_token: Option<String>,
    expires_at: u64,
}

/// Host-side authorization state. Access tokens are never serialized into run data.
#[derive(Clone)]
pub struct HostAuth {
    credentials: Credentials,
    client: Client,
    token_path: PathBuf,
    interactive: bool,
    drive_base: Url,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
    #[serde(default)]
    refresh_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FilePage {
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
    #[serde(default)]
    files: Vec<DriveFile>,
}

#[derive(Debug, Clone, Deserialize)]
struct DriveFile {
    id: String,
    name: String,
    size: Option<String>,
    #[serde(rename = "createdTime")]
    created_time: Option<String>,
    #[serde(rename = "modifiedTime")]
    modified_time: Option<String>,
    #[serde(rename = "mimeType")]
    mime_type: String,
    #[serde(default)]
    parents: Vec<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(rename = "headRevisionId", default)]
    head_revision_id: Option<String>,
    #[serde(rename = "md5Checksum", default)]
    md5_checksum: Option<String>,
}

impl DriveFile {
    /// Convert provider metadata to the stable Thot delivery record.
    ///
    /// # Parameters
    /// - `self`: provider metadata for an ordinary file.
    fn info(&self) -> Result<DeliveryInfo, Failure> {
        let size_bytes = self
            .size
            .as_deref()
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| {
                failure(
                    FailureKind::Operational,
                    "Google Drive omitted or returned an invalid file size",
                )
            })?;
        Ok(DeliveryInfo {
            name: self.name.clone(),
            size_bytes,
            created_at: self.created_time.clone(),
            modified_at: self.modified_time.clone(),
            provider_id: self.id.clone(),
            revision: self
                .head_revision_id
                .clone()
                .or_else(|| self.version.clone()),
            mime_type: self.mime_type.clone(),
            source_checksum: self
                .md5_checksum
                .as_ref()
                .map(|checksum| format!("md5:{checksum}")),
        })
    }
}

/// Parse and validate the supported Google Drive folder URL form without network access.
///
/// # Parameters
/// - `value`: HTTPS URL copied from the Drive folder.
pub fn parse_folder_url(value: &str) -> Result<DriveFolder, Failure> {
    let url = Url::parse(value)
        .map_err(|_| failure(FailureKind::InvalidInput, "invalid Google Drive folder URL"))?;
    if url.scheme() != "https"
        || url.host_str() != Some("drive.google.com")
        || url.port().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(failure(
            FailureKind::InvalidInput,
            "Google Drive folder URL must use https://drive.google.com",
        ));
    }
    let segments = url
        .path_segments()
        .ok_or_else(|| {
            failure(
                FailureKind::InvalidInput,
                "invalid Google Drive folder path",
            )
        })?
        .collect::<Vec<_>>();
    let id = if segments.len() == 3 && segments[0] == "drive" && segments[1] == "folders" {
        segments[2]
    } else {
        ""
    };
    if id.is_empty()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(failure(
            FailureKind::InvalidInput,
            "Google Drive URL must contain a valid /folders/FOLDER_ID path",
        ));
    }
    Ok(DriveFolder {
        id: id.into(),
        url: format!("https://drive.google.com/drive/folders/{id}"),
    })
}

impl HostAuth {
    /// Load the professor's private OAuth cache and create a bounded HTTPS client.
    ///
    /// # Parameters
    /// - `self`: not applicable; this associated constructor takes no parameters.
    pub fn load(interactive: bool) -> Result<Self, Failure> {
        let token_path = token_path()?;
        let client_id = std::env::var("THOT_GDRIVE_CLIENT_ID").unwrap_or_default();
        let client_secret = std::env::var("THOT_GDRIVE_CLIENT_SECRET").unwrap_or_default();
        let credentials = match open_token(&token_path)? {
            Some(mut file) => {
                let metadata = file.metadata().map_err(io_failure)?;
                let owner = std::env::var("SUDO_UID")
                    .ok()
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or_else(|| unsafe { libc::geteuid() });
                if metadata.uid() != owner || metadata.mode() & 0o077 != 0 || !metadata.is_file() {
                    return Err(failure(
                        FailureKind::Authorization,
                        "Drive token cache must be a regular file owned by the professor with mode 0600",
                    ));
                }
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).map_err(io_failure)?;
                let mut stored: Credentials = serde_json::from_slice(&bytes).map_err(|_| {
                    failure(
                        FailureKind::Authorization,
                        "Drive token cache is invalid; remove it and authorize again",
                    )
                })?;
                if !client_id.is_empty() && stored.client_id != client_id {
                    return Err(failure(
                        FailureKind::Authorization,
                        "Drive token cache belongs to another OAuth client; remove it and authorize again",
                    ));
                }
                if !client_id.is_empty() {
                    stored.client_id = client_id;
                }
                if !client_secret.is_empty() {
                    stored.client_secret = client_secret;
                }
                stored
            }
            None => Credentials {
                client_id,
                client_secret,
                access_token: String::new(),
                refresh_token: None,
                expires_at: 0,
            },
        };
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            .user_agent(concat!("thot/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| failure(FailureKind::Operational, error.to_string()))?;
        Ok(Self {
            credentials,
            client,
            token_path,
            interactive,
            drive_base: Url::parse("https://www.googleapis.com/drive/v3/")
                .expect("fixed Drive API URL"),
        })
    }

    /// Refresh or obtain consent now so an unattended engine starts with usable host credentials.
    ///
    /// # Parameters
    /// - `self`: host authorization state configured for interactive or unattended use.
    pub fn ensure_authorized(&mut self) -> Result<(), Failure> {
        self.access_token().map(|_| ())
    }

    /// Return a usable access token, refreshing or obtaining professor consent when needed.
    ///
    /// # Parameters
    /// - `self`: host authorization state and private token cache.
    fn access_token(&mut self) -> Result<String, Failure> {
        if self.credentials.expires_at > epoch().saturating_add(60)
            && !self.credentials.access_token.is_empty()
        {
            return Ok(self.credentials.access_token.clone());
        }
        if self.credentials.client_id.is_empty() || self.credentials.client_secret.is_empty() {
            return Err(failure(
                FailureKind::Authorization,
                "configure THOT_GDRIVE_CLIENT_ID and THOT_GDRIVE_CLIENT_SECRET for an installed Google Desktop OAuth client",
            ));
        }
        if let Some(refresh) = self.credentials.refresh_token.clone() {
            let response = self
                .client
                .post("https://oauth2.googleapis.com/token")
                .form(&[
                    ("client_id", self.credentials.client_id.as_str()),
                    ("client_secret", self.credentials.client_secret.as_str()),
                    ("refresh_token", refresh.as_str()),
                    ("grant_type", "refresh_token"),
                ])
                .send()
                .map_err(lost)?;
            if temporary(response.status().as_u16()) {
                return Err(checked_response(response).expect_err("unsuccessful response"));
            }
            if response.status().is_success() {
                let token: TokenResponse = response.json().map_err(|_| {
                    failure(
                        FailureKind::Authorization,
                        "Google returned an invalid token refresh response",
                    )
                })?;
                self.credentials.access_token = token.access_token;
                self.credentials.expires_at = epoch().saturating_add(token.expires_in);
                self.save()?;
                return Ok(self.credentials.access_token.clone());
            }
        }
        if !self.interactive {
            return Err(failure(
                FailureKind::Authorization,
                "Drive authorization expired; run `thot deliveries list` as the professor to reauthorize, then retry the assessment",
            ));
        }
        if unsafe { libc::geteuid() } == 0 && std::env::var_os("SUDO_USER").is_some() {
            return Err(failure(
                FailureKind::Authorization,
                "authorize Drive as the professor without sudo first; retry the assessment after consent",
            ));
        }
        self.credentials = authorize(
            &self.client,
            &self.credentials.client_id,
            &self.credentials.client_secret,
        )?;
        self.save()?;
        Ok(self.credentials.access_token.clone())
    }

    /// Save refreshed or newly authorized credentials atomically with private permissions.
    ///
    /// # Parameters
    /// - `self`: authorization state whose tokens are stored outside project/run data.
    fn save(&self) -> Result<(), Failure> {
        let parent = self
            .token_path
            .parent()
            .ok_or_else(|| failure(FailureKind::Authorization, "Drive token path has no parent"))?;
        fs::create_dir_all(parent).map_err(io_failure)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(io_failure)?;
        let temp = self
            .token_path
            .with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)
            .map_err(io_failure)?;
        let result = (|| {
            file.write_all(
                &serde_json::to_vec(&self.credentials)
                    .map_err(|error| failure(FailureKind::Authorization, error.to_string()))?,
            )
            .map_err(io_failure)?;
            file.sync_all().map_err(io_failure)?;
            fs::rename(&temp, &self.token_path).map_err(io_failure)?;
            File::open(parent)
                .and_then(|directory| directory.sync_all())
                .map_err(io_failure)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

/// List direct ordinary files in the configured Drive folder, following API pagination.
///
/// # Parameters
/// - `folder`: validated folder identity.
/// - `auth`: host credentials, refreshed before requests when required.
pub fn list(folder: &DriveFolder, auth: &mut HostAuth) -> Result<Vec<DeliveryInfo>, Failure> {
    list_files(folder, auth, None)?
        .into_iter()
        .filter(|file| ordinary_file(&file.mime_type))
        .map(|file| file.info())
        .collect()
}

/// Fetch every direct child object so downloads can reject non-file assignments accurately.
///
/// # Parameters
/// - `folder`: validated Drive folder identity.
/// - `auth`: refreshed host-side authorization state.
/// - `stop`: time limit and cancellation signal, when there is one.
fn list_files(
    folder: &DriveFolder,
    auth: &mut HostAuth,
    stop: Option<&Stop>,
) -> Result<Vec<DriveFile>, Failure> {
    let token = auth.access_token()?;
    let mut page_token: Option<String> = None;
    let mut files = Vec::new();
    let mut seen_tokens = std::collections::BTreeSet::new();
    loop {
        if let Some(stop) = stop {
            stop.check()?;
        }
        let mut url = auth
            .drive_base
            .join("files")
            .expect("validated Drive API base URL");
        {
            let mut query = url.query_pairs_mut();
            query.append_pair(
                "q",
                &format!("'{}' in parents and trashed = false", folder.id),
            );
            query.append_pair("pageSize", "1000");
            query.append_pair("orderBy", "name");
            query.append_pair("fields", "nextPageToken,files(id,name,size,createdTime,modifiedTime,mimeType,parents,version,headRevisionId,md5Checksum)");
            query.append_pair("includeItemsFromAllDrives", "true");
            query.append_pair("supportsAllDrives", "true");
            if let Some(page) = &page_token {
                query.append_pair("pageToken", page);
            }
        }
        let mut request = auth.client.get(url).bearer_auth(&token);
        if let Some(stop) = stop {
            request = request.timeout(stop.deadline.saturating_duration_since(Instant::now()));
        }
        let response = request.send().map_err(lost)?;
        let response = checked_response(response)?;
        let page: FilePage = response.json().map_err(|_| {
            failure(
                FailureKind::Operational,
                "Google Drive returned invalid file-list metadata",
            )
        })?;
        files.extend(page.files);
        if files.len() > 100_000 {
            return Err(failure(
                FailureKind::Operational,
                "Google Drive folder exceeds the 100000-item inventory limit",
            ));
        }
        page_token = page.next_page_token;
        if page_token
            .as_ref()
            .is_some_and(|token| !seen_tokens.insert(token.clone()))
        {
            return Err(failure(
                FailureKind::Operational,
                "Google Drive repeated a pagination token",
            ));
        }
        if page_token.is_none() {
            break;
        }
    }
    Ok(files)
}

/// Download one assigned direct child into an exclusive temporary file and publish it atomically.
///
/// # Parameters
/// - `folder`: validated source folder against which direct membership is checked.
/// - `assignment`: frozen file ID and optional expected name.
/// - `destination`: run-scoped path published only after verification.
/// - `limits`: frozen intake limits.
/// - `stop`: time limit and cancellation signal.
/// - `auth`: host authorization; credentials never leave this function's host-side client.
pub fn download(
    folder: &DriveFolder,
    assignment: &AssignedDriveFile,
    destination: &Path,
    limits: &thot_core::DeliveryLimits,
    stop: &Stop,
    auth: &mut HostAuth,
) -> Result<Receipt, Failure> {
    let (files, token, authorized) = interruptible(stop, {
        let (folder, mut auth, stop) = (folder.clone(), auth.clone(), stop.clone());
        move || {
            let files = list_files(&folder, &mut auth, Some(&stop))?;
            let token = auth.access_token()?;
            Ok((files, token, auth))
        }
    })?;
    *auth = authorized;
    let file = files
        .into_iter()
        .find(|file| file.id == assignment.id)
        .ok_or_else(|| {
            failure(
                FailureKind::Missing,
                "assigned Drive file is not a direct child of the configured folder",
            )
        })?;
    if !file.parents.iter().any(|parent| parent == &folder.id) {
        return Err(failure(
            FailureKind::InvalidInput,
            "assigned Drive file is not a direct child of the configured folder",
        ));
    }
    if !ordinary_file(&file.mime_type) {
        return Err(failure(
            FailureKind::InvalidInput,
            "assigned Drive object is a folder, shortcut, or native Google document",
        ));
    }
    let metadata = file.info()?;
    if assignment
        .name
        .as_ref()
        .is_some_and(|expected| expected != &metadata.name)
    {
        return Err(failure(
            FailureKind::InvalidInput,
            "assigned Drive file name does not match the provider object",
        ));
    }
    if metadata.size_bytes > limits.max_bytes {
        return Err(failure(
            FailureKind::InvalidInput,
            "Drive file exceeds the configured byte limit",
        ));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| failure(FailureKind::Staging, "staging destination has no parent"))?;
    fs::create_dir_all(parent).map_err(io_failure)?;
    let temporary = parent.join(format!(".partial-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let url = if let Some(revision) = &metadata.revision {
            auth.drive_base
                .join(&format!(
                    "files/{}/revisions/{}?alt=media&supportsAllDrives=true",
                    assignment.id, revision
                ))
                .expect("validated Drive API URL")
                .to_string()
        } else {
            auth.drive_base
                .join(&format!(
                    "files/{}?alt=media&supportsAllDrives=true",
                    assignment.id
                ))
                .expect("validated Drive API URL")
                .to_string()
        };
        let request = auth
            .client
            .get(url)
            .bearer_auth(token)
            .timeout(stop.deadline.saturating_duration_since(Instant::now()));
        let mut response = interruptible(stop, move || {
            checked_response(request.send().map_err(lost)?)
        })?;
        // The thread ends when the content ends, or when nobody receives it any more.
        let (sender, chunks) = sync_channel(4);
        std::thread::spawn(move || {
            loop {
                let mut chunk = vec![0u8; 64 * 1024];
                let part = match response.read(&mut chunk) {
                    Ok(0) => return,
                    Ok(count) => {
                        chunk.truncate(count);
                        Ok(chunk)
                    }
                    Err(error) => Err(lost(error)),
                };
                let failed = part.is_err();
                if sender.send(part).is_err() || failed {
                    return;
                }
            }
        });
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(io_failure)?;
        let mut digest = Sha256::new();
        let mut bytes = 0u64;
        while let Some(chunk) = wait(stop, &chunks)? {
            bytes = bytes.saturating_add(chunk.len() as u64);
            if bytes > limits.max_bytes || bytes > metadata.size_bytes {
                return Err(failure(
                    FailureKind::InvalidInput,
                    "Drive response exceeded its declared or configured size",
                ));
            }
            output.write_all(&chunk).map_err(io_failure)?;
            digest.update(&chunk);
        }
        if bytes != metadata.size_bytes {
            return Err(failure(
                FailureKind::Operational,
                "Drive download size changed during acquisition",
            ));
        }
        let sha256 = format!("{:x}", digest.finalize());
        output
            .set_permissions(fs::Permissions::from_mode(0o400))
            .and_then(|_| output.sync_all())
            .map_err(io_failure)?;
        let mut verify = Sha256::new();
        std::io::copy(
            &mut Stoppable {
                input: File::open(&temporary).map_err(io_failure)?,
                stop,
            },
            &mut verify,
        )
        .map_err(io_failure)?;
        if sha256 != format!("{:x}", verify.finalize()) {
            return Err(failure(
                FailureKind::Staging,
                "staged Drive digest verification failed",
            ));
        }
        fs::hard_link(&temporary, destination).map_err(io_failure)?;
        fs::remove_file(&temporary).map_err(io_failure)?;
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(io_failure)?;
        Ok(Receipt {
            info: metadata,
            bytes,
            sha256,
            path: destination.to_path_buf(),
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// Produce a concise non-secret error for an unsuccessful Google response.
///
/// # Parameters
/// - `response`: HTTP response received from a Google endpoint.
fn checked_response(response: Response) -> Result<Response, Failure> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let response = response;
    let mut body = String::new();
    let _ = response
        .take(MAX_ERROR_BYTES as u64)
        .read_to_string(&mut body);
    let busy = temporary(status.as_u16()) || body.contains("ateLimitExceeded");
    let kind = if busy {
        FailureKind::Operational
    } else if status.as_u16() == 401 || status.as_u16() == 403 {
        FailureKind::Authorization
    } else {
        FailureKind::Operational
    };
    Err(Failure {
        transient: busy,
        ..failure(kind, format!("Google Drive returned {status}: {body}"))
    })
}

/// Tell whether an HTTP status means that Google can answer later.
///
/// Drive also reports too many requests as 403, with a reason in the body.
///
/// # Parameters
/// - `status`: HTTP status code.
fn temporary(status: u16) -> bool {
    status == 429 || status >= 500
}

/// Determine whether Drive metadata describes a downloadable ordinary file.
///
/// # Parameters
/// - `mime_type`: MIME type returned by the Drive API.
fn ordinary_file(mime_type: &str) -> bool {
    mime_type != "application/vnd.google-apps.folder"
        && !mime_type.starts_with("application/vnd.google-apps.")
}

/// Perform installed-app OAuth consent using a loopback callback.
///
/// # Parameters
/// - `client`: bounded Google HTTPS client.
/// - `client_id`: installed Desktop OAuth client ID.
/// - `client_secret`: installed Desktop OAuth client secret from operator configuration.
fn authorize(
    client: &Client,
    client_id: &str,
    client_secret: &str,
) -> Result<Credentials, Failure> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(io_failure)?;
    listener.set_nonblocking(true).map_err(io_failure)?;
    let port = listener.local_addr().map_err(io_failure)?.port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let state = uuid::Uuid::new_v4().to_string();
    let verifier = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url =
        Url::parse("https://accounts.google.com/o/oauth2/v2/auth").expect("fixed OAuth URL");
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("response_type", "code")
        .append_pair("scope", READONLY_SCOPE)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent")
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    eprintln!("Authorize Thot with Drive read-only access: {url}");
    eprintln!(
        "For a remote host, create this SSH tunnel on your browser computer and keep it open: ssh -N -L 127.0.0.1:{port}:127.0.0.1:{port} USER@REMOTE_HOST"
    );
    let _ = Command::new("xdg-open")
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let expires = Instant::now() + Duration::from_secs(300);
    let (mut stream, _) = loop {
        match listener.accept() {
            Ok(value) => break value,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < expires =>
            {
                std::thread::sleep(Duration::from_millis(200))
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Err(failure(
                    FailureKind::Authorization,
                    "timed out waiting for Google browser authorization",
                ));
            }
            Err(error) => return Err(io_failure(error)),
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(io_failure)?;
    let mut request = [0u8; 8192];
    let count = stream.read(&mut request).map_err(io_failure)?;
    let request = String::from_utf8_lossy(&request[..count]);
    let target = request
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| failure(FailureKind::Authorization, "invalid OAuth callback request"))?;
    let callback = Url::parse(&format!("http://127.0.0.1:{port}{target}"))
        .map_err(|_| failure(FailureKind::Authorization, "invalid OAuth callback URL"))?;
    let params = callback
        .query_pairs()
        .collect::<std::collections::HashMap<_, _>>();
    let body = "Google authorization received. You may close this tab.";
    let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
    if params.get("state").map(|value| value.as_ref()) != Some(state.as_str()) {
        return Err(failure(
            FailureKind::Authorization,
            "OAuth state did not match",
        ));
    }
    let code = params.get("code").ok_or_else(|| {
        failure(
            FailureKind::Authorization,
            "Google did not return an authorization code",
        )
    })?;
    let response = client
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("code", code.as_ref()),
            ("grant_type", "authorization_code"),
            ("redirect_uri", redirect.as_str()),
            ("code_verifier", verifier.as_str()),
        ])
        .send()
        .map_err(|error| failure(FailureKind::Authorization, error.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(failure(
            FailureKind::Authorization,
            format!("Google OAuth token endpoint returned {status}"),
        ));
    }
    let token: TokenResponse = response.json().map_err(|_| {
        failure(
            FailureKind::Authorization,
            "Google returned an invalid OAuth token",
        )
    })?;
    Ok(Credentials {
        client_id: client_id.into(),
        client_secret: client_secret.into(),
        access_token: token.access_token,
        refresh_token: token.refresh_token,
        expires_at: epoch().saturating_add(token.expires_in),
    })
}

/// Resolve the private user token-cache path without consulting project files.
///
/// # Parameters
/// This helper takes no parameters; `THOT_GDRIVE_TOKEN_FILE` may override its default.
fn token_path() -> Result<PathBuf, Failure> {
    if let Some(path) = std::env::var_os("THOT_GDRIVE_TOKEN_FILE") {
        return Ok(path.into());
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .ok_or_else(|| {
            failure(
                FailureKind::Authorization,
                "HOME or XDG_CONFIG_HOME is required for private Drive credentials",
            )
        })?;
    Ok(base.join("thot/google-drive-token.json"))
}

/// Open an existing OAuth cache without following symlinks.
///
/// # Parameters
/// - `path`: configured private token-cache path.
fn open_token(path: &Path) -> Result<Option<File>, Failure> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    match options.open(path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_failure(error)),
    }
}

/// Return current Unix seconds for token expiry comparisons.
///
/// # Parameters
/// This helper takes no parameters.
fn epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Convert local I/O errors to a redacted staging failure.
///
/// # Parameters
/// - `error`: operating-system error without request or token context.
fn io_failure(error: std::io::Error) -> Failure {
    match Stopped::in_error(&error) {
        Some(stopped) => stopped.into(),
        None => failure(FailureKind::Staging, error.to_string()),
    }
}

/// Construct a classified Drive error without including credentials.
///
/// # Parameters
/// - `kind`: stable failure category.
/// - `reason`: diagnostic safe to persist with the run.
fn failure(kind: FailureKind, reason: impl AsRef<str>) -> Failure {
    Failure {
        kind,
        reason: reason.as_ref().into(),
        transient: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    fn stop() -> Stop {
        Stop::after(Duration::from_secs(5), Arc::new(AtomicBool::new(false)))
    }

    /// Create a host auth session with a local mock endpoint and an in-memory bearer token.
    ///
    /// # Parameters
    /// - `base`: local HTTP API base used only by these unit tests.
    fn mock_auth(base: Url) -> HostAuth {
        HostAuth {
            credentials: Credentials {
                client_id: "test-client".into(),
                client_secret: String::new(),
                access_token: "test-token".into(),
                refresh_token: None,
                expires_at: epoch() + 3600,
            },
            client: Client::new(),
            token_path: PathBuf::from("/nonexistent/test-token.json"),
            interactive: false,
            drive_base: base,
        }
    }

    /// Serve bounded HTTP fixtures and close each mock connection after its response.
    ///
    /// # Parameters
    /// - `listener`: local TCP listener bound to an ephemeral port.
    /// - `responses`: ordered status/body pairs returned to incoming requests.
    fn serve(listener: TcpListener, responses: Vec<(u16, String)>) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let count = stream.read(&mut buffer).unwrap();
                    if count == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..count]);
                }
                let reason = if status == 200 { "OK" } else { "Forbidden" };
                write!(stream, "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        })
    }

    /// Attempt a mocked Drive download with a declared size and streamed body.
    ///
    /// # Parameters
    /// - `declared_size`: byte count returned by Drive metadata.
    /// - `body`: bytes returned by the mock media endpoint.
    /// - `max_bytes`: configured intake ceiling for the download.
    ///
    /// # Returns
    /// The classified result and temporary parent directory for cleanup assertions.
    fn mocked_download(
        declared_size: usize,
        body: &str,
        max_bytes: u64,
    ) -> (Result<Receipt, Failure>, PathBuf) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let metadata = serde_json::json!({"id":"FILE1","name":"sample.ova","size":declared_size.to_string(),"mimeType":"application/octet-stream","parents":["FOLDER"],"version":"1","headRevisionId":"rev-1"});
        let server = serve(
            listener,
            vec![
                (200, serde_json::json!({"files":[metadata]}).to_string()),
                (200, body.to_owned()),
            ],
        );
        let folder = DriveFolder {
            id: "FOLDER".into(),
            url: "https://drive.google.com/drive/folders/FOLDER".into(),
        };
        let assignment = AssignedDriveFile {
            id: "FILE1".into(),
            name: Some("sample.ova".into()),
        };
        let temporary = std::env::temp_dir().join(format!("thot-drive-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&temporary).unwrap();
        let destination = temporary.join("staged");
        let result = download(
            &folder,
            &assignment,
            &destination,
            &thot_core::DeliveryLimits {
                max_bytes,
                max_files: 1,
            },
            &stop(),
            &mut mock_auth(Url::parse(&format!("http://{address}/drive/v3/")).unwrap()),
        );
        server.join().unwrap();
        (result, temporary)
    }

    /// Accept only canonical HTTPS Drive folder URLs with opaque folder IDs.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn folder_url_parser_accepts_canonical_folder_links() {
        let folder =
            parse_folder_url("https://drive.google.com/drive/folders/Folder_ID-123?usp=sharing")
                .unwrap();
        assert_eq!(folder.id, "Folder_ID-123");
    }

    /// Reject host lookalikes, nested paths and malformed folder IDs offline.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn folder_url_parser_rejects_noncanonical_or_unsafe_urls() {
        for value in [
            "http://drive.google.com/drive/folders/id",
            "https://drive.google.com.attacker.invalid/drive/folders/id",
            "https://drive.google.com/drive/folders/id/extra",
            "https://drive.google.com/drive/folders/../other",
            "https://drive.google.com/open?id=id",
        ] {
            assert!(parse_folder_url(value).is_err(), "accepted {value}");
        }
    }

    /// Follow all Drive list pages and preserve provider IDs and revisions.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn mocked_drive_inventory_follows_pagination() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let metadata = |id: &str| serde_json::json!({"id":id,"name":"same.ova","size":"8","createdTime":"2026-01-01T00:00:00Z","modifiedTime":"2026-01-02T00:00:00Z","mimeType":"application/octet-stream","parents":["FOLDER"],"version":"4","headRevisionId":"rev-4","md5Checksum":"0123456789abcdef0123456789abcdef"});
        let responses = vec![
            (
                200,
                serde_json::json!({"nextPageToken":"page-2","files":[metadata("FILE1")]})
                    .to_string(),
            ),
            (
                200,
                serde_json::json!({"files":[metadata("FILE2")]}).to_string(),
            ),
        ];
        let server = serve(listener, responses);
        let folder = DriveFolder {
            id: "FOLDER".into(),
            url: "https://drive.google.com/drive/folders/FOLDER".into(),
        };
        let files = list(
            &folder,
            &mut mock_auth(Url::parse(&format!("http://{address}/drive/v3/")).unwrap()),
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].provider_id, "FILE1");
        assert_eq!(files[1].revision.as_deref(), Some("rev-4"));
    }

    /// Classify account or folder permission denial without treating it as missing work.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn mocked_drive_access_denial_is_authorization_failure() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = serve(listener, vec![(403, "{\"error\":\"forbidden\"}".into())]);
        let folder = DriveFolder {
            id: "FOLDER".into(),
            url: "https://drive.google.com/drive/folders/FOLDER".into(),
        };
        let error = list(
            &folder,
            &mut mock_auth(Url::parse(&format!("http://{address}/drive/v3/")).unwrap()),
        )
        .unwrap_err();
        server.join().unwrap();
        assert!(matches!(error.kind, FailureKind::Authorization));
    }

    /// Require the assigned name and direct parent before streaming file content.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn mocked_drive_rejects_wrong_folder_and_assigned_name() {
        for (parents, expected_name) in [(vec!["OTHER"], None), (vec!["FOLDER"], Some("wrong.ova"))]
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let file = serde_json::json!({"id":"FILE1","name":"actual.ova","size":"8","mimeType":"application/octet-stream","parents":parents,"version":"1"});
            let server = serve(
                listener,
                vec![(200, serde_json::json!({"files":[file]}).to_string())],
            );
            let folder = DriveFolder {
                id: "FOLDER".into(),
                url: "https://drive.google.com/drive/folders/FOLDER".into(),
            };
            let assignment = AssignedDriveFile {
                id: "FILE1".into(),
                name: expected_name.map(str::to_owned),
            };
            let temporary =
                std::env::temp_dir().join(format!("thot-drive-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&temporary).unwrap();
            let result = download(
                &folder,
                &assignment,
                &temporary.join("staged"),
                &thot_core::DeliveryLimits {
                    max_bytes: 32,
                    max_files: 1,
                },
                &stop(),
                &mut mock_auth(Url::parse(&format!("http://{address}/drive/v3/")).unwrap()),
            );
            server.join().unwrap();
            assert!(result.is_err());
            assert!(!temporary.join("staged").exists());
            fs::remove_dir_all(temporary).unwrap();
        }
    }

    /// Remove partial staging when a response exceeds its metadata or ends before the declared size.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn mocked_drive_stream_failures_leave_no_published_or_partial_file() {
        for (declared_size, body, limit, expected_kind) in [
            (4, "oversize", 32, FailureKind::InvalidInput),
            (8, "short", 32, FailureKind::Operational),
            (4, "payload!", 4, FailureKind::InvalidInput),
        ] {
            let (result, temporary) = mocked_download(declared_size, body, limit);
            let error = result.unwrap_err();
            assert_eq!(error.kind, expected_kind);
            assert!(!temporary.join("staged").exists());
            assert_eq!(fs::read_dir(&temporary).unwrap().count(), 0);
            fs::remove_dir_all(temporary).unwrap();
        }
    }

    /// Stream a provider revision to an immutable destination and verify the host receipt.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn mocked_drive_download_publishes_verified_revision_without_overwrite() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let file = serde_json::json!({"id":"FILE1","name":"sample.ova","size":"8","mimeType":"application/octet-stream","parents":["FOLDER"],"version":"1","headRevisionId":"rev-1"});
        let server = serve(
            listener,
            vec![
                (200, serde_json::json!({"files":[file.clone()]}).to_string()),
                (200, "payload!".into()),
                (200, serde_json::json!({"files":[file]}).to_string()),
            ],
        );
        let folder = DriveFolder {
            id: "FOLDER".into(),
            url: "https://drive.google.com/drive/folders/FOLDER".into(),
        };
        let assignment = AssignedDriveFile {
            id: "FILE1".into(),
            name: Some("sample.ova".into()),
        };
        let temporary = std::env::temp_dir().join(format!("thot-drive-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&temporary).unwrap();
        let destination = temporary.join("staged");
        let limits = thot_core::DeliveryLimits {
            max_bytes: 16,
            max_files: 1,
        };
        let mut auth = mock_auth(Url::parse(&format!("http://{address}/drive/v3/")).unwrap());
        let receipt = download(
            &folder,
            &assignment,
            &destination,
            &limits,
            &stop(),
            &mut auth,
        )
        .unwrap();
        assert_eq!(receipt.bytes, 8);
        assert_eq!(fs::read(&destination).unwrap(), b"payload!");
        assert!(
            download(
                &folder,
                &assignment,
                &destination,
                &limits,
                &stop(),
                &mut auth
            )
            .is_err()
        );
        server.join().unwrap();
        fs::remove_dir_all(temporary).unwrap();
    }

    #[test]
    fn only_answers_that_can_change_later_are_retryable() {
        for (status, body, retryable) in [
            (429, "slow down", true),
            (503, "unavailable", true),
            (403, "userRateLimitExceeded", true),
            (403, "forbidden", false),
            (404, "not found", false),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = serve(listener, vec![(status, body.into())]);
            let folder = DriveFolder {
                id: "FOLDER".into(),
                url: String::new(),
            };
            let error = list(
                &folder,
                &mut mock_auth(Url::parse(&format!("http://{address}/drive/v3/")).unwrap()),
            )
            .unwrap_err();
            server.join().unwrap();
            assert_eq!(error.retryable(), retryable, "{status} {body}");
        }
    }

    /// Google accepts the request and then sends nothing more.
    #[test]
    fn cancel_interrupts_a_drive_download_that_receives_nothing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let file = serde_json::json!({"id":"FILE1","name":"a","size":"1000000","mimeType":"application/octet-stream","parents":["FOLDER"],"version":"1"});
        let server = serve(
            listener.try_clone().unwrap(),
            vec![(200, serde_json::json!({"files":[file]}).to_string())],
        );
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let silent = std::thread::spawn(move || {
            server.join().unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\nstart"
            )
            .unwrap();
            std::thread::sleep(Duration::from_millis(200));
            signal.store(true, Ordering::SeqCst);
            stream
        });
        let directory = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let error = download(
            &DriveFolder {
                id: "FOLDER".into(),
                url: String::new(),
            },
            &AssignedDriveFile {
                id: "FILE1".into(),
                name: None,
            },
            &directory.path().join("staged"),
            &thot_core::DeliveryLimits {
                max_bytes: 2_000_000,
                max_files: 1,
            },
            &Stop::after(Duration::from_secs(60), cancel),
            &mut mock_auth(Url::parse(&format!("http://{address}/drive/v3/")).unwrap()),
        )
        .unwrap_err();
        assert_eq!(error.kind, FailureKind::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
        drop(silent.join().unwrap());
    }
}
