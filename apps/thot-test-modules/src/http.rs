use serde::Serialize;
use std::{io::Read, process::ExitCode, time::Instant};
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
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_millis(timeout_ms))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("HTTP client setup failed: {error}"),
        })?;
    let started = Instant::now();
    let response =
        client
            .get(parsed.clone())
            .send()
            .map_err(|error| ModuleError::Infrastructure {
                message: format!("HTTP request failed: {}", error.without_url()),
            })?;
    let status = response.status().as_u16();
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
    };
    let exit_code =
        if (200..300).contains(&status) && !body_truncated && contains_match != Some(false) {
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
