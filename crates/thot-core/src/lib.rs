//! Shared on-demand configuration, native SDK and sandbox wire contracts.
pub mod native_test;
pub mod on_demand;
pub mod sandbox_contracts;
pub mod sandbox_protocol;
#[cfg(unix)]
pub mod sandbox_transfer;
#[derive(Debug, Clone)]
pub struct DeliveryLimits {
    pub max_bytes: u64,
    pub max_files: usize,
}
