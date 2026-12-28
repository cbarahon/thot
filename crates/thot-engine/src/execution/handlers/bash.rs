//! Scripts of the students, executed by the Bash test program.
use std::fs;

use sha2::{Digest, Sha256};
use thot_core::{
    native_test::{CHILD_RESULT_ROLE, CaptureOptions, ChildResult},
    on_demand::frozen::Binding,
    run_files::ReasonCode,
    sandbox_protocol::FailureKind,
};

use super::{Observation, OperationHandler, StepContext, programs::output_collection_deadline};
use crate::execution::{Result, StepResult};

/// Read how the script ended from the file that the test program saves.
pub(super) fn read_script_result(observation: &mut Observation) -> Result<()> {
    let record = observation
        .artifacts
        .iter()
        .find(|artifact| artifact.role == CHILD_RESULT_ROLE)
        .ok_or("successful Bash runner omitted its child result")?;
    let child = ChildResult::decode(&record.bytes)?;
    observation.exit_code = child.exit_code;
    observation.signal = child.signal;
    observation.child_result = Some(child);
    Ok(())
}

/// `bash/run` of a catalog whose program reads a request instead of a command line.
///
/// The program ends with the code of the script.
pub(super) struct ScriptRequest;

impl OperationHandler for ScriptRequest {
    fn run(
        &self,
        context: &mut StepContext<'_, '_>,
        observation: &mut Observation,
    ) -> StepResult<()> {
        let node = context.step.node;
        let Some(Binding::FileDelivery(delivery)) = node.parameters.get("script") else {
            return Err("script binding missing".into());
        };
        let script = match context.session.location(delivery) {
            Some(path) => path.clone(),
            // A new guest has nothing of the previous one.
            None => {
                context.copy_delivery(delivery, context.run.plan.settings.delivery.max_bytes)?
            }
        };
        let binary = &context.step.operation.binary;
        let program = fs::read(context.run.catalog.join(&binary.package))
            .map_err(|error| error.to_string())?;
        if format!("{:x}", Sha256::digest(&program)) != binary.sha256 {
            return Err("native Bash binary digest mismatch".into());
        }
        let offered = context.session.program(&node.id, context.deadline)?;
        let limits = context.limits();
        let args = match node.parameters.get("args") {
            Some(Binding::Text(args)) => Some(args),
            _ => None,
        };
        let mut request = context.request(serde_json::Map::from_iter([
            ("script".into(), script.into()),
            ("args".into(), serde_json::json!(args)),
        ]));
        request.capture = Some(CaptureOptions {
            stdout_bytes: node.settings.stdout_bytes,
            stderr_bytes: node.settings.stderr_bytes,
            timeout_ms: limits.wall.as_millis() as u64,
            directory: None,
        });
        let result = context.execute(
            &offered,
            vec![serde_json::to_string(&request).map_err(|error| error.to_string())?],
            &limits,
            // The test program stops the script itself; this later limit applies only if it
            // does not.
            limits.agent_seconds().saturating_add(2),
            None,
            "Bash",
        )?;
        observation.exit_code = result.exit_code;
        let outcome = if result.timed_out {
            observation.reason_code = Some(ReasonCode::TestTimeout);
            "timed_out"
        } else if result.platform_error {
            "platform_error"
        } else {
            "completed"
        };
        observation.outcome = Some(outcome.into());
        context.deadline = output_collection_deadline();
        if let Some(capture) = &result.capture {
            context.read_streams(capture, observation)?;
        } else if !result.platform_error {
            return Err("Bash result has no raw capture".into());
        }
        if result.platform_error {
            observation.retryable = result.failure == Some(FailureKind::Transport);
            if observation.retryable {
                observation.reason_code = Some(ReasonCode::RetryableTransport);
            }
            observation.stderr = result.diagnostics.into_bytes();
        }
        Ok(())
    }
}
