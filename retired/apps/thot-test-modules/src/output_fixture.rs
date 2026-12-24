//! Deterministic output producer used to qualify native ABI v2 artifact collection.
use std::{fs::OpenOptions, io::Write, path::PathBuf, process::ExitCode};
use thot_core::native_test::{ModuleError, Observation, TestRequest};
use thot_test_sdk::{TestContext, serve};

const OUTPUT_ROLE: &str = "fixture";
const OUTPUT_PATH: &str = "fixture.bin";
const MAX_FIXTURE_BYTES: u64 = 62 * 1024 * 1024;
const CHUNK_BYTES: usize = 1024 * 1024;

fn main() -> ExitCode {
    serve(run)
}

fn run(request: &TestRequest, _: &mut TestContext<'_>) -> Result<Observation, ModuleError> {
    if request.operation != "test/output_fixture" || request.output_specs.len() != 1 {
        return Err(ModuleError::InvalidRequest {
            message: "expected one output fixture declaration".into(),
        });
    }
    let size = request
        .parameters
        .get("size_bytes")
        .and_then(serde_json::Value::as_u64)
        .filter(|size| (1..=MAX_FIXTURE_BYTES).contains(size))
        .ok_or_else(|| ModuleError::InvalidRequest {
            message: format!("size_bytes must be between 1 and {MAX_FIXTURE_BYTES}"),
        })?;
    let output = &request.output_specs[0];
    if output.role != OUTPUT_ROLE
        || output.path != OUTPUT_PATH
        || !output.required
        || output.max_bytes > MAX_FIXTURE_BYTES
        || size > output.max_bytes
    {
        return Err(ModuleError::InvalidRequest {
            message: "fixture output declaration does not match the test contract".into(),
        });
    }
    let root = PathBuf::from(request.output_dir.as_deref().ok_or_else(|| {
        ModuleError::InvalidRequest {
            message: "ABI v2 request has no output directory".into(),
        }
    })?);
    let path = root.join(OUTPUT_PATH);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("cannot create output fixture: {error}"),
        })?;
    let chunk = [0xA5; CHUNK_BYTES];
    let mut remaining = size;
    while remaining > 0 {
        let count = remaining.min(CHUNK_BYTES as u64) as usize;
        file.write_all(&chunk[..count])
            .map_err(|error| ModuleError::Infrastructure {
                message: format!("cannot write output fixture: {error}"),
            })?;
        remaining -= count as u64;
    }
    file.sync_all()
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("cannot sync output fixture: {error}"),
        })?;
    Ok(Observation {
        exit_code: 0,
        stdout: format!("wrote {size} bytes to the declared fixture output"),
        stderr: String::new(),
    })
}
