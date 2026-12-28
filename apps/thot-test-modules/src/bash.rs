//! Standalone Bash runner and the historical SDK entrypoint.

#[path = "bash/legacy.rs"]
mod legacy;

use std::{
    io::Write,
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{Command, ExitCode, Stdio},
};
use thot_core::native_test::{CHILD_RESULT_FD, CHILD_RESULT_PATH, ChildResult};
use thot_test_sdk::standalone;

fn main() -> ExitCode {
    standalone::guard(run_main)
}

fn run_main() -> ExitCode {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "bash/run")
    {
        return legacy::main();
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            standalone::diagnostic("bash_runner", message);
            ExitCode::from(code)
        }
    }
}

fn run(args: &[String]) -> Result<(), (u8, String)> {
    let invalid = |message| (2, message);
    let options = standalone::named(args, &["script", "args", "output_dir"]).map_err(invalid)?;
    let script = standalone::one(&options, "script").map_err(invalid)?;
    let output = standalone::one(&options, "output_dir").map_err(invalid)?;
    if script.is_empty() || output.is_empty() {
        return Err(invalid("script and output_dir must be nonempty".into()));
    }
    // Thot verified and copied the script, so it must be readable.
    if !std::fs::metadata(script)
        .map_err(|error| (111, error.to_string()))?
        .is_file()
    {
        return Err((111, "script is not a regular file".into()));
    }
    std::fs::File::open(script).map_err(|error| (111, error.to_string()))?;
    if let Some(fd) = std::env::var("THOT_PROGRESS_FD")
        .ok()
        .and_then(|value| value.parse::<i32>().ok())
        .filter(|fd| *fd > 2)
    {
        // A submission has no need for the runner's optional progress channel.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let result_fd = std::env::var(CHILD_RESULT_FD)
        .ok()
        .map(|value| {
            let fd = value
                .parse::<i32>()
                .ok()
                .filter(|fd| *fd > 2)
                .ok_or_else(|| (115, "invalid supervisor result descriptor".into()))?;
            // Only this wrapper may access the result socket while the script runs.
            if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0
                || unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0
            {
                return Err((115, std::io::Error::last_os_error().to_string()));
            }
            Ok(fd)
        })
        .transpose()?;
    let result = invoke(
        "/bin/bash",
        script,
        options.get("args").into_iter().flatten(),
    )?;
    let bytes = serde_json::to_vec(&result).map_err(|error| (115, error.to_string()))?;
    if let Some(fd) = result_fd {
        let sent =
            unsafe { libc::send(fd, bytes.as_ptr().cast(), bytes.len(), libc::MSG_NOSIGNAL) };
        if sent != bytes.len() as isize {
            return Err((
                114,
                "could not send the child result to the supervisor".into(),
            ));
        }
    } else {
        standalone::create_output(Path::new(output), CHILD_RESULT_PATH)
            .and_then(|mut file| file.write_all(&bytes))
            .map_err(|error| (114, error.to_string()))?;
    }
    Ok(())
}

fn invoke<'a>(
    bash: &str,
    script: &str,
    args: impl Iterator<Item = &'a String>,
) -> Result<ChildResult, (u8, String)> {
    let status = Command::new(bash)
        .arg("--")
        .arg(script)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .status()
        .map_err(|error| {
            let code = match error.kind() {
                std::io::ErrorKind::NotFound => 101,
                std::io::ErrorKind::PermissionDenied => 106,
                std::io::ErrorKind::OutOfMemory | std::io::ErrorKind::WouldBlock => 108,
                _ => 115,
            };
            (code, format!("cannot run Bash: {error}"))
        })?;
    Ok(ChildResult {
        schema_version: 1,
        exit_code: status.code(),
        signal: status.signal(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn missing_bash_is_a_runner_infrastructure_exit() {
        assert_eq!(
            super::invoke("/definitely/missing/bash", "script", std::iter::empty())
                .unwrap_err()
                .0,
            101
        );
    }
}
