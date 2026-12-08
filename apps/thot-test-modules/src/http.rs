mod http_session;
use http_session::Session;
use serde::Serialize;
use std::{
    io::Read,
    net::{IpAddr, ToSocketAddrs},
    process::ExitCode,
    time::Instant,
};
use thot_core::native_test::{ModuleError, Observation, TestRequest};
use thot_test_sdk::{TestContext, serve};

const DEFAULT_TIMEOUT_MS: u64 = 10_000;
const MAX_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_MAX_BODY_BYTES: u64 = 65_536;
const MAX_BODY_BYTES: u64 = 1_048_576;

#[derive(Serialize)]
struct HttpResult<'a> {
    status: u16,
    effective_url: &'a str,
    elapsed_ms: u128,
    body_bytes: u64,
    body_truncated: bool,
    contains_match: Option<bool>,
    header_matches: Vec<bool>,
    redirect_chain: Vec<String>,
    cookie_names_sent: Vec<String>,
    cookie_names_accepted: Vec<String>,
}

fn main() -> ExitCode {
    serve(run)
}

fn run(request: &TestRequest, _: &mut TestContext<'_>) -> Result<Observation, ModuleError> {
    if request.operation != "http/request" {
        return Err(ModuleError::InvalidRequest {
            message: "unsupported HTTP operation".into(),
        });
    }
    let url = request
        .parameters
        .get("url")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| ModuleError::InvalidRequest {
            message: "url is required".into(),
        })?;
    let parsed = reqwest::Url::parse(url).map_err(|_| ModuleError::InvalidRequest {
        message: "url must be an absolute HTTP(S) URL".into(),
    })?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(ModuleError::InvalidRequest {
            message: "url must use HTTP(S) and contain no credentials".into(),
        });
    }
    let timeout_ms =
        integer_parameter(request, "timeout_ms", DEFAULT_TIMEOUT_MS, 1, MAX_TIMEOUT_MS)?;
    let max_body_bytes = integer_parameter(
        request,
        "max_body_bytes",
        DEFAULT_MAX_BODY_BYTES,
        1,
        MAX_BODY_BYTES,
    )?;
    let contains = request
        .parameters
        .get("contains")
        .and_then(serde_json::Value::as_str);
    if request.parameters.contains_key("contains") && contains.is_none() {
        return Err(ModuleError::InvalidRequest {
            message: "contains must be text".into(),
        });
    }
    let allowed_hosts = request
        .parameters
        .get("allowed_hosts")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| ModuleError::InvalidRequest {
            message: "allowed_hosts is required".into(),
        })?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_ascii_lowercase)
                .ok_or_else(|| ModuleError::InvalidRequest {
                    message: "allowed_hosts must contain hostnames".into(),
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let allowed_headers = request
        .parameters
        .get("header_contains")
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
    let max_redirects = integer_parameter(request, "max_redirects", 3, 0, 5)? as usize;
    let mut session = match request.parameters.get("session") {
        None => None,
        Some(value) => Some(Session::open(
            request,
            value.as_str().ok_or_else(|| ModuleError::InvalidRequest {
                message: "session must be text".into(),
            })?,
        )?),
    };
    let started = Instant::now();
    let mut current = parsed.clone();
    let mut redirect_chain = Vec::new();
    let mut cookie_names_sent = Vec::new();
    let mut cookie_names_accepted = Vec::new();
    let response =
        loop {
            let host = current.host_str().unwrap().to_ascii_lowercase();
            if !allowed_hosts.iter().any(|allowed| allowed == &host) {
                return Err(ModuleError::InvalidRequest {
                    message: "request host is not approved".into(),
                });
            }
            let port = current.port_or_known_default().unwrap();
            if (current.scheme() == "http" && port != 80)
                || (current.scheme() == "https" && port != 443)
            {
                return Err(ModuleError::InvalidRequest {
                    message: "request port is not approved".into(),
                });
            }
            let ips = (host.as_str(), port)
                .to_socket_addrs()
                .map_err(|_| ModuleError::Infrastructure {
                    message: "hostname resolution failed".into(),
                })?
                .map(|address| address.ip())
                .collect::<Vec<_>>();
            if ips.is_empty() || ips.iter().any(is_non_public) {
                return Err(ModuleError::InvalidRequest {
                    message: "request resolves to a non-public address".into(),
                });
            }
            let mut builder = reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_millis(
                    timeout_ms
                        .saturating_sub(started.elapsed().as_millis() as u64)
                        .max(1),
                ))
                .redirect(reqwest::redirect::Policy::none())
                .resolve_to_addrs(
                    &host,
                    &ips.iter()
                        .map(|ip| std::net::SocketAddr::new(*ip, port))
                        .collect::<Vec<_>>(),
                );
            if let Some(session) = &session {
                builder = builder.cookie_provider(session.jar.clone());
            }
            let client = builder
                .build()
                .map_err(|error| ModuleError::Infrastructure {
                    message: format!("HTTP client setup failed: {error}"),
                })?;
            if let Some(session) = &session {
                cookie_names_sent.extend(session.sent_cookie_names(&current));
            }
            let response = client.get(current.clone()).send().map_err(|error| {
                ModuleError::Infrastructure {
                    message: format!("HTTP request failed: {}", error.without_url()),
                }
            })?;
            if let Some(session) = &mut session {
                cookie_names_accepted.extend(session.record(&current, response.headers())?);
            }
            if response.status().is_redirection() {
                if redirect_chain.len() >= max_redirects {
                    break response;
                }
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| ModuleError::InvalidRequest {
                        message: "redirect has no valid location".into(),
                    })?;
                let next = current
                    .join(location)
                    .map_err(|_| ModuleError::InvalidRequest {
                        message: "invalid redirect URL".into(),
                    })?;
                let mut safe_next = next.clone();
                safe_next.set_query(None);
                safe_next.set_fragment(None);
                redirect_chain.push(safe_next.to_string());
                current = next;
                continue;
            }
            break response;
        };
    let status = response.status().as_u16();
    let header_matches = allowed_headers
        .iter()
        .map(|(name, expected)| {
            expected.as_str().is_some_and(|expected| {
                response
                    .headers()
                    .get(name)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| value.contains(expected))
            })
        })
        .collect::<Vec<_>>();
    let mut body = Vec::new();
    response
        .take(max_body_bytes + 1)
        .read_to_end(&mut body)
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("HTTP response read failed: {error}"),
        })?;
    let body_truncated = body.len() as u64 > max_body_bytes;
    if body_truncated {
        body.truncate(max_body_bytes as usize);
    }
    let body_text = String::from_utf8_lossy(&body);
    let contains_match = contains.map(|needle| body_text.contains(needle));
    let mut safe_url = parsed;
    safe_url.set_query(None);
    safe_url.set_fragment(None);
    let result = HttpResult {
        status,
        effective_url: safe_url.as_str(),
        elapsed_ms: started.elapsed().as_millis(),
        body_bytes: body.len() as u64,
        body_truncated,
        contains_match,
        header_matches: header_matches.clone(),
        redirect_chain,
        cookie_names_sent: cookie_names_sent
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        cookie_names_accepted: cookie_names_accepted
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
    };
    let exit_code = if (200..300).contains(&status)
        && !body_truncated
        && contains_match != Some(false)
        && header_matches.iter().all(|matched| *matched)
    {
        0
    } else {
        1
    };
    Ok(Observation {
        exit_code,
        stdout: serde_json::to_string(&result).unwrap(),
        stderr: String::new(),
    })
}

fn is_non_public(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.octets()[0] == 0
                || ip.octets()[0] >= 224
        }
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_non_public(&IpAddr::V4(v4)))
        }
    }
}

fn integer_parameter(
    request: &TestRequest,
    name: &str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, ModuleError> {
    let Some(value) = request.parameters.get(name) else {
        return Ok(default);
    };
    value
        .as_u64()
        .filter(|value| (min..=max).contains(value))
        .ok_or_else(|| ModuleError::InvalidRequest {
            message: format!("{name} must be between {min} and {max}"),
        })
}
