//! Native identity for bash/run. Uses the existing text observation ABI.
use std::{
    io::{self, Read},
    process::{Command, ExitCode, Stdio},
};

use thot_core::native_test::{ModuleError, Observation, TestRequest};
use thot_test_sdk::{TestContext, serve};

fn main() -> ExitCode {
    serve(run)
}

fn run(request: &TestRequest, _: &mut TestContext<'_>) -> Result<Observation, ModuleError> {
    let invalid = || ModuleError::InvalidRequest {
        message: "expected bash/run with a staged script and a list of literal text arguments"
            .into(),
    };
    if request.operation != "bash/run" || request.parameters.len() != 2 {
        return Err(invalid());
    }
    let script = request
        .parameters
        .get("script")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(invalid)?;
    let args = request
        .parameters
        .get("args")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(invalid)?;
    let args = args
        .iter()
        .map(|argument| argument.as_str().ok_or_else(invalid))
        .collect::<Result<Vec<_>, _>>()?;
    // The guest executor sets the locked student account, working directory and deadline.
    if unsafe { libc::geteuid() } != 1001 {
        return Err(infrastructure(
            "bash/run requires the guest student account",
        ));
    }
    if !std::path::Path::new(script).is_absolute() || !request.output_specs.is_empty() {
        return Err(invalid());
    }
    let mut child = Command::new("/bin/bash")
        .arg("--")
        .arg(script)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| infrastructure(&format!("cannot start Bash: {error}")))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (status, stdout, stderr) = std::thread::scope(|scope| {
        let output = scope.spawn(|| capture(stdout));
        let errors = scope.spawn(|| capture(stderr));
        (
            child.wait(),
            output.join().expect("stdout capture"),
            errors.join().expect("stderr capture"),
        )
    });
    let status = status.map_err(|error| infrastructure(&error.to_string()))?;
    let exit_code = status
        .code()
        .ok_or_else(|| infrastructure("Bash terminated without an exit status"))?;
    Ok(Observation {
        exit_code,
        stdout: stdout?,
        stderr: stderr?,
    })
}

fn capture(mut reader: impl Read) -> Result<String, ModuleError> {
    let mut bytes = Vec::new();
    // Reject observations that the current text ABI cannot represent faithfully.
    const TEXT_ABI_LIMIT: u64 = 16_384;
    (&mut reader)
        .take(TEXT_ABI_LIMIT + 1)
        .read_to_end(&mut bytes)
        .and_then(|_| io::copy(&mut reader, &mut io::sink()))
        .map_err(|error| infrastructure(&error.to_string()))?;
    if bytes.len() as u64 > TEXT_ABI_LIMIT {
        return Err(infrastructure(
            "Bash output exceeds the text ABI capture limit",
        ));
    }
    String::from_utf8(bytes).map_err(|_| infrastructure("Bash output needs binary-safe capture"))
}

fn infrastructure(message: &str) -> ModuleError {
    ModuleError::Infrastructure {
        message: message.to_owned(),
    }
}
