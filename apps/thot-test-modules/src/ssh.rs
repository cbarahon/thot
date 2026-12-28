//! Host facts over pinned OpenSSH keys and a caller-provisioned known_hosts file.
use serde_json::json;
use std::{
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use thot_test_sdk::standalone;

const MAX_BYTES: usize = 1024 * 1024;
const CREDENTIAL_ROOT: &str = "/etc/thot/credentials";
const TRUST_ROOT: &str = "/etc/thot/ssh/known_hosts";

fn main() -> std::process::ExitCode {
    standalone::guard(run_main)
}

fn run_main() -> std::process::ExitCode {
    match run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok((code, out, err)) => {
            print!("{out}");
            eprint!("{err}");
            std::process::ExitCode::from(code as u8)
        }
        Err((code, kind, message)) => {
            standalone::diagnostic(kind, message);
            std::process::ExitCode::from(code)
        }
    }
}

fn run(args: &[String]) -> Result<(i32, String, String), (u8, &'static str, String)> {
    let options = standalone::named(
        args,
        &["host", "port", "user", "credential_ref", "trust_store_ref"],
    )
    .map_err(|e| (2, "invalid_invocation", e))?;
    let one = |key: &str, required: bool| -> Result<Option<String>, (u8, &'static str, String)> {
        match options.get(key).map(Vec::as_slice) {
            None if !required => Ok(None),
            Some([v]) => Ok(Some(v.clone())),
            _ => Err((2, "invalid_invocation", format!("expected one --{key}"))),
        }
    };
    let host = one("host", false)?.unwrap_or_else(|| "127.0.0.1".into());
    let port = one("port", false)?
        .unwrap_or_else(|| "2222".into())
        .parse::<u16>()
        .map_err(|_| (2, "invalid_invocation", "port must be 1..65535".into()))?;
    let user = one("user", true)?.unwrap();
    let credential = reference(&one("credential_ref", true)?.unwrap())?;
    let trust = reference(&one("trust_store_ref", true)?.unwrap())?;
    validate_host(&host)?;
    if user.is_empty()
        || user.len() > 64
        || !user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err((2, "invalid_invocation", "invalid SSH account".into()));
    }
    let key_path = protected_file(CREDENTIAL_ROOT, &credential, true)?;
    let known_hosts = protected_file(TRUST_ROOT, &trust, false)?;
    let ssh_host = if host.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host.clone()
    };
    let target = format!("{user}@{ssh_host}");
    let remote = "printf 'THOT_HOSTNAME\\n'; hostname; printf '\\nTHOT_OS\\n'; cat /etc/os-release 2>/dev/null | head -n 12; printf '\\nTHOT_KERNEL\\n'; uname -srmo; printf '\\nTHOT_MEMORY\\n'; awk '/^MemTotal:/ {print $2 * 1024}' /proc/meminfo; printf '\\nTHOT_DISK\\n'; df -P -k /";
    let mut child = Command::new("ssh")
        .args([
            "-T",
            "-p",
            &port.to_string(),
            "-i",
            key_path.to_str().unwrap(),
            "-o",
            "BatchMode=yes",
            "-o",
            "IdentitiesOnly=yes",
            "-o",
            "StrictHostKeyChecking=yes",
        ])
        .arg("-o")
        .arg(format!("UserKnownHostsFile={}", known_hosts.display()))
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("-o")
        .arg("ConnectionAttempts=1")
        .arg("--")
        .arg(target)
        .arg(remote)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| {
            (
                101,
                "missing_prerequisite",
                "OpenSSH client is unavailable".into(),
            )
        })?;
    let out_pipe = child.stdout.take().unwrap();
    let err_pipe = child.stderr.take().unwrap();
    let out_reader = thread::spawn(move || read_limited(out_pipe));
    let err_reader = thread::spawn(move || read_limited(err_pipe));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|_| (102, "network_unavailable", "SSH connection failed".into()))?
        {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            return Err((113, "timeout", "SSH observation timed out".into()));
        }
        thread::sleep(Duration::from_millis(25));
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    if stdout.len() > MAX_BYTES {
        return Err((
            4,
            "measurement_failed",
            "SSH observations exceeded the 1 MiB output limit".into(),
        ));
    }
    if !status.success() {
        let err = String::from_utf8_lossy(&stderr).to_ascii_lowercase();
        let (code, message) = if err.contains("host key")
            || err.contains("host identification")
            || err.contains("identification has changed")
            || err.contains("auth")
            || err.contains("permission denied")
        {
            (105, "SSH host-key verification or authentication failed")
        } else if err.contains("could not resolve hostname") {
            (103, "SSH hostname could not be resolved")
        } else if err.contains("connection refused") {
            (104, "SSH service is unavailable")
        } else {
            (102, "SSH network observation failed")
        };
        return Err((code, "network_unavailable", message.into()));
    }
    let text = String::from_utf8_lossy(&stdout);
    let facts = parse_facts(&text).map_err(|e| (4, "measurement_failed", e))?;
    Ok((
        0,
        format!(
            "{}\n",
            json!({"host":host,"port":port,"hostname":facts.0,"distribution":facts.1,"kernel":facts.2,"memory_bytes":facts.3,"df_output":facts.4,"output_truncated":stdout.len()>MAX_BYTES || stderr.len()>MAX_BYTES})
        ),
        String::new(),
    ))
}

fn reference(value: &str) -> Result<String, (u8, &'static str, String)> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err((
            2,
            "invalid_invocation",
            "invalid protected-storage reference".into(),
        ));
    }
    Ok(value.into())
}
fn protected_file(
    root: &str,
    name: &str,
    key: bool,
) -> Result<std::path::PathBuf, (u8, &'static str, String)> {
    let root_path = std::path::Path::new(root);
    for directory in root_path
        .ancestors()
        .take_while(|path| *path != std::path::Path::new("/"))
    {
        let metadata = std::fs::symlink_metadata(directory).map_err(|_| {
            (
                101,
                "missing_prerequisite",
                "protected SSH storage directory is unavailable".into(),
            )
        })?;
        if !metadata.is_dir()
            || metadata.file_type().is_symlink()
            || metadata.uid() != 0
            || metadata.mode() & 0o022 != 0
        {
            return Err((
                101,
                "missing_prerequisite",
                "protected SSH storage directory permissions are invalid".into(),
            ));
        }
    }
    let path = std::path::Path::new(root).join(name);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
        .map_err(|_| {
            (
                101,
                "missing_prerequisite",
                "protected SSH credential or trust store is unavailable".into(),
            )
        })?;
    let metadata = file.metadata().map_err(|_| {
        (
            101,
            "missing_prerequisite",
            "protected SSH storage cannot be inspected".into(),
        )
    })?;
    let credential_gid = unsafe {
        let name = std::ffi::CString::new("thot-credentials").unwrap();
        let entry = libc::getgrnam(name.as_ptr());
        if entry.is_null() {
            return Err((
                101,
                "missing_prerequisite",
                "protected credential group is unavailable".into(),
            ));
        }
        (*entry).gr_gid
    };
    if !metadata.is_file()
        || metadata.uid() != 0
        || metadata.mode() & 0o022 != 0
        || metadata.len() > 65536
        || (key
            && (metadata.gid() != credential_gid
                || metadata.mode() & 0o007 != 0
                || metadata.mode() & 0o020 != 0
                || metadata.mode() & 0o040 == 0))
        || (!key && metadata.mode() & 0o222 != 0)
    {
        return Err((
            101,
            "missing_prerequisite",
            "protected SSH storage permissions are invalid".into(),
        ));
    }
    Ok(path)
}
fn validate_host(host: &str) -> Result<(), (u8, &'static str, String)> {
    if host.is_empty()
        || host.len() > 253
        || host.starts_with('-')
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
    {
        return Err((2, "invalid_invocation", "invalid SSH host".into()));
    }
    Ok(())
}
fn read_limited(mut reader: impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut buf = [0; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let keep = (MAX_BYTES + 1).saturating_sub(bytes.len()).min(n);
                bytes.extend_from_slice(&buf[..keep]);
            }
        }
    }
    bytes
}
fn parse_facts(text: &str) -> Result<(String, String, String, u64, String), String> {
    fn section<'a>(s: &'a str, name: &str) -> Result<&'a str, String> {
        let marker = format!("THOT_{name}\n");
        let rest = s
            .split_once(&marker)
            .ok_or_else(|| format!("missing SSH observation field {name}"))?
            .1;
        Ok(rest.split("\nTHOT_").next().unwrap_or(rest).trim())
    }
    let hostname = section(text, "HOSTNAME")?.to_owned();
    let os = section(text, "OS")?;
    let distribution = os
        .lines()
        .find(|line| line.starts_with("PRETTY_NAME="))
        .unwrap_or("PRETTY_NAME=unknown")
        .trim_start_matches("PRETTY_NAME=")
        .trim_matches('"')
        .to_owned();
    let kernel = section(text, "KERNEL")?.to_owned();
    let memory = section(text, "MEMORY")?
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .parse()
        .map_err(|_| "invalid SSH memory observation".to_owned())?;
    let disk = section(text, "DISK")?.to_owned();
    Ok((hostname, distribution, kernel, memory, disk))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn references_reject_paths_and_injection() {
        for s in ["", "../key", "key/name", "-oProxyCommand=x"] {
            assert!(reference(s).is_err());
        }
        assert!(reference("test_key-1").is_ok());
    }
    #[test]
    fn parses_synthetic_fields() {
        let s = "THOT_HOSTNAME\nlab\nTHOT_OS\nPRETTY_NAME=\"Alpine\"\nTHOT_KERNEL\nLinux 1 x86\nTHOT_MEMORY\n1024\nTHOT_DISK\nFilesystem Size\n";
        let f = parse_facts(s).unwrap();
        assert_eq!(f.0, "lab");
        assert_eq!(f.1, "Alpine");
        assert_eq!(f.3, 1024);
    }
}
