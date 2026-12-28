//! Execution of a saved plan: prepares the platform, goes through the students and finishes.
//!
//! - `scheduler` decides the order of the tests of a student and when to repeat one.
//! - `handlers` do each kind of operation.
//! - `session` opens, replaces and closes the guest of a student.
//! - `transfer` copies submissions and test programs to the guest.
//! - `observation` turns what happened into the saved result.
//! - `values` finds the values of the parameters of a test.
mod handlers;
mod observation;
mod scheduler;
mod session;
mod transfer;
mod values;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use chrono::Utc;
use thot_core::{
    on_demand::frozen::{FrozenPlan, Student},
    sandbox_contracts::provider::{
        Baseline, Disconnect, PreparationContext, ProviderConfiguration, SandboxProvider,
    },
    sandbox_protocol::{FailureKind, StepError},
};

use crate::{
    control::{self, Active, AgentOwnership, Command},
    recovery::{History, ResumeStep, resume_steps},
    sandbox_repository::on_demand::NodeProgress,
};
use handlers::{StepContext, handler};
use observation::{Evidence, Observation, verify_rebuilt_import};
use scheduler::{Scheduler, Step};
use session::{Session, wait_until};
use values::{ResolvedBindings, resolve_result_bindings};

#[cfg(test)]
pub(crate) use handlers::programs::standalone_arguments;
pub(crate) use handlers::{Workspace, workspace};
pub(crate) use values::student_bindings;

type Result<T> = std::result::Result<T, String>;
/// Result of a step that talks to the VM, with the cause of its failure.
type StepResult<T> = std::result::Result<T, StepError>;

/// Shared with the control of the run, which can stop it from another thread.
#[derive(Default)]
pub struct Running {
    pub cancel: Arc<AtomicBool>,
    /// Closes the connection with the present guest, if there is one.
    pub channel: Mutex<Option<Box<dyn Disconnect>>>,
}

impl Running {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(channel) = self.channel.lock().unwrap().as_ref() {
            channel.disconnect();
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

/// How a run ended when the class could be processed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// Every student was visited. Some may still need attention.
    Completed,
    /// The professor stopped the run.
    Cancelled,
}

/// What does not change during a run.
pub struct Run {
    pub plan: Arc<FrozenPlan>,
    pub provider: Arc<dyn SandboxProvider>,
    pub configuration: ProviderConfiguration,
    /// Folder with the installed programs.
    pub catalog: PathBuf,
    /// Identity and folder of the run.
    pub active: Active,
    /// Private folder where the local agent listens.
    pub runtime: PathBuf,
    /// Prepared systems, shared by all runs.
    pub cache: PathBuf,
    pub running: Arc<Running>,
}

impl Run {
    /// Return the journal in which the guests are written before they are created.
    fn ownership(&self) -> AgentOwnership {
        AgentOwnership {
            runtime: self.runtime.clone(),
            run_id: self.active.run_id.clone(),
        }
    }

    /// Whether the guest reads the submissions from this computer instead of having a copy.
    fn shares_inputs(&self) -> bool {
        self.configuration.input_mode == "share"
    }

    /// Seconds allowed to copy one file.
    fn transfer_timeout(&self) -> u64 {
        self.plan.settings.runtime.transfer_timeout_seconds
    }

    /// Prepare the system that all the guests of the run start from.
    fn prepare(&self) -> Result<Baseline> {
        self.provider.prepare(
            &self.configuration,
            &self.cache,
            &PreparationContext {
                run_id: self.active.run_id.clone(),
                project_id: self.plan.project_id.clone(),
                platform_id: self.plan.platform_id.clone(),
                run_runtime: self.active.run.join("runtime"),
                cancel: self.running.cancel.clone(),
            },
            &mut self.ownership(),
        )
    }
}

/// Execute a saved plan, or what is left of it.
///
/// # Parameters
/// - `run`: plan, platform and folders.
/// - `history`: results saved before, for a recovery or a retry.
/// - `progress`: called with the number of saved attempts after each one.
///
/// An error means that the class could not be processed. A problem that affects one
/// student is saved in that student's results and the run continues.
pub fn execute(run: &Run, history: &History, progress: impl Fn(usize)) -> Result<RunOutcome> {
    crate::planning::require_dispatchable_interfaces(&run.plan)?;
    if run.running.is_cancelled() {
        return Ok(RunOutcome::Cancelled);
    }
    // Prepared before the first student, so that no test pays for this time.
    let baseline = if needs_guest(&run.plan, history)? {
        let prepared = run.prepare();
        if run.running.is_cancelled() {
            return Ok(RunOutcome::Cancelled);
        }
        Some(prepared.map_err(|error| format!("cannot prepare the platform: {error}"))?)
    } else {
        None
    };
    let mut completed = history.committed;
    let mut count = || {
        completed += 1;
        progress(completed);
    };
    for student in run
        .plan
        .students
        .iter()
        .filter(|student| !student.left_project)
    {
        if run.running.is_cancelled() {
            return Ok(RunOutcome::Cancelled);
        }
        let mut session = Session::new(run, student, baseline.as_ref());
        let result = execute_student(run, student, history, &mut session, &mut count);
        session.close()?;
        result?;
    }
    Ok(if run.running.is_cancelled() {
        RunOutcome::Cancelled
    } else {
        RunOutcome::Completed
    })
}

/// Tell whether any remaining test needs a guest. When none does, nothing is prepared.
fn needs_guest(plan: &FrozenPlan, history: &History) -> Result<bool> {
    for student in plan.students.iter().filter(|student| !student.left_project) {
        let id = &student.student_id;
        let steps = resume_steps(
            &plan.nodes,
            id,
            history.students.get(id),
            history.retry.as_ref(),
        )?;
        for (node, step) in plan.nodes.iter().zip(steps) {
            if step != ResumeStep::Reuse && handler(plan.operation(node)?).needs_guest() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Execute the tests of one student, in order, until all have a result or the run is cancelled.
fn execute_student(
    run: &Run,
    student: &Student,
    history: &History,
    session: &mut Session<'_>,
    count: &mut impl FnMut(),
) -> Result<()> {
    let id = student.student_id.as_str();
    let previous = history.students.get(id);
    let mut evidence = Evidence::saved(&run.active.run, previous)?;
    let mut scheduler = Scheduler::new(&run.plan, student, history)?;
    while scheduler.is_repeating() || !run.running.is_cancelled() {
        let Some(step) = scheduler.next(&mut evidence)? else {
            break;
        };
        let started_at = Utc::now();
        let boot_deadline = Instant::now()
            + Duration::from_secs(run.configuration.guest_boot_timeout_seconds.into());
        control::durable_rpc(
            &run.runtime,
            &Command::Node {
                run_id: run.active.run_id.clone(),
                student: id.into(),
                test: step.node.id.clone(),
                progress: NodeProgress {
                    started_at: Some(started_at),
                    attempt: step.attempt,
                    eligible: step.blocked.is_none(),
                    reason: step.blocked.clone(),
                },
            },
        )?;
        let mut observation = Observation {
            standalone: step.operation.interface.is_some(),
            ..Observation::default()
        };
        if let Some(reason) = &step.blocked {
            observation.blocked(reason, step.invalid_input);
        } else {
            let mut context = StepContext {
                run,
                student,
                previous,
                step: &step,
                session: &mut *session,
                evidence: &mut evidence,
                values: ResolvedBindings::default(),
                deadline: boot_deadline,
            };
            attempt(&mut context, &mut observation);
        }
        if step.rebuild
            && observation.outcome() == "completed"
            && let Err(error) =
                verify_rebuilt_import(&step.node.id, &observation.stdout, &evidence.results)
        {
            scheduler.reject_rebuild(&step, error.clone());
            observation.not_rebuilt(error);
        }
        let recorded = scheduler.record(&step, &observation, run.running.is_cancelled());
        let result = observation.record(&step.node.id);
        control::durable_rpc(
            &run.runtime,
            &Command::Attempt {
                run_id: run.active.run_id.clone(),
                attempt: observation.commit(id, &step, started_at, recorded.reason)?,
            },
        )?;
        evidence.results.insert(step.node.id.clone(), result);
        if recorded.repeat && !step.handler.keeps_guest_on_retry() {
            session.close()?;
        }
        count();
    }
    Ok(())
}

/// Do one attempt of a test and complete its observation, also when it fails.
fn attempt(context: &mut StepContext<'_, '_>, observation: &mut Observation) {
    // Until the guest is ready, only the limit of its start applies.
    let mut ready = false;
    let result = do_step(context, observation, &mut ready);
    let late = Instant::now() >= context.deadline;
    match result {
        Ok(()) if late && context.step.handler.limits_whole_step() => {
            observation.reason_code = Some(thot_core::run_files::ReasonCode::InfrastructureTimeout);
            observation.outcome = Some("timed_out".into());
        }
        Ok(()) => {}
        Err(error) => {
            let timed_out = error.kind == FailureKind::Timeout || ready && late;
            observation.failed(error, context.run.running.is_cancelled(), timed_out);
        }
    }
    observation.note_missing_values(std::mem::take(&mut context.values.missing));
}

/// Find the values of a test, open the guest and do the operation.
fn do_step(
    context: &mut StepContext<'_, '_>,
    observation: &mut Observation,
    ready: &mut bool,
) -> StepResult<()> {
    let step: &Step<'_> = context.step;
    if step.operation.is_program() {
        context.values =
            resolve_result_bindings(&step.parameters, step.operation, &context.evidence.results)?;
    }
    if step.handler.needs_guest() {
        if context.run.running.is_cancelled() {
            return Err("cancelled".into());
        }
        context.session.open(context.deadline)?;
    }
    context.deadline = Instant::now() + handlers::first_limit(step, context.run.transfer_timeout());
    *ready = true;
    if step.handler.needs_guest() {
        wait_until(context.session.channel()?, context.deadline)?;
    }
    step.handler.run(context, observation)
}

#[cfg(test)]
mod scheduler_tests;
