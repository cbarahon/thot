//! Bounded Nmap input and output handling shared by the standalone operation.
use serde_json::{Value, json};
use std::net::IpAddr;

pub const MAX_NMAP_STREAM_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NmapOptions {
    pub host: String,
    pub ports: Option<String>,
    pub top_ports: Option<u16>,
    pub exclude_ports: Option<String>,
}

pub fn validate_nmap(input: &NmapOptions) -> Result<(), String> {
    validate_host(&input.host)?;
    if let Some(ports) = &input.ports {
        validate_port_expression(ports, "ports")?;
    }
    if let Some(ports) = &input.exclude_ports {
        validate_port_expression(ports, "exclude_ports")?;
    }
    if input.ports.is_some() && input.top_ports.is_some() {
        return Err("network/nmap accepts ports or top_ports, not both".into());
    }
    if input.top_ports == Some(0) {
        return Err("network/nmap top_ports must be between 1 and 65535".into());
    }
    Ok(())
}

fn validate_host(host: &str) -> Result<(), String> {
    if host.len() > 253 || host.starts_with('-') || host.trim() != host || host.is_empty() {
        return Err("network/nmap host must be one hostname or IP address".into());
    }
    if host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    if host
        .bytes()
        .any(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-')))
    {
        return Err("network/nmap host must be one hostname or IP address".into());
    }
    if host.split('.').any(|label| {
        label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-')
    }) {
        return Err("network/nmap host must be one hostname or IP address".into());
    }
    Ok(())
}

pub fn validate_port_expression(spec: &str, name: &str) -> Result<(), String> {
    if spec.is_empty() || spec.len() > 4096 || spec.starts_with('-') {
        return Err(format!(
            "network/nmap {name} must be a non-empty TCP port expression"
        ));
    }
    for part in spec.split(',') {
        let invalid = || {
            format!(
                "invalid network/nmap {name} value {spec:?}; use comma-separated ports and ranges such as 22,80,8000-8100"
            )
        };
        let (start, end) = match part.split_once('-') {
            Some((start, end)) if !end.contains('-') => (
                start.parse::<u16>().map_err(|_| invalid())?,
                end.parse::<u16>().map_err(|_| invalid())?,
            ),
            Some(_) => return Err(invalid()),
            None => {
                let port = part.parse::<u16>().map_err(|_| invalid())?;
                (port, port)
            }
        };
        if start == 0 || end == 0 || start > end {
            return Err(invalid());
        }
    }
    Ok(())
}

pub fn nmap_arguments(input: &NmapOptions) -> Vec<String> {
    let mut args = vec![
        "-n".into(),
        "-Pn".into(),
        "-sT".into(),
        "-sV".into(),
        "--version-all".into(),
        "--reason".into(),
        "--max-retries".into(),
        "1".into(),
        "-oN".into(),
        "-".into(),
    ];
    if let Some(ports) = &input.ports {
        args.extend(["-p".into(), ports.clone()]);
    } else {
        args.extend([
            "--top-ports".into(),
            input.top_ports.unwrap_or(1000).to_string(),
        ]);
    }
    if let Some(excluded) = &input.exclude_ports {
        args.extend(["--exclude-ports".into(), excluded.clone()]);
    }
    args.push(input.host.clone());
    args
}

pub fn parse_open_ports(output: &str) -> Vec<Value> {
    output.lines().filter_map(|line| {
        let mut columns = line.split_whitespace();
        let endpoint = columns.next()?;
        let (port, protocol) = endpoint.split_once('/')?;
        let port = port.parse::<u16>().ok()?;
        let state = columns.next()?;
        if state != "open" { return None; }
        let service = columns.next().unwrap_or("unknown");
        let version = columns.collect::<Vec<_>>().join(" ");
        Some(json!({"port":port,"protocol":protocol,"state":state,"service":service,"version":if version.is_empty() { Value::Null } else { json!(version) }}))
    }).collect()
}

#[derive(Debug, PartialEq, Eq)]
pub struct BoundedStream {
    pub text: String,
    pub truncated: bool,
}

pub fn bounded_text(bytes: &[u8]) -> BoundedStream {
    let length = bytes.len().min(MAX_NMAP_STREAM_BYTES);
    BoundedStream {
        text: String::from_utf8_lossy(&bytes[..length]).into_owned(),
        truncated: bytes.len() > MAX_NMAP_STREAM_BYTES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_targets_ports_and_selection_conflicts_before_helper_launch() {
        for host in ["", "-oG", "bad host", "host/24", "x;id", "a..b"] {
            assert!(
                validate_nmap(&NmapOptions {
                    host: host.into(),
                    ports: None,
                    top_ports: None,
                    exclude_ports: None
                })
                .is_err(),
                "{host:?}"
            );
        }
        assert!(
            validate_nmap(&NmapOptions {
                host: "127.0.0.1".into(),
                ports: Some("80".into()),
                top_ports: Some(10),
                exclude_ports: None
            })
            .unwrap_err()
            .contains("not both")
        );
        for ports in ["", "0", "65536", "81-80", "22,,80", "1-2-3", "22, 80"] {
            assert!(
                validate_port_expression(ports, "ports").is_err(),
                "{ports:?}"
            );
        }
        validate_nmap(&NmapOptions {
            host: "2001:db8::1".into(),
            ports: Some("22,80-82".into()),
            top_ports: None,
            exclude_ports: Some("8080".into()),
        })
        .unwrap();
    }

    #[test]
    fn builds_literal_arguments_and_parses_open_port_facts() {
        let input = NmapOptions {
            host: "host.lab".into(),
            ports: Some("22,8000-8002".into()),
            top_ports: None,
            exclude_ports: Some("22".into()),
        };
        assert!(
            nmap_arguments(&input)
                .windows(2)
                .any(|pair| pair == ["--exclude-ports", "22"])
        );
        let parsed = parse_open_ports(
            "PORT STATE SERVICE VERSION\n22/tcp open ssh OpenSSH 9.0\n80/tcp closed http\n",
        );
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0]["port"], 22);
        assert_eq!(parsed[0]["version"], "OpenSSH 9.0");
    }

    #[test]
    fn helper_capture_is_bounded_and_reports_truncation() {
        let bytes = vec![b'a'; MAX_NMAP_STREAM_BYTES + 8];
        let captured = bounded_text(&bytes);
        assert_eq!(captured.text.len(), MAX_NMAP_STREAM_BYTES);
        assert!(captured.truncated);
    }
}
