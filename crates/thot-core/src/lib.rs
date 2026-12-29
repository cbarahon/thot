//! Shared on-demand configuration, native SDK, persisted run files, and sandbox wire contracts.
//! Author: Carlos; created 2026-10-22; last edited by Codex on 2026-12-15.
pub mod guest_folders;
pub mod native_test;
pub mod on_demand;
pub mod run_files;
pub mod sandbox_contracts;
pub mod sandbox_protocol;
#[cfg(unix)]
pub mod sandbox_transfer;
#[derive(Debug, Clone)]
pub struct DeliveryLimits {
    pub max_bytes: u64,
    pub max_files: usize,
}
