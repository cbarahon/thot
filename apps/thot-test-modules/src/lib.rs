//! Shared internal HTTP transport, policy and session components.
pub mod http;
pub mod rest;
/// Pure ownership and lifecycle model used to qualify the retired VirtualBox
/// operation contract without exposing host hypervisor commands.
pub mod virtualbox_safety;
