mod http_evidence;
use serde::Serialize;
use serde_json::Value;
use serde_json_path::JsonPath;
mod http_session;
use http_session::Session;
use std::{
    io::Read,
    net::{IpAddr, ToSocketAddrs},
    process::ExitCode,
    time::Instant,
};
use thot_core::native_test::{ModuleError, Observation, TestRequest};
use thot_test_sdk::{TestContext, serve};

const MAX_TIMEOUT_MS: u64 = 30_000;
const MAX_BODY_BYTES: u64 = 1_048_576;

#[derive(Serialize)]
struct RestResult {
    status: u16,
    effective_url: String,
    elapsed_ms: u128,
    body_truncated: bool,
    json_valid: bool,
    json: Option<Value>,
    assertions: Vec<bool>,
    headers: serde_json::Map<String, Value>,
    expected_status_match: Option<bool>,
    cookie_names_sent: Vec<String>,
    cookie_names_accepted: Vec<String>,
}

#[derive(serde::Deserialize)]
struct Assertion {
    path: String,
    #[serde(rename = "type")]
    value_type: Option<String>,
    equals: Option<Value>,
}

fn main() -> ExitCode {
    serve(run)
}

fn run(request: &TestRequest, _: &mut TestContext<'_>) -> Result<Observation, ModuleError> {
    if !matches!(
        request.operation.as_str(),
        "rest/request" | "rest/collect" | "rest/request_from_result"
    ) {
        return invalid("unsupported REST operation");
    }
    let mut parsed = http_evidence::url(request)?;
    let mut resolved_body = request.parameters.get("body").cloned();
    if let Some(selector) = request
        .parameters
        .get("value_selector")
        .and_then(Value::as_str)
    {
        let path =
            JsonPath::parse(selector).map_err(|_| invalid_error("invalid value_selector"))?;
        let document: Value = request
            .prior_results
            .first()
            .and_then(|result| result["stdout"].as_str())
            .and_then(|stdout| serde_json::from_str(stdout).ok())
            .ok_or_else(|| invalid_error("prior response evidence unavailable"))?;
        let value = path
            .query(&document)
            .exactly_one()
            .ok()
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty() && *value != "." && *value != "..")
            .ok_or_else(|| invalid_error("value_selector must select one nonempty identifier"))?;
        if let Some(field) = request
            .parameters
            .get("value_body_field")
            .and_then(Value::as_str)
        {
            resolved_body
                .as_mut()
                .and_then(Value::as_object_mut)
                .ok_or_else(|| invalid_error("value_body_field requires an object body"))?
                .insert(field.into(), Value::String(value.into()));
        } else {
            parsed
                .path_segments_mut()
                .map_err(|_| invalid_error("URL has no path segments"))?
                .pop_if_empty()
                .push(value);
        }
    }
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return invalid("url must use HTTP(S) and contain no credentials");
    }
    if let Some(query) = request.parameters.get("query") {
        let query = query
            .as_object()
            .ok_or_else(|| ModuleError::InvalidRequest {
                message: "query must be a JSON object".into(),
            })?;
        for (key, value) in query {
            parsed
                .query_pairs_mut()
                .append_pair(key, value.as_str().unwrap_or(&value.to_string()));
        }
    }
    let host = parsed.host_str().unwrap().to_ascii_lowercase();
    if !http_evidence::allowed_hosts(request, &parsed)?.contains(&host) {
        return invalid("request host is not approved");
    }
    let port = parsed.port_or_known_default().unwrap();
    if (parsed.scheme() == "http" && port != 80) || (parsed.scheme() == "https" && port != 443) {
        return invalid("request port is not approved");
    }
    let ips = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|_| ModuleError::Infrastructure {
            message: "hostname resolution failed".into(),
        })?
        .map(|address| address.ip())
        .collect::<Vec<_>>();
    if ips.is_empty() || ips.iter().any(is_non_public) {
        return invalid("request resolves to a non-public address");
    }
    let timeout = integer(request, "timeout_ms", 10_000, MAX_TIMEOUT_MS)?;
    let max_bytes = integer(request, "max_body_bytes", 65_536, MAX_BODY_BYTES)?;
    let method = match request
        .parameters
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET")
    {
        "GET" => reqwest::Method::GET,
        "HEAD" => reqwest::Method::HEAD,
        "POST" => reqwest::Method::POST,
        "PATCH" => reqwest::Method::PATCH,
        "DELETE" => reqwest::Method::DELETE,
        _ => return invalid("REST operation supports GET, HEAD, POST, PATCH and DELETE only"),
    };
    let body = resolved_body.as_ref();
    let body_format = request
        .parameters
        .get("body_format")
        .and_then(Value::as_str);
    if body.is_some() != body_format.is_some()
        || (body.is_some() && !matches!(method, reqwest::Method::POST | reqwest::Method::PATCH))
    {
        return invalid("a body and body_format must be supplied together, on POST or PATCH");
    }
    let form = if body_format == Some("form") {
        let fields =
            body.and_then(Value::as_object)
                .ok_or_else(|| ModuleError::InvalidRequest {
                    message: "form body must be an object".into(),
                })?;
        Some(
            fields
                .iter()
                .map(|(key, value)| {
                    let value = match value {
                        Value::String(value) => value.clone(),
                        Value::Number(_) | Value::Bool(_) => value.to_string(),
                        _ => {
                            return Err(ModuleError::InvalidRequest {
                                message: "form values must be strings, numbers or booleans".into(),
                            });
                        }
                    };
                    Ok((key.clone(), value))
                })
                .collect::<Result<Vec<_>, ModuleError>>()?,
        )
    } else {
        None
    };
    if body_format.is_some_and(|format| format != "json" && format != "form") {
        return invalid("body_format must be json or form");
    }
    if body.is_some_and(|value| value.to_string().len() > 65_536) {
        return invalid("request body exceeds 65536 bytes");
    }
    let session_requested = request.parameters.get("session").is_some();
    let mut session = match request.parameters.get("session") {
        None => None,
        Some(value) => Some(Session::open(
            request,
            value.as_str().ok_or_else(|| ModuleError::InvalidRequest {
                message: "session must be text".into(),
            })?,
        )?),
    };
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_millis(timeout))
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
    let started = Instant::now();
    let cookie_names_sent = session
        .as_ref()
        .map(|session| session.sent_cookie_names(&parsed))
        .unwrap_or_default();
    let mut builder = client.request(method.clone(), parsed.clone());
    if let Some(value) = request.parameters.get("host_header") {
        let value = value
            .as_str()
            .and_then(|v| v.parse::<reqwest::header::HeaderValue>().ok())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ModuleError::InvalidRequest {
                message: "host_header must be a nonempty valid HTTP header value".into(),
            })?;
        builder = builder.header(reqwest::header::HOST, value);
    }
    if let Some(body) = body {
        builder = match body_format {
            Some("json") => builder.json(body),
            Some("form") => builder.form(form.as_ref().unwrap()),
            _ => unreachable!(),
        };
    }
    let mut response = builder
        .send()
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("REST request failed: {}", error.without_url()),
        })?;
    let cookie_names_accepted = session
        .as_mut()
        .map(|session| session.record(&parsed, response.headers()))
        .transpose()?
        .unwrap_or_default();
    if request.operation != "rest/request" {
        return http_evidence::collect(request, response, max_bytes, started.elapsed().as_millis());
    }
    let status = response.status().as_u16();
    let expected_status = request
        .parameters
        .get("expected_status")
        .and_then(Value::as_u64)
        .map(|expected| expected == u64::from(status));
    let headers_to_capture = request
        .parameters
        .get("headers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut headers = serde_json::Map::new();
    for name in headers_to_capture.iter().filter_map(Value::as_str) {
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "set-cookie" | "cookie" | "authorization" | "www-authenticate" | "proxy-authenticate"
        ) {
            continue;
        }
        if let Some(value) = response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
        {
            headers.insert(name.to_owned(), Value::String(value.to_owned()));
        }
    }
    let mut bytes = Vec::new();
    response
        .by_ref()
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("REST response read failed: {error}"),
        })?;
    let truncated = bytes.len() as u64 > max_bytes;
    if truncated {
        bytes.truncate(max_bytes as usize);
    }
    let decoded = serde_json::from_slice::<Value>(&bytes).ok();
    let assertions = request
        .parameters
        .get("assert_json")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
        .iter()
        .map(|item| {
            let Ok(assertion) = serde_json::from_str::<Assertion>(item.as_str().unwrap_or(""))
            else {
                return false;
            };
            let Ok(path) = JsonPath::parse(&assertion.path) else {
                return false;
            };
            let Some(document) = decoded.as_ref() else {
                return false;
            };
            let selected = path.query(document).all();
            !selected.is_empty()
                && selected.iter().all(|value| {
                    assertion
                        .value_type
                        .as_ref()
                        .is_none_or(|kind| json_type(value) == kind)
                        && assertion
                            .equals
                            .as_ref()
                            .is_none_or(|expected| *value == expected)
                })
        })
        .collect::<Vec<_>>();
    let mut safe_url = parsed;
    safe_url.set_query(None);
    safe_url.set_fragment(None);
    let passed = expected_status.unwrap_or((200..300).contains(&status))
        && !truncated
        && (method == reqwest::Method::HEAD || decoded.is_some())
        && assertions.iter().all(|result| *result);
    let result = RestResult {
        status,
        effective_url: safe_url.to_string(),
        elapsed_ms: started.elapsed().as_millis(),
        body_truncated: truncated,
        json_valid: decoded.is_some(),
        json: if session_requested { None } else { decoded },
        assertions,
        headers,
        expected_status_match: expected_status,
        cookie_names_sent,
        cookie_names_accepted,
    };
    Ok(Observation {
        exit_code: if passed { 0 } else { 1 },
        stdout: serde_json::to_string(&result).unwrap(),
        stderr: String::new(),
    })
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
fn integer(request: &TestRequest, name: &str, default: u64, max: u64) -> Result<u64, ModuleError> {
    match request.parameters.get(name) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|value| (1..=max).contains(value))
            .ok_or_else(|| ModuleError::InvalidRequest {
                message: format!("{name} must be between 1 and {max}"),
            }),
    }
}
fn invalid<T>(message: &str) -> Result<T, ModuleError> {
    Err(ModuleError::InvalidRequest {
        message: message.into(),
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

fn invalid_error(message: &str) -> ModuleError {
    ModuleError::InvalidRequest {
        message: message.into(),
    }
}
