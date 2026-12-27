use sha2::{Digest, Sha256};
use std::{
    fs,
    os::{
        fd::AsRawFd,
        unix::{net::UnixDatagram, process::CommandExt},
    },
    process::Command,
};

#[test]
fn fixture_cli_checks_boundaries_and_writes_the_reference_digest() {
    for (size, expected) in [
        (0, None),
        (
            1,
            Some("6922e93e3827642ce4b883c756b31abf80036649d3614bf5fcb3adda43b8ea32"),
        ),
        (
            65011712,
            Some("ee3d145ceee066d03f8c19a384eee43c2363b6ae2c02fc1e18548c78892e3da7"),
        ),
        (65011713, None),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_thot-test-output-fixture"))
            .args(["--size_bytes", &size.to_string(), "--output_dir"])
            .arg(temp.path())
            .output()
            .unwrap();
        let path = temp.path().join("fixture.bin");
        if let Some(expected) = expected {
            assert!(output.status.success());
            let mut file = fs::File::open(path).unwrap();
            let mut hash = Sha256::new();
            assert_eq!(std::io::copy(&mut file, &mut hash).unwrap(), size);
            assert_eq!(format!("{:x}", hash.finalize()), expected);
        } else {
            assert_eq!(output.status.code(), Some(2));
            assert!(!path.exists());
        }
    }
}

#[test]
fn fixture_handles_missing_output_root_and_closed_progress() {
    let temp = tempfile::tempdir().unwrap();
    let (reader, writer) = UnixDatagram::pair().unwrap();
    drop(reader);
    let fd = writer.as_raw_fd();
    let mut command = Command::new(env!("CARGO_BIN_EXE_thot-test-output-fixture"));
    command
        .args(["--size_bytes", "1", "--output_dir"])
        .arg(temp.path().join("absent"))
        .env("THOT_PROGRESS_FD", fd.to_string());
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(114));
    assert!(String::from_utf8_lossy(&output.stderr).contains("output_failure"));
}
