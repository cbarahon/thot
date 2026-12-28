//! What Thot does for each kind of operation. The scheduler only knows the common contract.
//!
//! To add an operation that works in another way, write a handler and choose it in [`handler`].
mod bash;
mod deliveries;
pub(super) mod programs;

use std::time::{Duration, Instant};

use thot_core::{
    on_demand::frozen::{ACQUIRE, Node, RELEASE, Student, TRANSFER},
    sandbox_contracts::planning::Operation,
};

use super::{
    Run, StepResult,
    observation::{Evidence, Observation},
    scheduler::Step,
    session::Session,
    values::ResolvedBindings,
};
use crate::sandbox_repository::on_demand::Expedient;

/// Everything that an operation can use during one attempt.
pub(super) struct StepContext<'a, 'r> {
    pub(super) run: &'a Run,
    pub(super) student: &'a Student,
    /// Results saved before this execution of the run.
    pub(super) previous: Option<&'a Expedient>,
    pub(super) step: &'a Step<'a>,
    pub(super) session: &'a mut Session<'r>,
    pub(super) evidence: &'a mut Evidence,
    /// Parameters with the values of earlier tests. Empty for the operations of Thot itself.
    pub(super) values: ResolvedBindings,
    /// When the present part of the attempt has to end. An operation with several parts moves it.
    pub(super) deadline: Instant,
}

/// One kind of operation.
pub(super) trait OperationHandler: Sync {
    /// Whether it needs a running guest. Without one, nothing is prepared for it.
    fn needs_guest(&self) -> bool {
        true
    }
    /// Whether a required test that completed with a failure is enough, because its output is
    /// what matters.
    fn accepts_failed_sources(&self) -> bool {
        false
    }
    /// Whether another attempt can use the same guest.
    fn keeps_guest_on_retry(&self) -> bool {
        false
    }
    /// Whether `timeout_seconds` limits everything, and not only the program of the test.
    fn limits_whole_step(&self) -> bool {
        false
    }
    /// Recover what an interrupted run left unfinished, before the requirements are checked.
    fn restore(&self, _node: &Node, _previous: Option<&Expedient>, _evidence: &mut Evidence) {}
    /// Do the operation.
    ///
    /// # Parameters
    /// - `context`: test, guest and earlier results.
    /// - `observation`: result to complete. What it has when there is an error is also saved.
    fn run(
        &self,
        context: &mut StepContext<'_, '_>,
        observation: &mut Observation,
    ) -> StepResult<()>;
}

/// Choose who does an operation.
pub(super) fn handler(operation: &Operation) -> &'static dyn OperationHandler {
    match operation.id.as_str() {
        ACQUIRE => &deliveries::Acquire,
        TRANSFER => &deliveries::Transfer,
        RELEASE => &deliveries::Release,
        "bash/run" if operation.interface.is_none() => &bash::ScriptRequest,
        "bash/run" => &programs::BASH,
        "stats/regex_extract" | "stats/yaml_extract" | "aggr/select" | "aggr/join" => {
            &programs::RESULTS
        }
        "rest/request" | "rest/collect" | "rest/request_from_result" => &programs::REST,
        _ if operation.is_program() => &programs::PROGRAM,
        _ => &Unsupported,
    }
}

/// What an operation does with the virtual machine imported by the student's test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Workspace {
    Unchanged,
    /// It imports the machine, which has to be imported again in a new guest.
    Created,
    /// It removes the machine, so it runs even if the machine is not the expected one.
    Removed,
}

/// Tell what an operation does with the imported virtual machine.
pub(crate) fn workspace(operation: &str) -> Workspace {
    match operation {
        "libvirt/import_ova" => Workspace::Created,
        "libvirt/destroy_vm" => Workspace::Removed,
        _ => Workspace::Unchanged,
    }
}

/// An operation of the plan that this version of Thot does not know.
struct Unsupported;

impl OperationHandler for Unsupported {
    fn run(&self, _: &mut StepContext<'_, '_>, _: &mut Observation) -> StepResult<()> {
        Err("unsupported frozen operation".into())
    }
}

/// Time allowed before the program of a test starts, or for all of a delivery.
///
/// # Parameters
/// - `transfer_timeout`: configured seconds for each file.
pub(super) fn first_limit(step: &Step<'_>, transfer_timeout: u64) -> Duration {
    if step.handler.limits_whole_step() {
        Duration::from_secs(step.node.settings.timeout_seconds)
    } else {
        preparation_limit(step.node, transfer_timeout)
    }
}

/// Time to copy the test programs and the files of a test, before its own time starts.
fn preparation_limit(node: &Node, transfer_timeout: u64) -> Duration {
    Duration::from_secs(120 + node.used_deliveries().count() as u64 * transfer_timeout)
}
