use std::io::Read;
use thot_core::native_test::{ModuleError, TestRequest};

pub fn url(request: &TestRequest) -> Result<reqwest::Url, ModuleError> {
    let invalid = || ModuleError::InvalidRequest {
        message: "provide an absolute url, or base_url and an origin-relative path".into(),
    };
    let get = |name| {
        request
            .parameters
            .get(name)
            .and_then(|value| value.as_str())
    };
    match (get("url"), get("base_url"), get("path")) {
        (Some(url), None, None) => reqwest::Url::parse(url).map_err(|_| invalid()),
        (None, Some(base), Some(path))
            if path.starts_with('/') && !path.starts_with("//") && !path.contains('\\') =>
        {
            let base = reqwest::Url::parse(base).map_err(|_| invalid())?;
            let url = base.join(path).map_err(|_| invalid())?;
            if base.origin() != url.origin() {
                return Err(invalid());
            }
            Ok(url)
        }
        _ => Err(invalid()),
    }
}

pub fn collect(
    request: &TestRequest,
    mut response: reqwest::blocking::Response,
    preview_limit: u64,
    elapsed_ms: u128,
) -> Result<thot_core::native_test::Observation, ModuleError> {
    use serde_json::json;
    use std::{fs, path::Path};
    const BODY_LIMIT: u64 = 8 * 1024 * 1024;
    let io_error = |error: std::io::Error| ModuleError::Infrastructure {
        message: format!("response evidence collection failed: {error}"),
    };
    let headers: Vec<_> = response
        .headers()
        .iter()
        .map(|(name, value)| {
            let value = match name.as_str() {
                "set-cookie" | "cookie" | "authorization" | "proxy-authorization" => {
                    "[redacted]".into()
                }
                _ => String::from_utf8_lossy(value.as_bytes()),
            };
            (name.as_str().to_owned(), value.into_owned())
        })
        .collect();
    let status = response.status().as_u16();
    let mut body = Vec::new();
    response
        .by_ref()
        .take(BODY_LIMIT + 1)
        .read_to_end(&mut body)
        .map_err(io_error)?;
    if body.len() as u64 > BODY_LIMIT {
        return Err(ModuleError::Infrastructure {
            message: "response exceeds the 8 MiB artifact limit".into(),
        });
    }
    let root = request
        .output_dir
        .as_deref()
        .ok_or_else(|| ModuleError::Infrastructure {
            message: "response artifact directory unavailable".into(),
        })?;
    fs::write(Path::new(root).join("response.body"), &body).map_err(io_error)?;
    let metadata = json!({"status": status, "headers": headers, "elapsed_ms": elapsed_ms, "body_bytes": body.len()});
    fs::write(Path::new(root).join("response.json"), metadata.to_string()).map_err(io_error)?;
    let preview = &body[..body.len().min(preview_limit as usize)];
    let mut observation = metadata;
    observation["body"] = json!(String::from_utf8_lossy(preview));
    observation["body_truncated"] = json!(preview.len() != body.len());
    observation["json"] = serde_json::from_slice(preview).unwrap_or_default();
    Ok(thot_core::native_test::Observation {
        exit_code: 0,
        stdout: observation.to_string(),
        stderr: String::new(),
    })
}

pub fn allowed_hosts(
    request: &TestRequest,
    url: &reqwest::Url,
) -> Result<Vec<String>, ModuleError> {
    let invalid = || ModuleError::InvalidRequest {
        message: "allowed_hosts must contain hostnames".into(),
    };
    match request.parameters.get("allowed_hosts") {
        Some(value) => value
            .as_array()
            .ok_or_else(invalid)?
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_ascii_lowercase)
                    .ok_or_else(invalid)
            })
            .collect(),
        None if request.parameters.contains_key("base_url") => Ok(vec![
            url.host_str().ok_or_else(invalid)?.to_ascii_lowercase(),
        ]),
        None => Err(invalid()),
    }
}
