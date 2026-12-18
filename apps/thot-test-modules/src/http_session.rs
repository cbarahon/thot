//! Private, caller-scoped persistent cookie jars for HTTP observations.
use reqwest::{
    Url,
    cookie::{CookieStore, Jar},
    header::{HeaderMap, SET_COOKIE},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::fd::AsRawFd,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_COOKIE_BYTES: usize = 65_536;
const MAX_COOKIE_ENTRIES: usize = 128;

#[derive(Clone, Serialize, Deserialize)]
struct CookieRecord {
    url: String,
    set_cookie: String,
}
#[derive(Default, Serialize, Deserialize)]
struct CookieState {
    entries: Vec<CookieRecord>,
}

pub struct Session {
    path: PathBuf,
    state: CookieState,
    pub jar: Arc<Jar>,
    _lock: File,
}

impl Session {
    pub fn open(directory: &Path, name: &str) -> Result<Self, String> {
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        {
            return Err(
                "session must contain 1-64 ASCII letters, digits, hyphens or underscores".into(),
            );
        }
        if !directory.exists() {
            fs::create_dir_all(directory)
                .map_err(|_| "cannot create private HTTP session directory")?;
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
                .map_err(|_| "cannot secure private HTTP session directory")?;
        }
        let metadata = fs::symlink_metadata(directory)
            .map_err(|_| "cannot inspect private HTTP session directory")?;
        let uid = unsafe { libc::geteuid() };
        if !metadata.is_dir() || metadata.file_type().is_symlink() || metadata.uid() != uid {
            return Err("HTTP session directory must be a caller-owned directory".into());
        }
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
            .map_err(|_| "cannot secure private HTTP session directory")?;
        let metadata = fs::symlink_metadata(directory)
            .map_err(|_| "cannot inspect private HTTP session directory")?;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err("HTTP session directory must not be accessible to group or others".into());
        }
        let digest = Sha256::digest(name.as_bytes());
        let stem = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let path = directory.join(format!("{stem}.json"));
        let lock_path = directory.join(format!("{stem}.lock"));
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&lock_path)
            .map_err(|_| "cannot open HTTP session lock")?;
        let lock_meta = lock
            .metadata()
            .map_err(|_| "cannot inspect HTTP session lock")?;
        if !lock_meta.is_file()
            || lock_meta.uid() != uid
            || lock_meta.permissions().mode() & 0o077 != 0
        {
            return Err("HTTP session lock permissions are invalid".into());
        }
        let started = Instant::now();
        loop {
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                break;
            }
            let error = io::Error::last_os_error();
            if !matches!(error.raw_os_error(), Some(libc::EWOULDBLOCK))
                || started.elapsed() >= Duration::from_secs(5)
            {
                return Err("cannot lock HTTP session".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
        let state = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)
        {
            Ok(mut file) => {
                let metadata = file
                    .metadata()
                    .map_err(|_| "cannot inspect HTTP session state")?;
                if !metadata.is_file()
                    || metadata.uid() != uid
                    || metadata.permissions().mode() & 0o077 != 0
                    || metadata.len() > MAX_COOKIE_BYTES as u64
                {
                    return Err("HTTP session state permissions or size are invalid".into());
                }
                let mut bytes = Vec::with_capacity(metadata.len() as usize);
                Read::by_ref(&mut file)
                    .take((MAX_COOKIE_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "cannot read HTTP session state")?;
                if bytes.len() > MAX_COOKIE_BYTES {
                    return Err("HTTP session state exceeds storage limit".into());
                }
                let state = serde_json::from_slice::<CookieState>(&bytes)
                    .map_err(|_| "HTTP session state is invalid")?;
                if state.entries.len() > MAX_COOKIE_ENTRIES {
                    return Err("HTTP session exceeds the 128 cookie update limit".into());
                }
                state
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => CookieState::default(),
            Err(_) => return Err("cannot open HTTP session state".into()),
        };
        let jar = Arc::new(Jar::default());
        for entry in &state.entries {
            if let Ok(url) = Url::parse(&entry.url) {
                jar.add_cookie_str(&entry.set_cookie, &url);
            }
        }
        Ok(Self {
            path,
            state,
            jar,
            _lock: lock,
        })
    }

    pub fn cookie_header(&self, url: &Url) -> Option<String> {
        self.jar
            .cookies(url)
            .and_then(|value| value.to_str().ok().map(str::to_owned))
    }

    pub fn cookie_names(&self, url: &Url) -> Vec<String> {
        self.cookie_header(url)
            .into_iter()
            .flat_map(|header| {
                header
                    .split(';')
                    .filter_map(|pair| pair.trim().split_once('=').map(|(name, _)| name.to_owned()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    pub fn record(&mut self, url: &Url, headers: &HeaderMap) -> Result<Vec<String>, String> {
        let mut names = Vec::new();
        for value in headers.get_all(SET_COOKIE) {
            let Ok(value) = value.to_str() else { continue };
            let Some(name) = value
                .split(';')
                .next()
                .and_then(|pair| pair.split_once('=').map(|(name, _)| name.trim()))
            else {
                continue;
            };
            names.push(name.to_owned());
            self.jar.add_cookie_str(value, url);
            self.state.entries.push(CookieRecord {
                url: url.as_str().to_owned(),
                set_cookie: value.to_owned(),
            });
        }
        if self.state.entries.len() > MAX_COOKIE_ENTRIES {
            return Err("HTTP session exceeds the 128 cookie update limit".into());
        }
        let bytes = serde_json::to_vec(&self.state).map_err(|_| "cannot encode HTTP session")?;
        if bytes.len() > MAX_COOKIE_BYTES {
            return Err("HTTP session exceeds the 65,536 byte limit".into());
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temp = self
            .path
            .with_extension(format!("tmp-{}-{nonce}", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temp)
            .map_err(|_| "cannot create temporary HTTP session state")?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| "cannot persist HTTP session state")?;
        fs::rename(&temp, &self.path).map_err(|_| "cannot publish HTTP session state")?;
        if let Some(parent) = self.path.parent() {
            File::open(parent)
                .and_then(|directory| directory.sync_all())
                .map_err(|_| "cannot sync HTTP session directory")?;
        }
        Ok(names)
    }
}
