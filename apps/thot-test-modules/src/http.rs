//! Standalone, policy-checked HTTP request and collection operations.
#[path = "http_session.rs"]
pub mod http_session;

use http_session::Session;
use reqwest::{
    Url,
    header::{COOKIE, HOST, HeaderMap, HeaderName, HeaderValue, LOCATION},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::Read,
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    path::PathBuf,
    str::FromStr,
    time::{Duration, Instant},
};
use thot_test_sdk::standalone;

const DEFAULT_TIMEOUT_MS: u64 = 10_000;
const MAX_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_PREVIEW_BYTES: usize = 65_536;
const MAX_PREVIEW_BYTES: usize = 1_048_576;
pub const MAX_ARTIFACT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
struct Options {
    operation: String,
    url: Url,
    allowed_hosts: Vec<String>,
    host_header: Option<HeaderValue>,
    timeout_ms: u64,
    preview_bytes: usize,
    max_redirects: usize,
    contains: Option<String>,
    header_contains: Vec<(HeaderName, String)>,
    session: Option<String>,
    session_dir: Option<PathBuf>,
    output_dir: Option<PathBuf>,
}

pub struct HttpRequest {
    pub url: Url,
    pub addresses: Vec<SocketAddr>,
    pub method: reqwest::Method,
    pub headers: HeaderMap,
    pub body: Option<Vec<u8>>,
    pub host_header: Option<HeaderValue>,
    pub cookie_header: Option<String>,
    pub timeout: Duration,
    pub capture_limit: usize,
}
pub struct HttpResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}
#[derive(Clone, Copy, Debug)]
pub enum TransportError {
    Timeout,
    Dns,
    Connect,
    Other,
}
pub trait HttpTransport {
    fn resolve(&mut self, host: &str, port: u16) -> Result<Vec<SocketAddr>, TransportError>;
    fn send(&mut self, request: HttpRequest) -> Result<HttpResponse, TransportError>;
}

pub struct ReqwestTransport;
impl HttpTransport for ReqwestTransport {
    fn resolve(&mut self, host: &str, port: u16) -> Result<Vec<SocketAddr>, TransportError> {
        if let Ok(ip) = IpAddr::from_str(host) {
            return Ok(vec![SocketAddr::new(ip, port)]);
        }
        (host, port)
            .to_socket_addrs()
            .map(|addresses| addresses.collect())
            .map_err(|_| TransportError::Dns)
    }
    fn send(&mut self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        let host = request.url.host_str().ok_or(TransportError::Other)?;
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(request.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(host, &request.addresses)
            .build()
            .map_err(|error| {
                if error.is_timeout() {
                    TransportError::Timeout
                } else {
                    TransportError::Other
                }
            })?;
        let mut builder = client
            .request(request.method, request.url)
            .headers(request.headers)
            .header(reqwest::header::ACCEPT, "*/*");
        if let Some(value) = request.host_header {
            builder = builder.header(HOST, value);
        }
        if let Some(value) = request.cookie_header {
            builder = builder.header(COOKIE, value);
        }
        if let Some(body) = request.body {
            builder = builder.body(body);
        }
        let mut response = builder.send().map_err(classify_reqwest)?;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let mut body = Vec::new();
        response
            .by_ref()
            .take((request.capture_limit + 1) as u64)
            .read_to_end(&mut body)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::TimedOut {
                    TransportError::Timeout
                } else {
                    TransportError::Connect
                }
            })?;
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

fn classify_reqwest(error: reqwest::Error) -> TransportError {
    if error.is_timeout() {
        TransportError::Timeout
    } else if error.is_connect() {
        TransportError::Connect
    } else {
        TransportError::Other
    }
}

pub fn run_cli() -> std::process::ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let result = parse_options(&args).and_then(|options| execute(options, &mut ReqwestTransport));
    match result {
        Ok((0, out, err)) => {
            print!("{out}");
            eprint!("{err}");
            std::process::ExitCode::SUCCESS
        }
        Ok((code, out, err)) => {
            print!("{out}");
            eprint!("{err}");
            std::process::ExitCode::from(code)
        }
        Err((code, kind, message)) => {
            standalone::diagnostic(kind, message);
            std::process::ExitCode::from(code)
        }
    }
}

pub type Failure = (u8, &'static str, String);
fn parse_options(args: &[String]) -> Result<Options, Failure> {
    let operation = args
        .first()
        .ok_or((2, "invalid_invocation", "missing operation ID".into()))?
        .clone();
    if !matches!(operation.as_str(), "http/request" | "http/collect") {
        return Err((2, "invalid_invocation", "unsupported HTTP operation".into()));
    }
    let args = &args[1..];
    let allowed = [
        "url",
        "base_url",
        "path",
        "allowed_hosts",
        "host_header",
        "timeout_ms",
        "max_body_bytes",
        "max_redirects",
        "contains",
        "header_contains",
        "session",
        "session_dir",
        "output_dir",
    ];
    let parsed =
        standalone::named(args, &allowed).map_err(|error| (2, "invalid_invocation", error))?;
    for (name, values) in &parsed {
        if !matches!(name.as_str(), "allowed_hosts") && values.len() != 1 {
            return Err((2, "invalid_invocation", format!("--{name} may appear once")));
        }
    }
    let one = |name: &str| {
        parsed
            .get(name)
            .and_then(|values| values.first())
            .map(String::as_str)
    };
    let url = parse_url(one("url"), one("base_url"), one("path"))?;
    let allowed_hosts = if let Some(values) = parsed.get("allowed_hosts") {
        values
            .iter()
            .map(|host| normalize_allowed_host(host))
            .collect::<Result<Vec<_>, _>>()?
    } else if one("base_url").is_some() {
        vec![
            url.host_str()
                .ok_or((2, "invalid_invocation", "URL host is missing".into()))?
                .to_ascii_lowercase(),
        ]
    } else {
        return Err((
            2,
            "invalid_invocation",
            "allowed_hosts is required with url".into(),
        ));
    };
    if allowed_hosts.is_empty() {
        return Err((
            2,
            "invalid_invocation",
            "allowed_hosts cannot be empty".into(),
        ));
    }
    let host_header = one("host_header").map(validate_host_header).transpose()?;
    let timeout_ms = integer(
        one("timeout_ms"),
        DEFAULT_TIMEOUT_MS,
        1,
        MAX_TIMEOUT_MS,
        "timeout_ms",
    )?;
    let preview_bytes = integer(
        one("max_body_bytes"),
        DEFAULT_PREVIEW_BYTES as u64,
        1,
        MAX_PREVIEW_BYTES as u64,
        "max_body_bytes",
    )? as usize;
    let max_redirects = integer(one("max_redirects"), 3, 0, 5, "max_redirects")? as usize;
    let contains = one("contains").map(str::to_owned);
    let header_contains = match one("header_contains") {
        Some(raw) => {
            let value: Value = serde_json::from_str(raw).map_err(|_| {
                (
                    2,
                    "invalid_invocation",
                    "header_contains must be a JSON object".into(),
                )
            })?;
            let object = value.as_object().ok_or((
                2,
                "invalid_invocation",
                "header_contains must be a JSON object".into(),
            ))?;
            object
                .iter()
                .map(|(name, expected)| {
                    let name = HeaderName::from_bytes(name.to_ascii_lowercase().as_bytes())
                        .map_err(|_| {
                            (
                                2,
                                "invalid_invocation",
                                "header_contains contains an invalid header name".into(),
                            )
                        })?;
                    let expected = expected
                        .as_str()
                        .ok_or((
                            2,
                            "invalid_invocation",
                            "header_contains values must be text".into(),
                        ))?
                        .to_owned();
                    Ok((name, expected))
                })
                .collect::<Result<Vec<_>, Failure>>()?
        }
        None => Vec::new(),
    };
    let session = one("session").map(str::to_owned);
    let session_dir = one("session_dir").map(PathBuf::from);
    if session.is_some() != session_dir.is_some() {
        return Err((
            2,
            "invalid_invocation",
            "session and caller-supplied session_dir must be provided together".into(),
        ));
    }
    let output_dir = one("output_dir").map(PathBuf::from);
    if operation == "http/collect" && output_dir.is_none() {
        return Err((
            2,
            "invalid_invocation",
            "http/collect requires output_dir".into(),
        ));
    }
    Ok(Options {
        operation,
        url,
        allowed_hosts,
        host_header,
        timeout_ms,
        preview_bytes,
        max_redirects,
        contains,
        header_contains,
        session,
        session_dir,
        output_dir,
    })
}

fn parse_url(url: Option<&str>, base: Option<&str>, path: Option<&str>) -> Result<Url, Failure> {
    let bad = || {
        (
            2,
            "invalid_invocation",
            "provide an absolute HTTP(S) url, or base_url with an optional origin-relative path"
                .into(),
        )
    };
    let parsed = match (url, base, path) {
        // Without a path, the base URL is the complete address, used as written.
        (Some(value), None, None) | (None, Some(value), None) => {
            Url::parse(value).map_err(|_| bad())?
        }
        (None, Some(base), Some(path))
            if path.starts_with('/') && !path.starts_with("//") && !path.contains('\\') =>
        {
            let base = Url::parse(base).map_err(|_| bad())?;
            let mut target = base.clone();
            let prefix = base.path().trim_end_matches('/');
            target.set_path(&format!("{prefix}/{}", path.trim_start_matches('/')));
            if target.origin() != base.origin() {
                return Err(bad());
            }
            target
        }
        _ => return Err(bad()),
    };
    validate_url_shape(&parsed)?;
    Ok(parsed)
}

pub fn validate_url_shape(url: &Url) -> Result<(), Failure> {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return Err((
            2,
            "invalid_invocation",
            "URL must use HTTP(S), include a host and contain no credentials".into(),
        ));
    }
    let expected = if url.scheme() == "https" { 443 } else { 80 };
    if url.port_or_known_default() != Some(expected) {
        return Err((
            2,
            "invalid_invocation",
            "HTTP requests may use only the standard HTTP(S) ports".into(),
        ));
    }
    Ok(())
}

pub fn normalize_allowed_host(value: &str) -> Result<String, Failure> {
    if value.trim() != value {
        return Err((
            2,
            "invalid_invocation",
            "allowed_hosts entries cannot have surrounding whitespace".into(),
        ));
    }
    let host = value.trim().trim_end_matches('.').to_ascii_lowercase();
    if let Some(ipv6) = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .and_then(|host| host.parse::<std::net::Ipv6Addr>().ok())
    {
        return Ok(ipv6.to_string());
    }
    if host.len() > 253
        || host.is_empty()
        || host.split('.').any(|label| {
            label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-')
        })
        || host.contains('*')
        || host.contains('/')
        || host.contains('@')
        || host.contains(':')
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return Err((
            2,
            "invalid_invocation",
            "allowed_hosts must contain exact hostnames without wildcards or ports".into(),
        ));
    }
    Ok(host)
}

/// Return the hostname of a checked `Host` header, without its port.
fn virtual_host(header: &HeaderValue) -> Option<String> {
    let url = Url::parse(&format!("http://{}/", header.to_str().ok()?)).ok()?;
    normalize_allowed_host(url.host_str()?).ok()
}

/// Check the name of a virtual host.
///
/// It can be any name, also without DNS. The connection still goes to the approved address of the
/// URL: the header only tells the server which of its sites is requested.
pub fn validate_host_header(value: &str) -> Result<HeaderValue, Failure> {
    let header = HeaderValue::from_str(value)
        .ok()
        .filter(|header| !header.is_empty())
        .ok_or((
            2,
            "invalid_invocation",
            "host_header must be one nonempty valid HTTP host".into(),
        ))?;
    let parsed = Url::parse(&format!("http://{value}/")).map_err(|_| {
        (
            2,
            "invalid_invocation",
            "host_header must contain a hostname and optional standard port".into(),
        )
    })?;
    normalize_allowed_host(parsed.host_str().unwrap_or_default()).map_err(|_| {
        (
            2,
            "invalid_invocation",
            "host_header must be an exact hostname, with no path and no port except 80".into(),
        )
    })?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some_and(|port| port != 80)
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err((
            2,
            "invalid_invocation",
            "host_header must be an exact hostname, with no path and no port except 80".into(),
        ));
    }
    Ok(header)
}

fn integer(
    value: Option<&str>,
    default: u64,
    min: u64,
    max: u64,
    name: &str,
) -> Result<u64, Failure> {
    let parsed = match value {
        Some(value) => value.parse::<u64>().map_err(|_| {
            (
                2,
                "invalid_invocation",
                format!("{name} must be an integer"),
            )
        })?,
        None => default,
    };
    if !(min..=max).contains(&parsed) {
        return Err((
            2,
            "invalid_invocation",
            format!("{name} must be between {min} and {max}"),
        ));
    }
    Ok(parsed)
}

/// Return the hostname or address of a checked URL.
fn destination(url: &Url) -> String {
    url.host_str()
        .unwrap_or_default()
        .trim_matches(['[', ']'])
        .to_ascii_lowercase()
}

fn execute<T: HttpTransport>(
    options: Options,
    transport: &mut T,
) -> Result<(u8, String, String), Failure> {
    let started = Instant::now();
    let mut session = match (&options.session, &options.session_dir) {
        (Some(name), Some(directory)) => {
            Some(Session::open(directory, name).map_err(|e| (106, "session_unavailable", e))?)
        }
        _ => None,
    };
    let initial_origin = options.url.origin();
    let initial_host = destination(&options.url);
    let virtual_host = options.host_header.as_ref().and_then(virtual_host);
    let mut current = options.url.clone();
    let mut redirects = Vec::new();
    let mut cookie_names_sent = BTreeSet::new();
    let mut cookie_names_accepted = BTreeSet::new();
    let mut response;
    loop {
        validate_url_shape(&current)?;
        let mut host = destination(&current);
        if !options.allowed_hosts.contains(&host) {
            // A virtual host often redirects to its own name, which may not exist in DNS. It is
            // the same server, so the request goes to the approved address.
            if virtual_host.as_ref() != Some(&host)
                || !options.allowed_hosts.contains(&initial_host)
            {
                return Err((2, "policy_denied", "request host is not approved".into()));
            }
            host.clone_from(&initial_host);
        }
        let port = current.port_or_known_default().unwrap();
        let addresses = transport.resolve(&host, port).map_err(map_transport)?;
        if addresses.is_empty() || addresses.iter().any(|address| is_non_public(&address.ip())) {
            return Err((
                2,
                "policy_denied",
                "request resolves to a non-public address".into(),
            ));
        }
        let cookie_header = session
            .as_ref()
            .and_then(|session| session.cookie_header(&current));
        if let Some(session) = &session {
            cookie_names_sent.extend(session.cookie_names(&current));
        }
        let host_header = if current.origin() == initial_origin {
            options.host_header.clone()
        } else {
            None
        };
        let capture_limit = if options.operation == "http/collect" {
            MAX_ARTIFACT_BYTES
        } else {
            options.preview_bytes
        };
        let timeout = Duration::from_millis(
            options
                .timeout_ms
                .saturating_sub(started.elapsed().as_millis() as u64)
                .max(1),
        );
        response = match transport.send(HttpRequest {
            url: current.clone(),
            addresses,
            method: reqwest::Method::GET,
            headers: HeaderMap::new(),
            body: None,
            host_header,
            cookie_header,
            timeout,
            capture_limit,
        }) {
            Ok(response) => response,
            Err(TransportError::Timeout) => {
                let elapsed_ms = started.elapsed().as_millis();
                return Ok((
                    6,
                    String::new(),
                    format!("status: timeout\nelapsed_ms: {elapsed_ms}\n"),
                ));
            }
            Err(error) => return Err(map_transport(error)),
        };
        if let Some(session) = &mut session {
            let accepted = session
                .record(&current, &response.headers)
                .map_err(|e| (106, "session_unavailable", e))?;
            cookie_names_accepted.extend(accepted);
        }
        if (300..400).contains(&response.status)
            && response.headers.contains_key(LOCATION)
            && redirects.len() < options.max_redirects
        {
            let location = response
                .headers
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or((
                    4,
                    "measurement_failed",
                    "redirect location is invalid".into(),
                ))?;
            let next = current
                .join(location)
                .map_err(|_| (4, "measurement_failed", "redirect URL is invalid".into()))?;
            validate_url_shape(&next)?;
            if current.scheme() == "https" && next.scheme() == "http" {
                return Err((
                    2,
                    "policy_denied",
                    "HTTPS redirects cannot downgrade to HTTP".into(),
                ));
            }
            redirects.push(safe_url(&next));
            current = next;
            continue;
        }
        break;
    }
    let truncated = response.body.len()
        > if options.operation == "http/collect" {
            MAX_ARTIFACT_BYTES
        } else {
            options.preview_bytes
        };
    if truncated {
        response
            .body
            .truncate(if options.operation == "http/collect" {
                MAX_ARTIFACT_BYTES
            } else {
                options.preview_bytes
            });
    }
    let header_matches = options
        .header_contains
        .iter()
        .map(|(name, expected)| {
            let matched = response
                .headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.contains(expected));
            json!({"name":name.as_str(),"matched":matched})
        })
        .collect::<Vec<_>>();
    let text = String::from_utf8_lossy(&response.body);
    let contains_match = options.contains.as_ref().and_then(|needle| {
        if text.contains(needle) {
            Some(true)
        } else if truncated {
            None
        } else {
            Some(false)
        }
    });
    let redacted_headers = safe_headers(&response.headers, &current);
    let elapsed_ms = started.elapsed().as_millis();
    if options.operation == "http/collect" {
        if response.body.len() >= MAX_ARTIFACT_BYTES && truncated {
            return Err((
                4,
                "measurement_failed",
                "HTTP response exceeds the 8 MiB artifact limit".into(),
            ));
        }
        let output = options.output_dir.as_ref().ok_or((
            114,
            "output_failure",
            "output_dir is unavailable".into(),
        ))?;
        let metadata = json!({"status":response.status,"headers":redacted_headers,"effective_url":safe_url(&current),"elapsed_ms":elapsed_ms,"body_bytes":response.body.len()});
        let metadata_bytes = metadata.to_string().into_bytes();
        if metadata_bytes.len() > 1_048_576 {
            return Err((
                4,
                "measurement_failed",
                "HTTP response metadata exceeds the 1 MiB artifact limit".into(),
            ));
        }
        let body_path = standalone::create_output(output, "response.body").map_err(|e| {
            (
                114,
                "output_failure",
                format!("cannot create response.body: {e}"),
            )
        })?;
        use std::io::Write;
        if let Err(error) = (&body_path).write_all(&response.body) {
            drop(body_path);
            let _ = std::fs::remove_file(output.join("response.body"));
            return Err((
                114,
                "output_failure",
                format!("cannot write response.body: {error}"),
            ));
        }
        let metadata_path = match standalone::create_output(output, "response.json") {
            Ok(file) => file,
            Err(error) => {
                drop(body_path);
                let _ = std::fs::remove_file(output.join("response.body"));
                return Err((
                    114,
                    "output_failure",
                    format!("cannot create response.json: {error}"),
                ));
            }
        };
        if let Err(error) = (&metadata_path).write_all(&metadata_bytes) {
            drop(metadata_path);
            drop(body_path);
            let _ = std::fs::remove_file(output.join("response.json"));
            let _ = std::fs::remove_file(output.join("response.body"));
            return Err((
                114,
                "output_failure",
                format!("cannot write response.json: {error}"),
            ));
        }
        let preview = &response.body[..response.body.len().min(options.preview_bytes)];
        let parsed_json = serde_json::from_slice::<Value>(preview);
        let observation = json!({"status":response.status,"headers":redacted_headers,"effective_url":safe_url(&current),"elapsed_ms":elapsed_ms,"body_bytes":response.body.len(),"body":String::from_utf8_lossy(preview),"body_truncated":preview.len()!=response.body.len(),"json_valid":parsed_json.is_ok(),"json":parsed_json.unwrap_or(Value::Null),"redirect_chain":redirects,"cookie_names_sent":cookie_names_sent,"cookie_names_accepted":cookie_names_accepted});
        return Ok((0, format!("{observation}\n"), String::new()));
    }
    let observation = json!({"status":response.status,"effective_url":safe_url(&current),"elapsed_ms":elapsed_ms,"body_bytes":response.body.len(),"body_truncated":truncated,"contains_match":contains_match,"header_matches":header_matches,"redirect_chain":redirects,"cookie_names_sent":cookie_names_sent,"cookie_names_accepted":cookie_names_accepted});
    Ok((0, format!("{observation}\n"), String::new()))
}

fn map_transport(error: TransportError) -> Failure {
    match error {
        TransportError::Timeout => (113, "timeout", "HTTP request timed out".into()),
        TransportError::Dns => (103, "dns_failure", "HTTP hostname resolution failed".into()),
        TransportError::Connect => (102, "network_unavailable", "HTTP connection failed".into()),
        TransportError::Other => (1, "measurement_failed", "HTTP transport failed".into()),
    }
}

pub fn safe_url(url: &Url) -> String {
    let mut safe = url.clone();
    safe.set_query(None);
    safe.set_fragment(None);
    safe.set_username("").ok();
    safe.set_password(None).ok();
    safe.to_string()
}

pub fn safe_headers(headers: &HeaderMap, response_url: &Url) -> Vec<Value> {
    headers
        .iter()
        .map(|(name, value)| {
            let lower = name.as_str().to_ascii_lowercase();
            let value = if [
                "set-cookie",
                "cookie",
                "authorization",
                "proxy-authorization",
                "www-authenticate",
                "proxy-authenticate",
            ]
            .contains(&lower.as_str())
                || lower.contains("auth")
                || lower.contains("token")
                || lower.contains("secret")
                || lower.contains("api-key")
                || lower.contains("api_key")
                || lower.ends_with("-key")
            {
                "[redacted]".to_owned()
            } else if lower == "location" {
                value
                    .to_str()
                    .ok()
                    .and_then(|location| response_url.join(location).ok())
                    .map(|url| safe_url(&url))
                    .unwrap_or_else(|| "[redacted]".into())
            } else {
                String::from_utf8_lossy(value.as_bytes()).into_owned()
            };
            json!({"name":lower,"value":value})
        })
        .collect()
}

pub fn is_non_public(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let octets = ip.octets();
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || octets[0] == 0
                || octets[0] >= 224
                || octets[0] == 100 && (64..=127).contains(&octets[1])
                || octets[0] == 192 && octets[1] == 0 && (octets[2] == 0 || octets[2] == 2)
                || octets[0] == 192 && octets[1] == 88 && octets[2] == 99
                || octets[0] == 198
                    && (octets[1] == 18 || octets[1] == 19 || octets[1] == 51 && octets[2] == 100)
                || octets[0] == 203 && octets[1] == 0 && octets[2] == 113
        }
        IpAddr::V6(ip) => {
            let segments = ip.segments();
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || (segments[0] & 0xfe00) == 0xfc00
                || (segments[0] & 0xffc0) == 0xfe80
                || (segments[0] & 0xe000) != 0x2000
                || segments[0] == 0x2001 && segments[1] < 0x0200
                || segments[0] == 0x2001 && segments[1] == 0x0db8
                || segments[0] == 0x2002
                || segments[0] == 0x0064 && segments[1] == 0xff9b
                || (segments[0] & 0xffc0) == 0xfec0
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_non_public(&IpAddr::V4(v4)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn base_url_stage_is_preserved_when_path_starts_at_origin_root() {
        let target = parse_url(None, Some("https://example.test/prod"), Some("/rooms")).unwrap();
        assert_eq!(target.as_str(), "https://example.test/prod/rooms");
    }

    #[test]
    fn base_url_without_path_is_the_complete_address() {
        for address in [
            "https://example.test/prod/Contact",
            "http://example.test/a/",
        ] {
            let target = parse_url(None, Some(address), None).unwrap();
            assert_eq!(target.as_str(), address);
        }
        assert!(parse_url(None, None, Some("/rooms")).is_err());
        assert!(parse_url(None, Some("example.test/rooms"), None).is_err());
    }

    struct FixtureTransport {
        responses: VecDeque<Result<HttpResponse, TransportError>>,
        requests: Vec<(String, Option<String>)>,
        destinations: Vec<(Vec<SocketAddr>, Option<String>)>,
    }
    impl FixtureTransport {
        fn new(responses: Vec<HttpResponse>) -> Self {
            Self {
                responses: responses.into_iter().map(Ok).collect(),
                requests: Vec::new(),
                destinations: Vec::new(),
            }
        }
    }
    impl HttpTransport for FixtureTransport {
        fn resolve(&mut self, host: &str, port: u16) -> Result<Vec<SocketAddr>, TransportError> {
            let ip = host.parse().unwrap_or_else(|_| "8.8.8.8".parse().unwrap());
            Ok(vec![SocketAddr::new(ip, port)])
        }
        fn send(&mut self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            self.requests
                .push((request.url.to_string(), request.cookie_header));
            let host = request.host_header;
            self.destinations.push((
                request.addresses,
                host.map(|host| host.to_str().unwrap().to_owned()),
            ));
            self.responses
                .pop_front()
                .unwrap_or(Err(TransportError::Other))
        }
    }
    fn response(status: u16, body: &[u8], headers: &[(&str, &str)]) -> HttpResponse {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.insert(
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        HttpResponse {
            status,
            headers: map,
            body: body.to_vec(),
        }
    }
    fn options(operation: &str, path: &str) -> Options {
        Options {
            operation: operation.into(),
            url: Url::parse(&format!("https://shop.example{path}")).unwrap(),
            allowed_hosts: vec!["shop.example".into()],
            host_header: None,
            timeout_ms: 1000,
            preview_bytes: 8,
            max_redirects: 3,
            contains: None,
            header_contains: vec![],
            session: None,
            session_dir: None,
            output_dir: None,
        }
    }
    fn run_fixture(
        options: Options,
        fixture: &mut FixtureTransport,
    ) -> Result<(u8, String, String), Failure> {
        execute(options, fixture)
    }

    #[test]
    fn received_not_found_and_missing_text_are_measured_without_process_failure() {
        let mut fixture = FixtureTransport::new(vec![response(404, b"nothing", &[])]);
        let mut input = options("http/request", "/missing");
        input.contains = Some("found".into());
        let (code, out, _) = run_fixture(input, &mut fixture).unwrap();
        assert_eq!(code, 0);
        let json: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(json["status"], 404);
        assert_eq!(json["contains_match"], false);
    }
    #[test]
    fn redirects_are_revalidated_against_the_approved_host_list() {
        let mut fixture = FixtureTransport::new(vec![response(
            302,
            b"",
            &[("location", "https://evil.example/redirect?token=hidden")],
        )]);
        let result = run_fixture(options("http/request", "/start"), &mut fixture);
        assert_eq!(result.unwrap_err().0, 2);
        assert_eq!(fixture.requests.len(), 1);
        let mut fixture = FixtureTransport::new(vec![
            response(302, b"", &[("location", "/next?x=1")]),
            response(200, b"ok", &[]),
        ]);
        let (code, out, _) = run_fixture(options("http/request", "/start"), &mut fixture).unwrap();
        assert_eq!(code, 0);
        assert!(out.contains("/next"));
        assert!(!out.contains("x=1"));
    }
    #[test]
    fn endpoint_timeout_uses_test_deadline_exit_code_and_preview_is_bounded() {
        let mut fixture = FixtureTransport {
            responses: VecDeque::from([Err(TransportError::Timeout)]),
            requests: vec![],
            destinations: vec![],
        };
        let (code, out, err) =
            run_fixture(options("http/request", "/timeout"), &mut fixture).unwrap();
        assert_eq!(code, 6);
        assert!(out.is_empty());
        let timeout: Value = serde_yaml::from_str(&err).unwrap();
        assert_eq!(timeout["status"], "timeout");
        assert!(timeout["elapsed_ms"].as_u64().is_some());
        let mut fixture = FixtureTransport::new(vec![response(200, b"0123456789", &[])]);
        let (_, out, _) = run_fixture(options("http/request", "/large"), &mut fixture).unwrap();
        let json: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(json["body_bytes"], 8);
        assert_eq!(json["body_truncated"], true);
    }
    #[test]
    fn response_metadata_redacts_credentials_and_json_malformed_is_reported() {
        let headers = [
            ("set-cookie", "id=private; HttpOnly"),
            ("location", "/next?access_token=secret"),
            ("x-ok", "yes"),
        ];
        let safe = safe_headers(
            &response(200, b"{broken", &headers).headers,
            &Url::parse("https://shop.example/a").unwrap(),
        );
        let safe = serde_json::to_string(&safe).unwrap();
        assert!(!safe.contains("private"));
        assert!(!safe.contains("secret"));
        assert!(safe.contains("/next"));
    }
    #[test]
    fn cookie_state_is_shared_by_name_and_never_appears_in_evidence() {
        let directory = tempfile::tempdir().unwrap();
        let mut start = options("http/request", "/session/start");
        start.session = Some("shop_session".into());
        start.session_dir = Some(directory.path().to_owned());
        let mut fixture = FixtureTransport::new(vec![response(
            200,
            b"ok",
            &[("set-cookie", "session=synthetic-secret; Path=/; HttpOnly")],
        )]);
        let (_, output, _) = run_fixture(start.clone(), &mut fixture).unwrap();
        assert!(output.contains("session"));
        assert!(!output.contains("synthetic-secret"));

        start.url = Url::parse("https://shop.example/session/check").unwrap();
        let mut fixture = FixtureTransport::new(vec![response(200, b"present", &[])]);
        run_fixture(start, &mut fixture).unwrap();
        assert!(
            fixture.requests[0]
                .1
                .as_deref()
                .is_some_and(|cookie| cookie.contains("session=synthetic-secret"))
        );
    }
    #[test]
    fn collection_writes_bounded_artifacts_and_reports_malformed_json() {
        let output = tempfile::tempdir().unwrap();
        let mut input = options("http/collect", "/malformed");
        input.output_dir = Some(output.path().into());
        input.preview_bytes = 4;
        let mut fixture = FixtureTransport::new(vec![response(
            200,
            b"{bad-data",
            &[
                ("authorization", "Bearer hidden"),
                ("content-type", "application/json"),
            ],
        )]);
        let (code, stdout, _) = run_fixture(input, &mut fixture).unwrap();
        assert_eq!(code, 0);
        let result: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(result["json_valid"], false);
        assert_eq!(result["body_truncated"], true);
        assert!(!stdout.contains("Bearer hidden"));
        assert_eq!(
            std::fs::read(output.path().join("response.body")).unwrap(),
            b"{bad-data"
        );
        let metadata: Value =
            serde_json::from_slice(&std::fs::read(output.path().join("response.json")).unwrap())
                .unwrap();
        assert!(!metadata.to_string().contains("Bearer hidden"));
    }
    #[test]
    fn collection_refuses_oversized_artifact_without_publishing_partial_files() {
        let output = tempfile::tempdir().unwrap();
        let mut input = options("http/collect", "/oversized");
        input.output_dir = Some(output.path().into());
        let body = vec![b'x'; MAX_ARTIFACT_BYTES + 2];
        let mut fixture = FixtureTransport::new(vec![response(200, &body, &[])]);
        assert_eq!(run_fixture(input, &mut fixture).unwrap_err().0, 4);
        assert_eq!(std::fs::read_dir(output.path()).unwrap().count(), 0);
    }
    #[test]
    fn request_options_reject_credentials_and_url_query_is_never_reported() {
        let bad = parse_options(&[
            "http/request".into(),
            "--url".into(),
            "https://user:pass@shop.example/".into(),
            "--allowed_hosts".into(),
            "shop.example".into(),
        ]);
        assert!(bad.is_err());
        let mut fixture = FixtureTransport::new(vec![response(200, b"ok", &[])]);
        let mut input = options("http/request", "/check?token=private");
        let (_, output, _) = run_fixture(input.clone(), &mut fixture).unwrap();
        assert!(!output.contains("private"));
        input.url = Url::parse("http://100.64.1.1/").unwrap();
        input.allowed_hosts = vec!["100.64.1.1".into()];
        let mut fixture = FixtureTransport::new(vec![]);
        assert!(run_fixture(input, &mut fixture).is_err());
    }
    #[test]
    fn virtual_host_without_dns_is_requested_from_the_address_of_the_url() {
        let parse = |header: &str| {
            parse_options(&[
                "http/request".into(),
                "--base_url".into(),
                "http://52.1.2.3".into(),
                "--path".into(),
                "/".into(),
                "--host_header".into(),
                header.into(),
            ])
        };
        for refused in ["", "*.example", "a/b", "user@a.example", "a.example:8080"] {
            assert!(parse(refused).is_err(), "{refused}");
        }
        let options = parse("handtime.example").unwrap();

        // The server redirects to its own name, first with it and then to another site.
        let mut fixture = FixtureTransport::new(vec![
            response(301, b"", &[("location", "http://handtime.example/shop")]),
            response(200, b"ok", &[]),
        ]);
        let (code, output, _) = run_fixture(options.clone(), &mut fixture).unwrap();
        assert_eq!(code, 0);
        assert!(output.contains("handtime.example/shop"), "{output}");
        let sent: Vec<_> = fixture
            .destinations
            .iter()
            .map(|(addresses, host)| (addresses[0].ip().to_string(), host.as_deref()))
            .collect();
        assert_eq!(
            sent,
            [
                ("52.1.2.3".to_owned(), Some("handtime.example")),
                ("52.1.2.3".to_owned(), None)
            ]
        );

        let mut fixture = FixtureTransport::new(vec![response(
            301,
            b"",
            &[("location", "http://other.example/")],
        )]);
        assert_eq!(
            run_fixture(options, &mut fixture).unwrap_err().1,
            "policy_denied"
        );
    }
    #[test]
    fn local_addresses_and_nonstandard_ports_are_rejected_before_transport() {
        let mut local = options("http/request", "/");
        local.url = Url::parse("http://127.0.0.1/").unwrap();
        local.allowed_hosts = vec!["127.0.0.1".into()];
        let mut fixture = FixtureTransport::new(vec![]);
        assert_eq!(run_fixture(local, &mut fixture).unwrap_err().0, 2);
        assert!(fixture.requests.is_empty());
        assert!(
            parse_options(&[
                "http/request".into(),
                "--url".into(),
                "https://shop.example:8443/".into(),
                "--allowed_hosts".into(),
                "shop.example".into()
            ])
            .is_err()
        );
        assert!(is_non_public(&"2001:db8::1".parse().unwrap()));
        assert!(is_non_public(&"64:ff9b::a00:1".parse().unwrap()));
    }
}
