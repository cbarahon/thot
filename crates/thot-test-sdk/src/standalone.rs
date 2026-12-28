//! Optional CLI helpers for standalone tests.

use std::{collections::BTreeMap, path::Path, process::ExitCode};

pub fn invalid_invocation() -> ExitCode {
    ExitCode::from(2)
}
/// The declared output files cannot be stored: a problem of the environment.
pub fn output_failure() -> ExitCode {
    ExitCode::from(114)
}

/// Code with which a test says that it crashed.
pub const INTERNAL_CRASH: u8 = thot_core::native_test::TEST_CRASH_EXIT_CODE as u8;

/// Run the main function of a test and turn a crash into its reserved code.
///
/// Rust ends a crashed program with 101, which Thot reads as a missing program.
///
/// # Parameters
/// - `main`: complete work of the test.
pub fn guard(main: impl FnOnce() -> ExitCode + std::panic::UnwindSafe) -> ExitCode {
    std::panic::set_hook(Box::new(|crash| diagnostic("test_crashed", crash)));
    std::panic::catch_unwind(main).unwrap_or(ExitCode::from(INTERNAL_CRASH))
}

/// Parse a dedicated executable's named options, preserving repeated values.
pub fn named(args: &[String], allowed: &[&str]) -> Result<BTreeMap<String, Vec<String>>, String> {
    let mut result = BTreeMap::<String, Vec<String>>::new();
    let mut args = args.iter();
    while let Some(option) = args.next() {
        let name = option
            .strip_prefix("--")
            .filter(|name| allowed.contains(name))
            .ok_or_else(|| format!("unknown option {option:?}"))?;
        let value = args
            .next()
            .ok_or_else(|| format!("{option} requires a value"))?;
        if value.contains('\0') {
            return Err(format!("{option} contains NUL"));
        }
        result.entry(name.into()).or_default().push(value.clone());
    }
    Ok(result)
}

pub fn one<'a>(options: &'a BTreeMap<String, Vec<String>>, name: &str) -> Result<&'a str, String> {
    match options.get(name).map(Vec::as_slice) {
        Some([value]) => Ok(value),
        _ => Err(format!("expected exactly one --{name} value")),
    }
}

/// Emit a single YAML diagnostic. JSON is a valid YAML 1.2 document.
pub fn diagnostic(code: &str, message: impl std::fmt::Display) {
    use std::io::Write;
    // A closed error output must not crash the test.
    let _ = writeln!(
        std::io::stderr(),
        "{}",
        serde_json::json!({"code":code,"message":message.to_string()})
    );
}

pub fn create_output(root: &Path, name: &str) -> std::io::Result<std::fs::File> {
    if name.contains('/')
        || thot_core::on_demand::validate_local_path(name, "output filename").is_err()
    {
        return Err(std::io::Error::other("invalid output filename"));
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join(name))
}

/// Send best-effort progress if the supervisor supplied a datagram descriptor.
pub fn progress(message: &str) {
    let Some(fd) = std::env::var("THOT_PROGRESS_FD")
        .ok()
        .and_then(|fd| fd.parse::<i32>().ok())
        .filter(|fd| *fd > 2)
    else {
        return;
    };
    let bytes = &message.as_bytes()[..message.len().min(1024)];
    // Invalid descriptors and a missing receiver are advisory failures.
    unsafe {
        libc::send(
            fd,
            bytes.as_ptr().cast(),
            bytes.len(),
            libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
        );
    }
}
