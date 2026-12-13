//! Purpose: Engine process entry point for the user-space on-demand runner.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.

/// Start the engine with the provider registry for frozen-plan selection.
///
/// # Parameters
/// This process entry point reads its bootstrap request from standard input.
fn main() {
    if let Err(error) = thot_engine::control::engine_main(std::sync::Arc::new(
        thot_engine::providers::ProviderRegistry,
    )) {
        eprintln!("thot-engine: {error}");
        std::process::exit(1);
    }
}
