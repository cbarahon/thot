use serde::Deserialize;
use serde_json::{Value, json};
use std::process::{Command, Stdio};
use thot_core::native_test::{
    AttemptContext, ModuleError, Observation, Operation, OperationSpecs, Parameters,
};
use thot_test_sdk::{TestContext, parameters, serve};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NmapParameters {
    host: String,
    #[serde(default)]
    ports: Option<String>,
    #[serde(default)]
    top_ports: Option<u16>,
    #[serde(default, rename = "exclude-ports")]
    exclude_ports: Option<String>,
}

fn main() -> std::process::ExitCode {
    serve(&operation_specs(), run)
}

fn operation_specs() -> OperationSpecs {
    #[derive(Deserialize)]
    struct CatalogueEntry {
        parameter_specs: OperationSpecs,
    }
    serde_json::from_str::<CatalogueEntry>(include_str!(
        "../../../packaging/native-tests/network.json"
    ))
    .expect("packaged network operation specs are valid")
    .parameter_specs
}

fn run(
    operation: &Operation,
    values: &Parameters,
    _: &AttemptContext,
    _: &mut TestContext<'_>,
) -> Result<Observation, ModuleError> {
    if operation != "network/nmap" {
        return Err(ModuleError::InvalidRequest {
            message: format!("unsupported network operation {operation:?}"),
        });
    }
    let input: NmapParameters = parameters(values)?;
    validate(&input).map_err(|message| ModuleError::InvalidRequest { message })?;
    let mut args = vec![
        "-n".to_owned(),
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
    let output = Command::new("nmap")
        .args(&args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| ModuleError::Infrastructure {
            message: if error.kind() == std::io::ErrorKind::NotFound {
                "network/nmap requires the nmap executable in the guest PATH".into()
            } else {
                format!("cannot run guest nmap: {error}")
            },
        })?;
    let stdout = bounded_text(&output.stdout);
    let stderr = bounded_text(&output.stderr);
    let truncated = output.stdout.len() > MAX_OUTPUT || output.stderr.len() > MAX_OUTPUT;
    let exit_code = output.status.code().unwrap_or(1);
    let observation = json!({
        "host": input.host,
        "scan": "tcp_connect_service_detection",
        "ports_scanned": input.ports.unwrap_or_else(|| format!("top {} TCP ports", input.top_ports.unwrap_or(1000))),
        "ports_excluded": input.exclude_ports,
        "open_ports": parse_open_ports(&stdout),
        "nmap_output": stdout,
        "output_truncated": truncated,
    });
    let structured_stdout =
        serde_yaml::to_string(&observation).map_err(|error| ModuleError::Infrastructure {
            message: format!("cannot serialize nmap observation: {error}"),
        })?;
    Ok(Observation {
        exit_code,
        stdout: structured_stdout,
        stderr,
    })
}

const MAX_OUTPUT: usize = 1024 * 1024;

fn bounded_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_OUTPUT)]).into_owned()
}

fn validate(input: &NmapParameters) -> Result<(), String> {
    let host = input.host.as_str();
    if host.trim().is_empty()
        || host.starts_with('-')
        || host.chars().any(|character| {
            character.is_whitespace()
                || matches!(character, '/' | ',' | ';' | '\\' | '\0' | '&' | '|')
        })
    {
        return Err("network/nmap host must be one hostname or IP address".into());
    }
    if let Some(ports) = &input.ports {
        validate_ports(ports)?;
    }
    if let Some(excluded) = &input.exclude_ports {
        if excluded.trim().is_empty()
            || excluded.starts_with('-')
            || excluded.chars().any(char::is_whitespace)
        {
            return Err("network/nmap exclude-ports must be a non-empty Nmap port expression without whitespace".into());
        }
    }
    if input.ports.is_some() && input.top_ports.is_some() {
        return Err("network/nmap accepts ports or top_ports, not both".into());
    }
    if input.top_ports == Some(0) {
        return Err("network/nmap top_ports must be between 1 and 65535".into());
    }
    Ok(())
}

fn validate_ports(spec: &str) -> Result<(), String> {
    if spec.trim().is_empty() {
        return Err("network/nmap ports must list one or more TCP ports".into());
    }
    for part in spec.split(',') {
        let invalid = || {
            format!(
                "invalid network/nmap ports value {spec:?}; use comma-separated ports and ranges such as 22,80,8000-8100"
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

fn parse_open_ports(output: &str) -> Vec<Value> {
    output
        .lines()
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            let endpoint = columns.next()?;
            let (port, protocol) = endpoint.split_once('/')?;
            let port = port.parse::<u16>().ok()?;
            let state = columns.next()?;
            if state != "open" {
                return None;
            }
            let service = columns.next().unwrap_or("unknown");
            let version = columns.collect::<Vec<_>>().join(" ");
            Some(json!({"port":port,"protocol":protocol,"state":state,"service":service,"version":if version.is_empty() { Value::Null } else { json!(version) }}))
        })
        .collect()
}
