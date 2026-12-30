//! Standalone REST requests built on the shared policy-checked HTTP transport.
use crate::http::{
    self, HttpRequest, HttpTransport, MAX_ARTIFACT_BYTES, ReqwestTransport, TransportError,
};
use reqwest::{
    Method, Url,
    header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use thot_test_sdk::standalone;

pub fn run_cli() -> std::process::ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let result = parse_and_run(&args, &mut ReqwestTransport);
    match result {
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

type Failure = http::Failure;
fn parse_and_run<T: HttpTransport>(
    args: &[String],
    transport: &mut T,
) -> Result<(u8, String, String), Failure> {
    let op = args
        .first()
        .ok_or((2, "invalid_invocation", "missing operation ID".into()))?
        .as_str();
    if !matches!(
        op,
        "rest/request" | "rest/collect" | "rest/request_from_result"
    ) {
        return Err((2, "invalid_invocation", "unsupported REST operation".into()));
    }
    let allowed = [
        "url",
        "base_url",
        "path",
        "allowed_hosts",
        "host_header",
        "method",
        "query",
        "headers",
        "timeout_ms",
        "max_body_bytes",
        "expected_status",
        "assert_json",
        "body",
        "body_format",
        "idempotency_key",
        "session",
        "session_dir",
        "output_dir",
        "result_value",
        "value_body_field",
    ];
    let parsed =
        standalone::named(&args[1..], &allowed).map_err(|e| (2, "invalid_invocation", e))?;
    for (name, values) in &parsed {
        if !matches!(name.as_str(), "allowed_hosts" | "headers" | "assert_json")
            && values.len() != 1
        {
            return Err((2, "invalid_invocation", format!("--{name} may appear once")));
        }
    }
    let one = |n: &str| parsed.get(n).and_then(|v| v.first()).map(String::as_str);
    let many = |n: &str| parsed.get(n).cloned().unwrap_or_default();
    let mut url = match (one("url"), one("base_url"), one("path")) {
        (Some(u), None, None) => {
            Url::parse(u).map_err(|_| (2, "invalid_invocation", "invalid URL".into()))?
        }
        // Without a path, the base URL is the complete address, used as written.
        (None, Some(b), None) => {
            Url::parse(b).map_err(|_| (2, "invalid_invocation", "invalid base_url".into()))?
        }
        (None, Some(b), Some(p))
            if p.starts_with('/') && !p.starts_with("//") && !p.contains('\\') =>
        {
            let base =
                Url::parse(b).map_err(|_| (2, "invalid_invocation", "invalid base_url".into()))?;
            let mut joined = base.clone();
            let prefix = base.path().trim_end_matches('/');
            joined.set_path(&format!("{prefix}/{}", p.trim_start_matches('/')));
            if joined.origin() != base.origin() {
                return Err((
                    2,
                    "invalid_invocation",
                    "path must remain origin-relative".into(),
                ));
            }
            joined
        }
        _ => {
            return Err((
                2,
                "invalid_invocation",
                "provide url, or base_url with an optional path starting with /".into(),
            ));
        }
    };
    let mut resolved_body: Option<Value> = one("body")
        .map(serde_json::from_str::<Value>)
        .transpose()
        .map_err(|_| (2, "invalid_invocation", "body must be JSON".into()))?;
    if op == "rest/request_from_result" {
        let value = one("result_value").ok_or((
            2,
            "invalid_invocation",
            "result_value is required".into(),
        ))?;
        if value.is_empty()
            || value == "."
            || value == ".."
            || value.contains('/')
            || value.contains('\\')
            || value.contains('\0')
        {
            return Err((
                2,
                "invalid_invocation",
                "result_value is not a safe path identifier".into(),
            ));
        }
        if let Some(field) = one("value_body_field") {
            let body = resolved_body.as_mut().ok_or((
                2,
                "invalid_invocation",
                "value_body_field requires a JSON object body".into(),
            ))?;
            let obj = body.as_object_mut().ok_or((
                2,
                "invalid_invocation",
                "value_body_field requires a JSON object body".into(),
            ))?;
            obj.insert(field.into(), Value::String(value.into()));
        } else {
            url.path_segments_mut()
                .map_err(|_| {
                    (
                        2,
                        "invalid_invocation",
                        "URL cannot accept a path segment".into(),
                    )
                })?
                .pop_if_empty()
                .push(value);
        }
    } else if one("result_value").is_some() {
        return Err((
            2,
            "invalid_invocation",
            "result_value is only valid for rest/request_from_result".into(),
        ));
    }
    http::validate_url_shape(&url)?;
    let host = url
        .host_str()
        .unwrap()
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    let allowed_hosts = if let Some(values) = parsed.get("allowed_hosts") {
        values
            .iter()
            .map(|v| http::normalize_allowed_host(v))
            .collect::<Result<Vec<_>, _>>()?
    } else if one("base_url").is_some() {
        vec![host.clone()]
    } else {
        return Err((
            2,
            "invalid_invocation",
            "allowed_hosts is required with url".into(),
        ));
    };
    if !allowed_hosts.contains(&host) {
        return Err((2, "policy_denied", "request host is not approved".into()));
    }
    if let Some(raw) = one("query") {
        let q: Value = serde_json::from_str(raw)
            .map_err(|_| (2, "invalid_invocation", "query must be JSON object".into()))?;
        let object =
            q.as_object()
                .ok_or((2, "invalid_invocation", "query must be JSON object".into()))?;
        for (k, v) in object {
            let value = match v {
                Value::String(s) => s.clone(),
                _ => v.to_string(),
            };
            url.query_pairs_mut().append_pair(k, &value);
        }
    }
    let method = match one("method").unwrap_or("GET") {
        "GET" => Method::GET,
        "HEAD" => Method::HEAD,
        "POST" => Method::POST,
        "PATCH" => Method::PATCH,
        "DELETE" => Method::DELETE,
        _ => {
            return Err((
                2,
                "invalid_invocation",
                "method must be GET, HEAD, POST, PATCH or DELETE".into(),
            ));
        }
    };
    let fmt = one("body_format");
    if resolved_body.is_some() != fmt.is_some()
        || resolved_body.is_some() && !matches!(method, Method::POST | Method::PATCH)
    {
        return Err((
            2,
            "invalid_invocation",
            "body and body_format must be supplied together, only for POST or PATCH".into(),
        ));
    }
    let body_bytes = match (resolved_body, fmt) {
        (Some(value), Some("json")) => serde_json::to_vec(&value)
            .map_err(|_| (2, "invalid_invocation", "invalid body".into()))?,
        (Some(Value::Object(map)), Some("form")) => {
            let mut pairs = Vec::new();
            for (k, v) in map {
                let val = match v {
                    Value::String(s) => s,
                    Value::Number(_) | Value::Bool(_) => v.to_string(),
                    _ => {
                        return Err((
                            2,
                            "invalid_invocation",
                            "form values must be strings, numbers or booleans".into(),
                        ));
                    }
                };
                pairs.push((k, val));
            }
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs)
                .finish()
                .into_bytes()
        }
        (None, None) => Vec::new(),
        _ => {
            return Err((
                2,
                "invalid_invocation",
                "body_format must be json or form".into(),
            ));
        }
    };
    if body_bytes.len() > 65536 {
        return Err((
            2,
            "invalid_invocation",
            "serialized body exceeds 65536 bytes".into(),
        ));
    }
    let timeout = number(one("timeout_ms"), 10000, 1, 30000, "timeout_ms")?;
    let preview = number(one("max_body_bytes"), 65536, 1, 1048576, "max_body_bytes")? as usize;
    let response_header_names = many("headers")
        .into_iter()
        .map(|name| {
            HeaderName::from_bytes(name.to_ascii_lowercase().as_bytes())
                .map(|name| name.to_string())
                .map_err(|_| {
                    (
                        2,
                        "invalid_invocation",
                        "headers must contain header names".into(),
                    )
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let idempotency_key = one("idempotency_key").map(str::to_owned);
    if idempotency_key.as_ref().is_some_and(|key| {
        key.is_empty() || key.len() > 128 || !key.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
    }) {
        return Err((
            2,
            "invalid_invocation",
            "idempotency_key must be 1-128 visible ASCII bytes".into(),
        ));
    }
    let headers = HeaderMap::new();
    let host_header = one("host_header")
        .map(http::validate_host_header)
        .transpose()?;
    let session = one("session");
    let session_dir = one("session_dir").map(PathBuf::from);
    if session.is_some() != session_dir.is_some() {
        return Err((
            2,
            "invalid_invocation",
            "session and session_dir are required together".into(),
        ));
    }
    let output = one("output_dir").map(PathBuf::from);
    if op != "rest/request" && output.is_none() {
        return Err((
            2,
            "invalid_invocation",
            "collection requires output_dir".into(),
        ));
    }
    execute(
        op,
        RequestOptions {
            url,
            allowed_hosts,
            method,
            headers,
            host_header,
            body: body_bytes,
            format: fmt.map(str::to_owned),
            timeout,
            preview,
            expected: one("expected_status")
                .map(|value| {
                    value.parse::<u16>().map_err(|_| {
                        (
                            2,
                            "invalid_invocation",
                            "expected_status must be between 0 and 65535".into(),
                        )
                    })
                })
                .transpose()?,
            assertions: many("assert_json"),
            response_header_names,
            idempotency_key,
            session_name: one("session").map(str::to_owned),
            session_dir,
            output,
        },
        transport,
    )
}
fn number(raw: Option<&str>, default: u64, min: u64, max: u64, n: &str) -> Result<u64, Failure> {
    let x = raw
        .map(|v| v.parse::<u64>())
        .transpose()
        .map_err(|_| (2, "invalid_invocation", format!("{n} must be an integer")))?
        .unwrap_or(default);
    if !(min..=max).contains(&x) {
        return Err((2, "invalid_invocation", format!("{n} outside bounds")));
    }
    Ok(x)
}
struct RequestOptions {
    url: Url,
    allowed_hosts: Vec<String>,
    method: Method,
    headers: HeaderMap,
    host_header: Option<HeaderValue>,
    body: Vec<u8>,
    format: Option<String>,
    timeout: u64,
    preview: usize,
    expected: Option<u16>,
    assertions: Vec<String>,
    response_header_names: Vec<String>,
    idempotency_key: Option<String>,
    session_name: Option<String>,
    session_dir: Option<PathBuf>,
    output: Option<PathBuf>,
}

fn execute<T: HttpTransport>(
    op: &str,
    options: RequestOptions,
    transport: &mut T,
) -> Result<(u8, String, String), Failure> {
    let RequestOptions {
        url,
        allowed_hosts,
        method,
        mut headers,
        host_header,
        mut body,
        format,
        timeout,
        preview,
        expected,
        assertions,
        response_header_names,
        idempotency_key,
        session_name,
        session_dir,
        output,
    } = options;
    let host = url
        .host_str()
        .unwrap_or_default()
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    if !allowed_hosts.contains(&host) {
        return Err((2, "policy_denied", "request host is not approved".into()));
    }
    if format.as_deref() == Some("json") {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    } else if format.as_deref() == Some("form") {
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
    }
    if let Some(key) = &idempotency_key {
        headers.insert(
            HeaderName::from_static("idempotency-key"),
            HeaderValue::from_str(key)
                .map_err(|_| (2, "invalid_invocation", "invalid idempotency_key".into()))?,
        );
    }
    let host_header = host_header;
    let mut session = match (session_name.as_deref(), session_dir.as_deref()) {
        (Some(n), Some(d)) => Some(
            http::http_session::Session::open(d, n).map_err(|e| (106, "session_unavailable", e))?,
        ),
        _ => None,
    };
    let started = Instant::now();
    let host = url
        .host_str()
        .unwrap()
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    let port = url.port_or_known_default().unwrap();
    let addresses = transport.resolve(&host, port).map_err(map)?;
    if addresses.is_empty() || addresses.iter().any(|a| http::is_non_public(&a.ip())) {
        return Err((
            2,
            "policy_denied",
            "request resolves to a non-public address".into(),
        ));
    }
    let cookie = session.as_ref().and_then(|s| s.cookie_header(&url));
    let sent = session
        .as_ref()
        .map(|s| s.cookie_names(&url))
        .unwrap_or_default();
    let mut response = match transport.send(HttpRequest {
        url: url.clone(),
        addresses,
        method,
        headers,
        body: if body.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut body))
        },
        host_header,
        cookie_header: cookie,
        timeout: Duration::from_millis(timeout),
        capture_limit: if op == "rest/request" {
            preview
        } else {
            MAX_ARTIFACT_BYTES
        },
    }) {
        Ok(response) => response,
        Err(TransportError::Timeout) => {
            let elapsed = started.elapsed().as_millis();
            return Ok((
                6,
                String::new(),
                format!("status: timeout\nelapsed_ms: {elapsed}\n"),
            ));
        }
        Err(error) => return Err(map(error)),
    };
    let accepted = session
        .as_mut()
        .map(|s| s.record(&url, &response.headers))
        .transpose()
        .map_err(|e| (106, "session_unavailable", e))?
        .unwrap_or_default();
    let elapsed = started.elapsed().as_millis();
    if op != "rest/request" && response.body.len() > MAX_ARTIFACT_BYTES {
        return Err((
            4,
            "measurement_failed",
            "REST response exceeds 8 MiB".into(),
        ));
    }
    let request_truncated = op == "rest/request" && response.body.len() > preview;
    if request_truncated {
        response.body.truncate(preview);
    }
    let parsed_json = (!request_truncated)
        .then(|| serde_json::from_slice::<Value>(&response.body).ok())
        .flatten();
    let json_valid = parsed_json.is_some();
    let document = parsed_json.unwrap_or(Value::Null);
    let expected_match = expected.map(|s| s == response.status);
    let assertion_results = assertions
        .iter()
        .map(|raw| assert_json(raw, &document))
        .collect::<Result<Vec<_>, _>>()?;
    let safe_headers = http::safe_headers(&response.headers, &url);
    let header_facts = safe_headers
        .iter()
        .filter(|h| {
            response_header_names
                .iter()
                .any(|name| h["name"] == name.as_str())
        })
        .cloned()
        .collect::<Vec<_>>();
    if op != "rest/request" {
        let meta = json!({"status":response.status,"headers":safe_headers,"effective_url":http::safe_url(&url),"elapsed_ms":elapsed,"body_bytes":response.body.len()});
        let mb = meta.to_string().into_bytes();
        if mb.len() > 1048576 {
            return Err((4, "measurement_failed", "metadata exceeds 1 MiB".into()));
        }
        let out = output.as_deref().unwrap();
        write_artifacts(out, &response.body, &mb)?;
        let prev = &response.body[..response.body.len().min(preview)];
        let obs = json!({"status":response.status,"effective_url":http::safe_url(&url),"elapsed_ms":elapsed,"body_bytes":response.body.len(),"body":String::from_utf8_lossy(prev),"body_truncated":prev.len()!=response.body.len(),"json_valid":json_valid,"json":document,"headers":header_facts,"cookie_names_sent":sent,"cookie_names_accepted":accepted});
        return Ok((0, format!("{obs}\n"), String::new()));
    }
    let obs = json!({"status":response.status,"effective_url":http::safe_url(&url),"elapsed_ms":elapsed,"body_bytes":response.body.len(),"body_truncated":request_truncated,"json_valid":json_valid,"json":document,"headers":header_facts,"expected_status_match":expected_match,"assertions":assertion_results,"cookie_names_sent":sent,"cookie_names_accepted":accepted});
    Ok((0, format!("{obs}\n"), String::new()))
}
fn map(e: TransportError) -> Failure {
    match e {
        TransportError::Timeout => (113, "timeout", "REST request timed out".into()),
        TransportError::Dns => (103, "dns_failure", "REST hostname resolution failed".into()),
        TransportError::Connect => (102, "network_unavailable", "REST connection failed".into()),
        TransportError::Other => (1, "measurement_failed", "REST transport failed".into()),
    }
}
fn assert_json(raw: &str, doc: &Value) -> Result<Value, Failure> {
    let v: Value = serde_json::from_str(raw)
        .map_err(|_| (2, "invalid_invocation", "assert_json must be JSON".into()))?;
    let path =
        v["path"]
            .as_str()
            .ok_or((2, "invalid_invocation", "assert_json requires path".into()))?;
    let target = path
        .strip_prefix("$.json.")
        .or_else(|| path.strip_prefix("$."))
        .ok_or((
            2,
            "invalid_invocation",
            "assert_json path must start with $.".into(),
        ))?;
    let value = lookup_path(doc, target);
    let type_ok = match v["type"].as_str() {
        None => true,
        Some("string") => value.is_some_and(Value::is_string),
        Some("number") => value.is_some_and(Value::is_number),
        Some("boolean") => value.is_some_and(Value::is_boolean),
        Some("object") => value.is_some_and(Value::is_object),
        Some("array") => value.is_some_and(Value::is_array),
        Some("null") => value.is_some_and(Value::is_null),
        _ => {
            return Err((
                2,
                "invalid_invocation",
                "unsupported assert_json type".into(),
            ));
        }
    };
    let equals = v
        .get("equals")
        .is_none_or(|expected| value == Some(expected));
    Ok(
        json!({"path":path,"exists":value.is_some(),"type_match":type_ok,"equals_match":equals,"matched":value.is_some()&&type_ok&&equals}),
    )
}
fn lookup_path<'a>(doc: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = doc;
    let mut index = 0;
    while index < path.len() {
        let start = index;
        while index < path.len()
            && (path.as_bytes()[index].is_ascii_alphanumeric() || path.as_bytes()[index] == b'_')
        {
            index += 1;
        }
        if start == index {
            return None;
        }
        current = current.get(&path[start..index])?;
        while index < path.len() && path.as_bytes()[index] == b'[' {
            index += 1;
            let start = index;
            while index < path.len() && path.as_bytes()[index].is_ascii_digit() {
                index += 1;
            }
            if start == index || index >= path.len() || path.as_bytes()[index] != b']' {
                return None;
            }
            let item = path[start..index].parse::<usize>().ok()?;
            index += 1;
            current = current.as_array()?.get(item)?;
        }
        if index < path.len() {
            if path.as_bytes()[index] != b'.' {
                return None;
            }
            index += 1;
        }
    }
    Some(current)
}
fn write_artifacts(dir: &std::path::Path, body: &[u8], meta: &[u8]) -> Result<(), Failure> {
    use std::io::Write;
    let b = standalone::create_output(dir, "response.body")
        .map_err(|e| (114, "output_failure", e.to_string()))?;
    if let Err(e) = (&b).write_all(body) {
        drop(b);
        let _ = std::fs::remove_file(dir.join("response.body"));
        return Err((114, "output_failure", e.to_string()));
    }
    let m = match standalone::create_output(dir, "response.json") {
        Ok(v) => v,
        Err(e) => {
            drop(b);
            let _ = std::fs::remove_file(dir.join("response.body"));
            return Err((114, "output_failure", e.to_string()));
        }
    };
    if let Err(e) = (&m).write_all(meta) {
        drop(m);
        drop(b);
        let _ = std::fs::remove_file(dir.join("response.body"));
        let _ = std::fs::remove_file(dir.join("response.json"));
        return Err((114, "output_failure", e.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpResponse;
    use std::{collections::VecDeque, net::SocketAddr};

    struct Fixture(
        VecDeque<Result<HttpResponse, TransportError>>,
        Vec<HttpRequest>,
    );
    impl HttpTransport for Fixture {
        fn resolve(&mut self, _host: &str, port: u16) -> Result<Vec<SocketAddr>, TransportError> {
            Ok(vec![SocketAddr::new("8.8.8.8".parse().unwrap(), port)])
        }
        fn send(&mut self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            self.1.push(request);
            self.0.pop_front().unwrap_or(Err(TransportError::Other))
        }
    }
    fn response(status: u16, body: &[u8]) -> HttpResponse {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", HeaderValue::from_static("application/json"));
        HttpResponse {
            status,
            headers,
            body: body.to_vec(),
        }
    }
    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn request_reports_application_status_assertions_and_selected_headers() {
        let mut fixture = Fixture(
            VecDeque::from([Ok(response(404, br#"{"items":[{"id":"p1"}]}"#))]),
            Vec::new(),
        );
        let (_, stdout, _) = parse_and_run(
            &args(&[
                "rest/request",
                "--base_url",
                "https://shop.example",
                "--path",
                "/api",
                "--headers",
                "content-type",
                "--idempotency_key",
                "stable-operation",
                "--expected_status",
                "200",
                "--assert_json",
                r#"{"path":"$.json.items[0].id","type":"string","equals":"p1"}"#,
            ]),
            &mut fixture,
        )
        .unwrap();
        let observation: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(observation["status"], 404);
        assert_eq!(observation["expected_status_match"], false);
        assert_eq!(observation["assertions"][0]["matched"], true);
        assert_eq!(observation["headers"][0]["name"], "content-type");
        assert_eq!(
            fixture.1[0].headers.get("idempotency-key").unwrap(),
            "stable-operation"
        );
    }

    #[test]
    fn base_url_without_path_is_requested_exactly_as_written() {
        for address in [
            "https://shop.example/prod/contact",
            "https://shop.example/Contact",
            "https://shop.example/contacto/",
        ] {
            let mut fixture = Fixture(VecDeque::from([Ok(response(200, b"{}"))]), Vec::new());
            let (_, stdout, _) = parse_and_run(
                &args(&["rest/request", "--base_url", address]),
                &mut fixture,
            )
            .unwrap();
            assert_eq!(fixture.1[0].url.as_str(), address);
            let observation: Value = serde_json::from_str(&stdout).unwrap();
            assert_eq!(observation["effective_url"], address);
        }
    }

    #[test]
    fn deferred_value_is_appended_as_one_encoded_path_segment() {
        let output = tempfile::tempdir().unwrap();
        let mut fixture = Fixture(VecDeque::from([Ok(response(200, b"{}"))]), Vec::new());
        parse_and_run(
            &args(&[
                "rest/request_from_result",
                "--base_url",
                "https://shop.example",
                "--path",
                "/products",
                "--result_value",
                "product 1",
                "--output_dir",
                output.path().to_str().unwrap(),
            ]),
            &mut fixture,
        )
        .unwrap();
        assert!(fixture.1[0].url.path().ends_with("product%201"));
    }

    #[test]
    fn rejects_dot_segments_and_supports_body_field_substitution() {
        let output = tempfile::tempdir().unwrap();
        let mut fixture = Fixture(VecDeque::from([Ok(response(201, b"{}"))]), Vec::new());
        let error = parse_and_run(
            &args(&[
                "rest/request_from_result",
                "--base_url",
                "https://shop.example",
                "--path",
                "/cart",
                "--result_value",
                "..",
            ]),
            &mut fixture,
        )
        .unwrap_err();
        assert_eq!(error.1, "invalid_invocation");
        parse_and_run(
            &args(&[
                "rest/request_from_result",
                "--base_url",
                "https://shop.example",
                "--path",
                "/cart",
                "--method",
                "POST",
                "--body_format",
                "json",
                "--body",
                r#"{"quantity":1}"#,
                "--value_body_field",
                "product_id",
                "--result_value",
                "p1",
                "--output_dir",
                output.path().to_str().unwrap(),
            ]),
            &mut fixture,
        )
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(fixture.1[0].body.as_ref().unwrap()).unwrap()["product_id"],
            "p1"
        );
    }

    #[test]
    fn rest_collect_writes_response_pair_and_distinguishes_invalid_json() {
        let output = tempfile::tempdir().unwrap();
        let mut fixture = Fixture(VecDeque::from([Ok(response(500, b"not json"))]), Vec::new());
        let (_, stdout, _) = parse_and_run(
            &args(&[
                "rest/collect",
                "--base_url",
                "https://shop.example",
                "--path",
                "/failure",
                "--output_dir",
                output.path().to_str().unwrap(),
            ]),
            &mut fixture,
        )
        .unwrap();
        assert!(output.path().join("response.body").is_file());
        assert!(output.path().join("response.json").is_file());
        let observation: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(observation["status"], 500);
        assert_eq!(observation["json_valid"], false);
    }

    #[test]
    fn query_and_form_body_are_encoded_and_bounded_after_substitution() {
        let mut fixture = Fixture(VecDeque::from([Ok(response(200, b"{}"))]), Vec::new());
        parse_and_run(
            &args(&[
                "rest/request",
                "--base_url",
                "https://shop.example",
                "--path",
                "/search",
                "--query",
                r#"{"q":"red watch","page":2}"#,
                "--method",
                "POST",
                "--body_format",
                "form",
                "--body",
                r#"{"name":"Ada Example","enabled":true}"#,
            ]),
            &mut fixture,
        )
        .unwrap();
        let request = &fixture.1[0];
        assert_eq!(request.url.query(), Some("page=2&q=red+watch"));
        assert_eq!(
            request.headers.get(CONTENT_TYPE).unwrap(),
            "application/x-www-form-urlencoded"
        );
        assert_eq!(
            request.body.as_deref(),
            Some(b"enabled=true&name=Ada+Example".as_slice())
        );

        let oversized = format!(r#"{{"value":"{}"}}"#, "x".repeat(65_537));
        let error = parse_and_run(
            &args(&[
                "rest/request_from_result",
                "--base_url",
                "https://shop.example",
                "--path",
                "/items",
                "--method",
                "POST",
                "--body_format",
                "json",
                "--body",
                &oversized,
                "--result_value",
                "id-1",
                "--value_body_field",
                "id",
                "--output_dir",
                tempfile::tempdir().unwrap().path().to_str().unwrap(),
            ]),
            &mut fixture,
        )
        .unwrap_err();
        assert_eq!(error.1, "invalid_invocation");
        assert_eq!(fixture.1.len(), 1);
    }

    #[test]
    fn rest_endpoint_timeout_uses_test_deadline_exit_code() {
        let mut fixture = Fixture(VecDeque::from([Err(TransportError::Timeout)]), Vec::new());
        let result = parse_and_run(
            &args(&[
                "rest/request",
                "--base_url",
                "https://shop.example",
                "--path",
                "/slow",
            ]),
            &mut fixture,
        )
        .unwrap();
        assert_eq!(result.0, 6);
        assert!(result.1.is_empty());
        let observation: Value = serde_yaml::from_str(&result.2).unwrap();
        assert_eq!(observation["status"], "timeout");
        assert!(observation["elapsed_ms"].as_u64().is_some());
    }

    #[test]
    fn request_preview_cap_does_not_parse_a_truncated_json_document() {
        let body = br#"{"json":{"items":[{"id":"long-product-identifier"}]}}"#;
        let mut fixture = Fixture(VecDeque::from([Ok(response(200, body))]), Vec::new());
        let (_, stdout, _) = parse_and_run(
            &args(&[
                "rest/request",
                "--base_url",
                "https://shop.example",
                "--path",
                "/catalog",
                "--max_body_bytes",
                "8",
            ]),
            &mut fixture,
        )
        .unwrap();
        let observation: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(observation["body_truncated"], true);
        assert_eq!(observation["json_valid"], false);
        assert_eq!(fixture.1[0].capture_limit, 8);
    }
}
