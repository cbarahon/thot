//! Deterministic output fixture for standalone artifact qualification.

use std::{io::Write, path::Path, process::ExitCode};
use thot_test_sdk::standalone;

const MAX_BYTES: u64 = 62 * 1024 * 1024;
static CHUNK: [u8; 64 * 1024] = [0xA5; 64 * 1024];

fn main() -> ExitCode {
    standalone::guard(run_main)
}

fn run_main() -> ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let parsed = || -> Result<(u64, String), String> {
        let options = standalone::named(&args, &["size_bytes", "output_dir"])?;
        let size = standalone::one(&options, "size_bytes")?
            .parse::<u64>()
            .ok()
            .filter(|size| (1..=MAX_BYTES).contains(size))
            .ok_or_else(|| format!("size_bytes must be between 1 and {MAX_BYTES}"))?;
        let directory = standalone::one(&options, "output_dir")?;
        if directory.is_empty() {
            return Err("output_dir cannot be empty".into());
        }
        Ok((size, directory.to_owned()))
    };
    let (size, directory) = match parsed() {
        Ok(values) => values,
        Err(error) => {
            standalone::diagnostic("invalid_invocation", error);
            return standalone::invalid_invocation();
        }
    };
    standalone::progress("writing fixture");
    if let Err(error) = write_fixture(size, Path::new(&directory)) {
        standalone::diagnostic("output_failure", error);
        return standalone::output_failure();
    }
    println!("wrote {size} bytes to the declared fixture output");
    ExitCode::SUCCESS
}

fn write_fixture(mut remaining: u64, directory: &Path) -> std::io::Result<()> {
    let mut file = standalone::create_output(directory, "fixture.bin")?;
    while remaining > 0 {
        let count = remaining.min(CHUNK.len() as u64) as usize;
        file.write_all(&CHUNK[..count])?;
        remaining -= count as u64;
    }
    file.sync_all()
}
