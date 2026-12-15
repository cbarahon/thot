//! Standalone entry point for Thot reports using the same arguments as `thot report`.
//! Author: Codex; created and last edited 2026-12-15.

/// Pass the process arguments and current directory to the reporting tool.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    thot_reporting::handle(
        std::path::Path::new("."),
        &std::env::args().skip(1).collect::<Vec<_>>(),
    )
}
