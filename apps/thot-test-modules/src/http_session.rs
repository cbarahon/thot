use reqwest::{
    Url,
    cookie::{CookieStore, Jar},
    header::{HeaderMap, SET_COOKIE},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::fd::AsRawFd,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use thot_core::native_test::{ModuleError, TestRequest};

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
    state_path: PathBuf,
    state: CookieState,
    pub jar: Arc<Jar>,
    _lock: SessionLock,
}

struct SessionLock {
    _file: File,
}

impl Session {
    pub fn open(request: &TestRequest, name: &str) -> Result<Self, ModuleError> {
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        {
            return Err(ModuleError::InvalidRequest {
                message: "session must contain 1-64 ASCII letters, digits, hyphens or underscores"
                    .into(),
            });
        }
        let identity = format!("{}:{}:{name}", request.key.run_id, request.key.unit_id);
        let digest = Sha256::digest(identity.as_bytes());
        let stem = format!(
            "thot-cookie-{}",
            digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        let root = std::env::temp_dir();
        let state_path = root.join(format!("{stem}.json"));
        let lock_path = root.join(format!("{stem}.lock"));
        let started = Instant::now();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&lock_path)
            .map_err(|error| ModuleError::Infrastructure {
                message: format!("cannot open cookie session lock: {error}"),
            })?;
        loop {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                break;
            }
            let error = io::Error::last_os_error();
            if !matches!(error.raw_os_error(), Some(libc::EWOULDBLOCK))
                || started.elapsed() >= Duration::from_secs(5)
            {
                return Err(ModuleError::Infrastructure {
                    message: format!("cannot lock cookie session: {error}"),
                });
            }
            thread::sleep(Duration::from_millis(25));
        }
        let state = match fs::read(&state_path) {
            Ok(bytes) if bytes.len() <= MAX_COOKIE_BYTES => serde_json::from_slice(&bytes)
                .map_err(|error| ModuleError::Infrastructure {
                    message: format!("cookie session is invalid: {error}"),
                })?,
            Ok(_) => {
                return Err(ModuleError::Infrastructure {
                    message: "cookie session exceeds storage limit".into(),
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => CookieState::default(),
            Err(error) => {
                return Err(ModuleError::Infrastructure {
                    message: format!("cannot read cookie session: {error}"),
                });
            }
        };
        let jar = Arc::new(Jar::default());
        for entry in &state.entries {
            if let Ok(url) = Url::parse(&entry.url) {
                jar.add_cookie_str(&entry.set_cookie, &url);
            }
        }
        let lock = SessionLock { _file: file };
        Ok(Self {
            state_path,
            state,
            jar,
            _lock: lock,
        })
    }

    pub fn sent_cookie_names(&self, url: &Url) -> Vec<String> {
        self.jar
            .cookies(url)
            .and_then(|header| header.to_str().ok().map(str::to_owned))
            .map(|header| {
                header
                    .split(';')
                    .filter_map(|pair| pair.trim().split_once('=').map(|(name, _)| name.to_owned()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn record(&mut self, url: &Url, headers: &HeaderMap) -> Result<Vec<String>, ModuleError> {
        let mut names = Vec::new();
        for header in headers.get_all(SET_COOKIE) {
            let Ok(value) = header.to_str() else { continue };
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
            return Err(ModuleError::Infrastructure {
                message: "cookie session exceeds entry limit".into(),
            });
        }
        let bytes =
            serde_json::to_vec(&self.state).map_err(|error| ModuleError::Infrastructure {
                message: format!("cannot encode cookie session: {error}"),
            })?;
        if bytes.len() > MAX_COOKIE_BYTES {
            return Err(ModuleError::Infrastructure {
                message: "cookie session exceeds storage limit".into(),
            });
        }
        let temp = self.state_path.with_extension("tmp");
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temp)
            .map_err(|error| ModuleError::Infrastructure {
                message: format!("cannot create cookie session: {error}"),
            })?;
        use std::io::Write;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| ModuleError::Infrastructure {
                message: format!("cannot persist cookie session: {error}"),
            })?;
        fs::rename(&temp, &self.state_path).map_err(|error| ModuleError::Infrastructure {
            message: format!("cannot publish cookie session: {error}"),
        })?;
        Ok(names)
    }
}
