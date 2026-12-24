//! Binary-safe Bash observation adapter for the native SDK.
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    process::{Command, ExitCode, Stdio},
    time::{Duration, Instant},
};
use thot_core::native_test::{CaptureResult, ModuleError, Observation, TestRequest};
use thot_test_sdk::{TestContext, serve};
pub(super) fn main() -> ExitCode {
    serve(run)
}
fn infrastructure(message: impl ToString) -> ModuleError {
    ModuleError::Infrastructure {
        message: message.to_string(),
    }
}
fn run(request: &TestRequest, _: &mut TestContext<'_>) -> Result<Observation, ModuleError> {
    let invalid = || ModuleError::InvalidRequest {
        message: "expected bash/run with script, ordered text args and capture settings".into(),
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
        .map(|value| value.as_str().ok_or_else(invalid))
        .collect::<Result<Vec<_>, _>>()?;
    let capture = request.capture.as_ref().ok_or_else(invalid)?;
    let directory = capture.directory.as_ref().ok_or_else(invalid)?;
    if !directory.starts_with("/work/.thot/captures/")
        || !std::path::Path::new(script).is_absolute()
        || unsafe { libc::geteuid() } != 1001
    {
        return Err(invalid());
    }
    let stdout = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(format!("{directory}/stdout"))
        .map_err(infrastructure)?;
    let stderr = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(format!("{directory}/stderr"))
        .map_err(infrastructure)?;
    invoke("/bin/bash", script, &args, stdout, stderr, capture)
}
fn invoke(
    interpreter: &str,
    script: &str,
    args: &[&str],
    stdout: File,
    stderr: File,
    capture: &thot_core::native_test::CaptureOptions,
) -> Result<Observation, ModuleError> {
    let mut child = Command::new(interpreter)
        .arg("--")
        .arg(script)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(infrastructure)?;
    let pid = child.id();
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let deadline = Instant::now() + Duration::from_millis(capture.timeout_ms);
    let (sender, receiver) = std::sync::mpsc::channel();
    let (status, flags, timed_out) = std::thread::scope(|scope| -> Result<_, ModuleError> {
        let copy = sender.clone();
        scope.spawn(move || {
            let _ = copy.send((false, drain(out, stdout, capture.stdout_bytes)));
        });
        scope.spawn(move || {
            let _ = sender.send((true, drain(err, stderr, capture.stderr_bytes)));
        });
        let mut status = None;
        let mut flags = [false; 2];
        let mut received = 0;
        let mut timed_out = false;
        while status.is_none() || received < 2 {
            if status.is_none() {
                status = child.try_wait().map_err(infrastructure)?;
            }
            while let Ok((stderr, result)) = receiver.try_recv() {
                flags[usize::from(stderr)] = match result {
                    Ok(truncated) => truncated,
                    Err(error) => {
                        unsafe {
                            libc::kill(-(pid as i32), libc::SIGKILL);
                        }
                        let _ = child.wait();
                        return Err(error);
                    }
                };
                received += 1;
            }
            if Instant::now() >= deadline && (status.is_none() || received < 2) {
                timed_out = true;
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
                if status.is_none() {
                    status = Some(child.wait().map_err(infrastructure)?);
                }
            }
            if status.is_none() || received < 2 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        // Descendants that closed both pipes still belong to this invocation.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
        Ok((status.unwrap(), flags, timed_out))
    })?;
    let exit_code = if timed_out {
        0
    } else {
        status
            .code()
            .ok_or_else(|| infrastructure("Bash terminated by a signal"))?
    };
    let result = CaptureResult {
        stdout_truncated: flags[0],
        stderr_truncated: flags[1],
        timed_out,
    };
    Ok(Observation {
        exit_code,
        stdout: serde_json::to_string(&result).map_err(infrastructure)?,
        stderr: String::new(),
    })
}
fn drain(mut input: impl Read, mut file: File, limit: usize) -> Result<bool, ModuleError> {
    let mut kept = 0usize;
    let mut truncated = false;
    let mut bytes = [0u8; 8192];
    loop {
        let count = input.read(&mut bytes).map_err(infrastructure)?;
        if count == 0 {
            break;
        }
        let retain = count.min(limit.saturating_sub(kept));
        file.write_all(&bytes[..retain]).map_err(infrastructure)?;
        kept += retain;
        truncated |= retain < count;
    }
    file.sync_all().map_err(infrastructure)?;
    Ok(truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn observe(
        body: &[u8],
        args: &[&str],
        limit: usize,
        timeout_ms: u64,
        interpreter: &str,
    ) -> Result<(Observation, Vec<u8>, Vec<u8>), ModuleError> {
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("script with spaces.sh");
        std::fs::write(&script, body).unwrap();
        let out = root.path().join("stdout");
        let err = root.path().join("stderr");
        let result = invoke(
            interpreter,
            script.to_str().unwrap(),
            args,
            File::create(&out).unwrap(),
            File::create(&err).unwrap(),
            &thot_core::native_test::CaptureOptions {
                stdout_bytes: limit,
                stderr_bytes: limit,
                timeout_ms,
                directory: None,
            },
        )?;
        Ok((
            result,
            std::fs::read(out).unwrap(),
            std::fs::read(err).unwrap(),
        ))
    }
    #[test]
    fn literal_argv_and_child_75_are_observation_data() {
        let arg = "space ; $(touch should-never-exist) ' ";
        let (observation, out, err) = observe(
            b"printf '%s' \"$1\"; printf 'error' >&2; exit 75",
            &[arg],
            16384,
            1000,
            "/bin/bash",
        )
        .unwrap();
        assert_eq!(observation.exit_code, 75);
        assert_eq!(out, arg.as_bytes());
        assert_eq!(err, b"error");
        let (observation, _, _) = observe(b"exit 99", &[], 10, 1000, "/bin/bash").unwrap();
        assert_eq!(observation.exit_code, 99);
    }
    #[test]
    fn raw_invalid_utf8_and_both_limits_are_retained_without_deadlock() {
        let body = br"(for ((i=0;i<20000;i++)); do printf '\377'; done) &
for ((i=0;i<20000;i++)); do printf '\376' >&2; done
wait";
        let (observation, out, err) = observe(body, &[], 127, 5000, "/bin/bash").unwrap();
        let capture: CaptureResult = serde_json::from_str(&observation.stdout).unwrap();
        assert_eq!(observation.exit_code, 0);
        assert_eq!(out, vec![255; 127]);
        assert_eq!(err, vec![254; 127]);
        assert!(capture.stdout_truncated && capture.stderr_truncated && !capture.timed_out);
    }
    #[test]
    fn timeout_kills_descendants_holding_pipes() {
        let start = Instant::now();
        let (observation, out, _) =
            observe(b"printf start; sleep 60 & wait", &[], 100, 100, "/bin/bash").unwrap();
        assert!(
            serde_json::from_str::<CaptureResult>(&observation.stdout)
                .unwrap()
                .timed_out
        );
        assert_eq!(out, b"start");
        assert!(start.elapsed() < Duration::from_secs(3));
    }
    #[test]
    fn missing_interpreter_is_module_infrastructure_failure() {
        assert!(matches!(
            observe(b"exit 0", &[], 10, 100, "/definitely/missing/bash"),
            Err(ModuleError::Infrastructure { .. })
        ));
    }
}
