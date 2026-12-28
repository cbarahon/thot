//! A crash of any test program must be recognised as a defect of the test.
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, process::Command};

#[test]
fn crashed_module_returns_the_reserved_code() {
    for program in [
        env!("CARGO_BIN_EXE_thot-test-bash"),
        env!("CARGO_BIN_EXE_thot-test-disk"),
        env!("CARGO_BIN_EXE_thot-test-http"),
        env!("CARGO_BIN_EXE_thot-test-libvirt"),
        env!("CARGO_BIN_EXE_thot-test-network"),
        env!("CARGO_BIN_EXE_thot-test-output-fixture"),
        env!("CARGO_BIN_EXE_thot-test-rest"),
        env!("CARGO_BIN_EXE_thot-test-ssh"),
        env!("CARGO_BIN_EXE_thot-test-stats"),
    ] {
        // Reading arguments as text crashes when they are not valid text.
        let output = Command::new(program)
            .arg(OsStr::from_bytes(b"\xff"))
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(115), "{program}: {stderr}");
        let diagnosis: serde_json::Value = serde_json::from_str(&stderr).unwrap();
        assert_eq!(diagnosis["code"], "test_crashed", "{program}");
    }
}
