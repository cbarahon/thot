//! Standalone, bounded Nmap observation.
use serde_json::json;
use std::{
    io::Read,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use thot_test_logic::network::{
    MAX_NMAP_STREAM_BYTES, NmapOptions, bounded_text, nmap_arguments, parse_open_ports,
    validate_nmap,
};
use thot_test_sdk::standalone;

fn main() -> std::process::ExitCode {
    standalone::guard(run_main)
}

fn run_main() -> std::process::ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let result = run(&args);
    match result {
        Ok((0, out, err)) => {
            print!("{out}");
            eprint!("{err}");
            std::process::ExitCode::SUCCESS
        }
        Ok((code, out, err)) => {
            print!("{out}");
            eprint!("{err}");
            std::process::ExitCode::from(code as u8)
        }
        Err((code, kind, message)) => {
            standalone::diagnostic(kind, message);
            std::process::ExitCode::from(code)
        }
    }
}

fn run(args: &[String]) -> Result<(i32, String, String), (u8, &'static str, String)> {
    let options = standalone::named(args, &["host", "ports", "top_ports", "exclude_ports"])
        .map_err(|e| (2, "invalid_invocation", e))?;
    let single = |key: &str| -> Result<Option<String>, (u8, &'static str, String)> {
        match options.get(key).map(Vec::as_slice) {
            None => Ok(None),
            Some([v]) => Ok(Some(v.clone())),
            _ => Err((2, "invalid_invocation", format!("--{key} may appear once"))),
        }
    };
    let host = single("host")?.ok_or((2, "invalid_invocation", "missing --host".into()))?;
    let ports = single("ports")?;
    let top_ports = single("top_ports")?
        .map(|v| {
            v.parse::<u16>().map_err(|_| {
                (
                    2,
                    "invalid_invocation",
                    "--top_ports must be an integer".into(),
                )
            })
        })
        .transpose()?;
    let exclude_ports = single("exclude_ports")?;
    let input = NmapOptions {
        host: host.clone(),
        ports: ports.clone(),
        top_ports,
        exclude_ports: exclude_ports.clone(),
    };
    validate_nmap(&input).map_err(|e| (2, "invalid_invocation", e))?;
    let mut child = Command::new("nmap")
        .args(nmap_arguments(&input))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            (
                101,
                "missing_prerequisite",
                format!("cannot start nmap: {e}"),
            )
        })?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let out_thread = thread::spawn(move || read_bounded(stdout));
    let err_thread = thread::spawn(move || read_bounded(stderr));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| (102, "network_unavailable", format!("nmap failed: {e}")))?
        {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_thread.join();
            let _ = err_thread.join();
            return Err((113, "timeout", "Nmap observation timed out".into()));
        }
        thread::sleep(Duration::from_millis(25));
    };
    let stdout = out_thread.join().map_err(|_| {
        (
            115,
            "measurement_failed",
            "nmap output reader failed".into(),
        )
    })?;
    let stderr = err_thread
        .join()
        .map_err(|_| (115, "measurement_failed", "nmap error reader failed".into()))?;
    let out = bounded_text(&stdout);
    let err = bounded_text(&stderr);
    if !status.success() {
        return Err((
            102,
            "network_unavailable",
            format!(
                "nmap exited with status {}; {}",
                status.code().unwrap_or(-1),
                err.text
            ),
        ));
    }
    let ports_scanned = ports.or_else(|| Some(format!("top:{}", top_ports.unwrap_or(1000))));
    let value = json!({"host":host,"ports":ports_scanned,"exclude_ports":exclude_ports,"open_ports":parse_open_ports(&out.text),"output":out.text,"output_truncated":out.truncated || err.truncated});
    Ok((0, format!("{}\n", value), String::new()))
}

fn read_bounded(mut reader: impl Read) -> Vec<u8> {
    // Continue draining after the cap so the helper cannot block on a full pipe.
    let mut captured = Vec::with_capacity(MAX_NMAP_STREAM_BYTES);
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(length) => {
                let keep = (MAX_NMAP_STREAM_BYTES + 1)
                    .saturating_sub(captured.len())
                    .min(length);
                captured.extend_from_slice(&buffer[..keep]);
            }
        }
    }
    captured
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_options_are_rejected_before_helper_is_spawned() {
        let args = [
            "--host".into(),
            "127.0.0.1".into(),
            "--ports".into(),
            "22".into(),
            "--top_ports".into(),
            "10".into(),
        ];
        let error = run(&args).unwrap_err();
        assert_eq!(error.0, 2);
        assert!(error.2.contains("not both"));
    }
}
