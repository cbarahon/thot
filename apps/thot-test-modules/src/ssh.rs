use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use ssh2::{CheckResult, KnownHostFileKind, KnownHostKeyFormat, Session};
use std::{
    fs,
    io::Read,
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    os::unix::{fs::MetadataExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::ExitCode,
    thread::sleep,
    time::{Duration, Instant},
};
use thot_core::native_test::{
    AttemptContext, ModuleError, Observation, Operation, OperationSpecs, Parameters,
};
use thot_test_sdk::{TestContext, parameters, serve};

const MAX_OUTPUT: usize = 1024 * 1024;
const INFO_COMMAND: &str = "set -e; LC_ALL=C; printf 'hostname: '; hostname; printf 'distribution: '; (. /etc/os-release 2>/dev/null && printf '%s' \"$PRETTY_NAME\") || uname -srmo; printf '\\n'; printf 'kernel: '; uname -r; printf 'memory_bytes: '; awk '/MemTotal/ {print $2 * 1024}' /proc/meminfo; printf 'df_output_begin\\n'; df -B1; printf '\\ndf_output_end\\n'";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SshParameters {
    #[serde(default = "default_host")]
    host: String,
    #[serde(default = "default_port")]
    port: u16,
    user: String,
    pass: String,
}

fn default_host() -> String {
    "127.0.0.1".into()
}
fn default_port() -> u16 {
    2222
}

fn main() -> ExitCode {
    serve(&operation_specs(), run)
}

fn operation_specs() -> OperationSpecs {
    #[derive(Deserialize)]
    struct CatalogueEntry {
        parameter_specs: OperationSpecs,
    }
    serde_json::from_str::<CatalogueEntry>(include_str!("../../../packaging/native-tests/ssh.json"))
        .expect("packaged SSH operation specs are valid")
        .parameter_specs
}

fn run(
    operation: &Operation,
    values: &Parameters,
    request: &AttemptContext,
    _: &mut TestContext<'_>,
) -> Result<Observation, ModuleError> {
    if operation != "ssh/get_host_info" {
        return Err(ModuleError::InvalidRequest {
            message: format!("unsupported SSH operation {operation:?}"),
        });
    }
    let input: SshParameters = parameters(values)?;
    if input.host.trim().is_empty()
        || input.host.starts_with('-')
        || input.host.chars().any(|c| c.is_whitespace() || c == '\0')
    {
        return Err(ModuleError::InvalidRequest {
            message: "SSH host must be one hostname or IP address".into(),
        });
    }
    if input.port == 0 {
        return Err(ModuleError::InvalidRequest {
            message: "SSH port must be between 1 and 65535".into(),
        });
    }
    if input.user.is_empty() {
        return Err(ModuleError::InvalidRequest {
            message: "SSH user parameter must not be empty".into(),
        });
    }
    let known_hosts = known_hosts_path(&request.key.run_id, &request.key.unit_id)?;
    match collect_host_info(
        &input.host,
        input.port,
        &input.user,
        &input.pass,
        &known_hosts,
    ) {
        Ok(observation) => Ok(observation),
        Err(message) => Ok(Observation {
            exit_code: 1,
            stdout: String::new(),
            stderr: message,
        }),
    }
}

fn collect_host_info(
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    known_hosts: &Path,
) -> Result<Observation, String> {
    let address = (host, port)
        .to_socket_addrs()
        .map_err(|error| format!("cannot resolve SSH host: {error}"))?
        .next()
        .ok_or_else(|| "SSH host resolved to no addresses".to_owned())?;
    let session = connect_ssh(address, Duration::from_secs(30))?;
    verify_host_key(&session, host, port, known_hosts)?;
    session
        .userauth_password(user, password)
        .map_err(|_| "SSH password authentication failed".to_owned())?;
    if !session.authenticated() {
        return Err("SSH authentication was rejected".into());
    }
    let mut channel = session
        .channel_session()
        .map_err(|error| format!("cannot open SSH channel: {error}"))?;
    channel
        .exec(INFO_COMMAND)
        .map_err(|error| format!("cannot run host information commands over SSH: {error}"))?;
    let (stdout, out_truncated) = read_stream_limited(&mut channel)?;
    let (stderr, err_truncated) = read_stream_limited(channel.stderr())?;
    channel
        .wait_close()
        .map_err(|error| format!("cannot close SSH channel: {error}"))?;
    let code = channel
        .exit_status()
        .map_err(|error| format!("cannot read SSH command status: {error}"))?;
    if code != 0 {
        return Ok(Observation {
            exit_code: code,
            stdout,
            stderr,
        });
    }
    let df = stdout
        .split_once("df_output_begin\n")
        .and_then(|(_, tail)| {
            tail.split_once("\ndf_output_end")
                .map(|(value, _)| value.trim().to_owned())
        })
        .unwrap_or_default();
    let observation = json!({
        "hostname": stdout.lines().find_map(|line| line.strip_prefix("hostname: ")).unwrap_or("").trim(),
        "distribution": stdout.lines().find_map(|line| line.strip_prefix("distribution: ")).unwrap_or("").trim(),
        "kernel": stdout.lines().find_map(|line| line.strip_prefix("kernel: ")).unwrap_or("").trim(),
        "memory_bytes": stdout.lines().find_map(|line| line.strip_prefix("memory_bytes: ")).and_then(|value| value.trim().parse::<u64>().ok()),
        "df_output": df,
        "output_truncated": out_truncated || err_truncated,
    });
    let output = serde_yaml::to_string(&observation)
        .map_err(|error| format!("cannot serialize SSH observation: {error}"))?;
    session
        .disconnect(None, "Thot test completed", None)
        .map_err(|error| format!("cannot close SSH session: {error}"))?;
    Ok(Observation {
        exit_code: 0,
        stdout: output,
        stderr,
    })
}

fn connect_ssh(address: SocketAddr, timeout: Duration) -> Result<Session, String> {
    let deadline = Instant::now() + timeout;
    let mut last_error = String::from("SSH server did not respond");
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!(
                "SSH server did not become ready within {} seconds: {last_error}",
                timeout.as_secs()
            ));
        }
        let stream =
            match TcpStream::connect_timeout(&address, remaining.min(Duration::from_secs(2))) {
                Ok(stream) => stream,
                Err(error) => {
                    last_error = format!("TCP connection failed: {error}");
                    sleep(Duration::from_millis(250).min(remaining));
                    continue;
                }
            };
        stream
            .set_read_timeout(Some(remaining))
            .and_then(|()| stream.set_write_timeout(Some(remaining)))
            .map_err(|error| format!("cannot configure SSH socket timeouts: {error}"))?;
        let mut session =
            Session::new().map_err(|error| format!("cannot create SSH session: {error}"))?;
        session.set_timeout(remaining.as_millis().min(u32::MAX as u128) as u32);
        session.set_tcp_stream(stream);
        match session.handshake() {
            Ok(()) => return Ok(session),
            Err(error) if error.code() == ssh2::ErrorCode::Session(-9) => {
                last_error = format!("SSH handshake timed out: {error}");
            }
            Err(error) => return Err(format!("SSH handshake failed: {error}")),
        }
        sleep(Duration::from_millis(250).min(deadline.saturating_duration_since(Instant::now())));
    }
}

fn known_hosts_path(run_id: &str, unit_id: &str) -> Result<PathBuf, ModuleError> {
    let digest = Sha256::digest(format!("{run_id}\0{unit_id}").as_bytes());
    let suffix = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let directory = PathBuf::from(format!("/tmp/thot-ssh-{suffix}"));
    match fs::symlink_metadata(&directory) {
        Ok(metadata)
            if metadata.is_dir()
                && !metadata.file_type().is_symlink()
                && metadata.uid() == unsafe { libc::geteuid() } => {}
        Ok(_) => {
            return Err(ModuleError::Infrastructure {
                message: "SSH host-key directory is not a private directory owned by the test user"
                    .into(),
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&directory).map_err(|error| ModuleError::Infrastructure {
                message: format!("cannot create private SSH host-key directory: {error}"),
            })?;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).map_err(
                |error| ModuleError::Infrastructure {
                    message: format!("cannot secure SSH host-key directory: {error}"),
                },
            )?;
        }
        Err(error) => {
            return Err(ModuleError::Infrastructure {
                message: format!("cannot inspect SSH host-key directory: {error}"),
            });
        }
    }
    Ok(directory.join("known_hosts"))
}

fn verify_host_key(session: &Session, host: &str, port: u16, path: &Path) -> Result<(), String> {
    let (key, key_type) = session
        .host_key()
        .ok_or("SSH server did not provide a host key")?;
    let mut known = session
        .known_hosts()
        .map_err(|error| format!("cannot initialize known-hosts store: {error}"))?;
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if metadata.is_file()
                && !metadata.file_type().is_symlink()
                && metadata.uid() == unsafe { libc::geteuid() } =>
        {
            known
                .read_file(path, KnownHostFileKind::OpenSSH)
                .map_err(|error| format!("cannot read pinned SSH host key: {error}"))?;
        }
        Ok(_) => {
            return Err("SSH host-key pin is not a regular file owned by the test user".into());
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("cannot inspect pinned SSH host key: {error}")),
    }
    match known.check_port(host, port, key) {
        CheckResult::Match => Ok(()),
        CheckResult::Mismatch => Err("SSH host key changed during this student unit".into()),
        CheckResult::Failure => Err("SSH host key could not be checked".into()),
        CheckResult::NotFound => {
            let entry = format!("[{host}]:{port}");
            known
                .add(
                    &entry,
                    key,
                    "Thot unit host-key pin",
                    KnownHostKeyFormat::from(key_type),
                )
                .map_err(|error| format!("cannot pin SSH host key: {error}"))?;
            known
                .write_file(path, KnownHostFileKind::OpenSSH)
                .map_err(|error| format!("cannot persist SSH host-key pin: {error}"))?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                .map_err(|error| format!("cannot secure SSH host-key pin: {error}"))
        }
    }
}

fn read_stream_limited(reader: impl Read) -> Result<(String, bool), String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_OUTPUT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read SSH output: {error}"))?;
    let truncated = bytes.len() > MAX_OUTPUT;
    bytes.truncate(MAX_OUTPUT);
    Ok((String::from_utf8_lossy(&bytes).into_owned(), truncated))
}
