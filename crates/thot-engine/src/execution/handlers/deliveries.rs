//! Download of a submission, its copy to the guest and the removal of the copy on this computer.
use std::{path::Path, sync::atomic::Ordering, time::Instant};

use serde_json::Value;
use thot_core::{
    on_demand::frozen::Node,
    run_files::ReasonCode,
    sandbox_protocol::{AgentRequest, AgentResponse, read_frame, write_frame},
};

use super::{Evidence, Observation, OperationHandler, StepContext};
use crate::{
    control::{self, Command},
    execution::{Result, StepResult, transfer::verify_retained_delivery},
    sandbox_repository::on_demand::Expedient,
};

/// `delivery/acquire`: ask the local agent to download a submission.
pub(super) struct Acquire;
/// `delivery/transfer`: copy a downloaded submission to the guest.
pub(super) struct Transfer;
/// `delivery/release`: remove the guest and then the copy on this computer.
pub(super) struct Release;

impl StepContext<'_, '_> {
    /// Delivery named by the test.
    fn delivery(&self) -> Result<&str> {
        self.step
            .node
            .delivery()
            .ok_or_else(|| "logical delivery missing".into())
    }

    /// Make the guest confirm which delivery it is about to receive.
    fn announce(&mut self, delivery: &str, source: &str) -> StepResult<()> {
        let task = format!("{}-attempt-{}", self.step.node.id, self.step.attempt);
        let channel = self.session.channel()?;
        write_frame(
            channel,
            &AgentRequest::AcquireDelivery {
                task_id: task.clone(),
                delivery: delivery.into(),
                source: source.into(),
            },
        )?;
        match read_frame::<_, AgentResponse>(channel)? {
            AgentResponse::AcquisitionRequested {
                task_id,
                run_id,
                student_id,
                delivery: requested,
                source: requested_source,
            } if task_id == task
                && run_id == self.run.active.run_id
                && student_id == self.student.student_id
                && requested == delivery
                && requested_source == source =>
            {
                Ok(())
            }
            _ => Err("guest acquisition identity mismatch".into()),
        }
    }

    /// Copy left by an interrupted run, if it can still be used.
    fn retained(&self, delivery: &str) -> Option<&Value> {
        self.previous?
            .availability
            .get(delivery)
            .filter(|record| record.available)?;
        self.evidence
            .available
            .get(delivery)
            .filter(|answer| answer["available"] == true)
    }

    fn download(&self, delivery: &str, source: &str) -> Result<Value> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        control::acquire_rpc(
            &self.run.runtime,
            &Command::Acquire {
                run_id: self.run.active.run_id.clone(),
                student: self.student.student_id.clone(),
                test: self.step.node.id.clone(),
                delivery: delivery.into(),
                source: source.into(),
                attempt: self.step.attempt,
                timeout_ms: left.as_millis().max(1) as u64,
            },
            &self.run.running.cancel,
        )
    }
}

impl OperationHandler for Acquire {
    fn keeps_guest_on_retry(&self) -> bool {
        true
    }

    fn limits_whole_step(&self) -> bool {
        true
    }

    fn run(
        &self,
        context: &mut StepContext<'_, '_>,
        observation: &mut Observation,
    ) -> StepResult<()> {
        let delivery = context.delivery()?.to_owned();
        let Some(assignment) = context.student.assignments.get(&delivery) else {
            observation.outcome = Some("missing".into());
            return Ok(());
        };
        context.announce(&delivery, &assignment.source)?;
        let mut answer = match context.retained(&delivery) {
            Some(retained) => {
                verify_retained_delivery(retained, context.deadline)?;
                retained.clone()
            }
            None => context.download(&delivery, &assignment.source)?,
        };
        let available = answer["available"] == true;
        if available && context.run.shares_inputs() {
            answer["guest_path"] = context.share_delivery(&delivery, &answer)?.into();
        }
        observation.stdout = saved_acquisition(&answer, &context.run.active.run)?;
        observation.exit_code = Some(if available { 0 } else { 1 });
        if !available {
            let text =
                |field: &str, other: &str| answer[field].as_str().unwrap_or(other).to_owned();
            observation.outcome = Some(text("outcome", "platform_error"));
            observation.stderr = text("reason", "delivery source is unavailable").into_bytes();
        }
        observation.retryable = answer["retryable"] == true;
        if observation.retryable {
            observation.reason_code = Some(ReasonCode::RetryableTransport);
        }
        context.evidence.available.insert(delivery, answer);
        Ok(())
    }
}

impl OperationHandler for Transfer {
    fn limits_whole_step(&self) -> bool {
        true
    }

    fn run(&self, context: &mut StepContext<'_, '_>, _: &mut Observation) -> StepResult<()> {
        let delivery = context.delivery()?.to_owned();
        let max_bytes = context.run.plan.settings.delivery.max_bytes;
        context.copy_delivery(&delivery, max_bytes)?;
        Ok(())
    }
}

impl OperationHandler for Release {
    fn needs_guest(&self) -> bool {
        false
    }

    fn limits_whole_step(&self) -> bool {
        true
    }

    /// A stop between the removal of a copy and the save of the result leaves only the receipt.
    fn restore(&self, node: &Node, previous: Option<&Expedient>, evidence: &mut Evidence) {
        if let Some(delivery) = node.delivery()
            && let Some(receipt) = previous.and_then(|student| student.availability.get(delivery))
            && receipt.available
            && (receipt.released || receipt.release_error.as_deref() == Some("release_pending"))
        {
            evidence
                .available
                .entry(delivery.into())
                .or_insert_with(|| serde_json::json!({"available":true,"attempt":receipt.attempt}));
        }
    }

    fn run(
        &self,
        context: &mut StepContext<'_, '_>,
        observation: &mut Observation,
    ) -> StepResult<()> {
        let delivery = context.delivery()?.to_owned();
        let acquisition_attempt = context.evidence.acquired(&delivery)?["attempt"]
            .as_u64()
            .ok_or("acquisition attempt missing")? as u32;
        if let Some(warning) = context.session.close_for_release(context.deadline)? {
            observation.stderr = warning.into_bytes();
        }
        if context.run.running.cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        control::durable_rpc(
            &context.run.runtime,
            &Command::Release {
                run_id: context.run.active.run_id.clone(),
                student: context.student.student_id.clone(),
                test: context.step.node.id.clone(),
                delivery: delivery.clone(),
                attempt: context.step.attempt,
                acquisition_attempt,
            },
        )?;
        context.evidence.available.remove(&delivery);
        Ok(())
    }
}

/// Write the output of an acquisition with the location of the copy relative to the run.
///
/// # Parameters
/// - `result`: answer of the local agent, with the present location of the copy.
/// - `run`: run folder that contains the copy.
fn saved_acquisition(result: &Value, run: &Path) -> Result<Vec<u8>> {
    let mut saved = result.clone();
    if let Some(path) = result["path"].as_str() {
        let path = thot_core::on_demand::RelativePath::below(run, Path::new(path))?;
        saved["path"] = path.as_str().into();
    }
    serde_json::to_vec(&saved).map_err(|error| error.to_string())
}
