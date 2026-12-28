//! Order of the work of one student: which test is next, whether it can run and when to repeat it.
//!
//! Nothing here depends on what an operation does or on the platform. The handler of each
//! operation answers the few questions that change the order.
use std::collections::{BTreeMap, BTreeSet};

use thot_core::{
    on_demand::frozen::{FrozenPlan, Node, Requirement, Student},
    run_files::{ReasonCode, infrastructure_outcome},
    sandbox_contracts::planning::Operation,
};

use super::{
    Result,
    handlers::{OperationHandler, Workspace, handler, workspace},
    observation::{Evidence, Observation},
    values::{Bindings, student_bindings},
};
use crate::{
    recovery::{History, ResumeStep, asked_after, depends_on_node, latest_attempt, newest_attempt},
    sandbox_repository::on_demand::Expedient,
};

/// One attempt of a test.
#[derive(Clone)]
pub(super) struct Step<'a> {
    pub(super) node: &'a Node,
    pub(super) operation: &'a Operation,
    pub(super) handler: &'static dyn OperationHandler,
    pub(super) attempt: u32,
    /// Parameters with the values of the student. Empty when a value is missing.
    pub(super) parameters: Bindings,
    /// Why the test cannot run.
    pub(super) blocked: Option<String>,
    /// The values of the student are the reason.
    pub(super) invalid_input: bool,
    /// The imported VM of the student is not the one of the first results.
    unverified: bool,
    /// It repeats an import whose result must be the same as the first one.
    pub(super) rebuild: bool,
    /// More attempts allowed after this one.
    remaining: u32,
}

/// Goes through the tests of one student.
pub(super) struct Scheduler<'a> {
    plan: &'a FrozenPlan,
    student: &'a Student,
    previous: Option<&'a Expedient>,
    /// Tests of the retry in progress, with the last attempt before it.
    asked: BTreeMap<&'a str, u32>,
    resume: Vec<ResumeStep>,
    position: usize,
    /// Attempt that repeats the last one.
    repeated: Option<Step<'a>>,
    /// Whether each test that has ended was successful.
    results: BTreeMap<&'a str, bool>,
    /// Tests without a result because of the infrastructure.
    lost: BTreeSet<&'a str>,
    /// Import whose VM is not the same as before, and the difference.
    rejected: Option<(&'a str, String)>,
}

impl<'a> Scheduler<'a> {
    /// # Parameters
    /// - `plan`: plan of the run.
    /// - `student`: student to execute.
    /// - `history`: results saved before, for a recovery or a retry.
    pub(super) fn new(
        plan: &'a FrozenPlan,
        student: &'a Student,
        history: &'a History,
    ) -> Result<Self> {
        let id = student.student_id.as_str();
        let previous = history.students.get(id);
        let retry = history.retry.as_ref();
        Ok(Self {
            plan,
            student,
            previous,
            asked: retry
                .map(|retry| asked_after(retry, id))
                .unwrap_or_default(),
            resume: crate::recovery::resume_steps(&plan.nodes, id, previous, retry)?,
            position: 0,
            repeated: None,
            results: BTreeMap::new(),
            lost: BTreeSet::new(),
            rejected: None,
        })
    }

    /// Tell whether the next step repeats the last test.
    pub(super) fn is_repeating(&self) -> bool {
        self.repeated.is_some()
    }

    /// Return the next attempt, or nothing when the student is complete.
    ///
    /// Tests that keep their saved result are passed over.
    ///
    /// # Parameters
    /// - `evidence`: what the earlier tests left.
    pub(super) fn next(&mut self, evidence: &mut Evidence) -> Result<Option<Step<'a>>> {
        if let Some(step) = self.repeated.take() {
            return Ok(Some(step));
        }
        while let Some(node) = self.plan.nodes.get(self.position) {
            let resume = self.resume[self.position];
            self.position += 1;
            let operation = self.plan.operation(node)?;
            let handler = handler(operation);
            let unverified = self.unverified_workspace(node);
            if resume == ResumeStep::Reuse && unverified.is_none() {
                self.reuse(node);
                continue;
            }
            return self
                .step(node, operation, handler, resume, unverified, evidence)
                .map(Some);
        }
        Ok(None)
    }

    /// Keep the saved result of a test.
    fn reuse(&mut self, node: &'a Node) {
        let test = node.id.as_str();
        let prior = self
            .previous
            .and_then(|student| latest_attempt(student, test));
        // A retry was not asked for a test without result, which never ran.
        let lost = prior.is_none_or(|prior| {
            crate::retry::no_result(prior)
                || prior.outcome == "blocked" && self.has_lost_source(node)
        });
        if lost {
            self.lost.insert(test);
        }
        let successful = prior.is_some_and(|prior| {
            prior.signal.is_none()
                && crate::sandbox_requirements::successful(&prior.outcome, prior.exit_code)
        });
        self.results.insert(test, successful);
    }

    fn step(
        &mut self,
        node: &'a Node,
        operation: &'a Operation,
        handler: &'static dyn OperationHandler,
        resume: ResumeStep,
        unverified: Option<String>,
        evidence: &mut Evidence,
    ) -> Result<Step<'a>> {
        handler.restore(node, self.previous, evidence);
        let parameters = student_bindings(&node.parameters, operation, self.student);
        let invalid_input = parameters.is_err();
        let is_unverified = unverified.is_some();
        let blocked = unverified
            .or_else(|| parameters.as_ref().err().cloned())
            .or_else(|| self.missing_requirement(node, handler, evidence))
            .or_else(|| self.lost_value(node));
        let known = self
            .previous
            .and_then(|student| student.tests.get(&node.id));
        // Failures before a retry do not reduce its own attempts.
        let after = self.asked.get(node.id.as_str()).copied().unwrap_or(0);
        let failures = known
            .into_iter()
            .flatten()
            .filter(|attempt| {
                attempt.number > after
                    && attempt.reason_code == Some(ReasonCode::RetryableTransport)
            })
            .count() as u32;
        Ok(Step {
            node,
            operation,
            handler,
            attempt: self
                .previous
                .and_then(|student| newest_attempt(student, &node.id))
                .map_or(1, |attempt| attempt.number + 1),
            parameters: parameters.unwrap_or_default(),
            blocked,
            invalid_input,
            unverified: is_unverified,
            rebuild: resume == ResumeStep::RebuildWorkspace,
            remaining: node.settings.retries.saturating_sub(failures),
        })
    }

    /// Explain why a test cannot use the VM that was imported again.
    fn unverified_workspace(&self, node: &Node) -> Option<String> {
        let (_, error) = self.rejected.as_ref()?;
        let import = self
            .plan
            .nodes
            .iter()
            .find(|node| workspace(&node.operation) == Workspace::Created)?;
        (workspace(&node.operation) != Workspace::Removed
            && depends_on_node(&self.plan.nodes, &node.id, &import.id))
        .then(|| format!("reconstructed import identity is unverified: {error}"))
    }

    /// Find the first requirement that is not met.
    fn missing_requirement(
        &self,
        node: &Node,
        handler: &dyn OperationHandler,
        evidence: &Evidence,
    ) -> Option<String> {
        if handler.accepts_failed_sources() {
            prerequisite_failure_for_results(&node.requires, &self.results, evidence)
        } else {
            prerequisite_failure(&node.requires, &self.results, evidence)
        }
    }

    /// Find a value that the infrastructure lost.
    fn lost_value(&self, node: &Node) -> Option<String> {
        node.value_sources()
            .find(|source| self.lost.contains(source))
            .map(|source| {
                format!(
                    "test {source} has no result because of the infrastructure, and this test needs a value from it"
                )
            })
    }

    fn has_lost_source(&self, node: &Node) -> bool {
        node.sources(&self.plan.nodes)
            .any(|source| self.lost.contains(source))
    }

    /// Block the tests that need the imported VM, because it is not the same as before.
    pub(super) fn reject_rebuild(&mut self, step: &Step<'a>, error: String) {
        self.rejected = Some((&step.node.id, error));
    }

    /// Take note of the result of a step.
    ///
    /// # Parameters
    /// - `step`: attempt that has ended.
    /// - `observation`: its result.
    /// - `cancelled`: whether the professor stopped the run.
    pub(super) fn record(
        &mut self,
        step: &Step<'a>,
        observation: &Observation,
        cancelled: bool,
    ) -> Recorded {
        let test = step.node.id.as_str();
        let outcome = observation.outcome();
        let reason = observation.reason();
        let blocked = outcome == "blocked";
        let lost = if blocked {
            step.unverified || self.has_lost_source(step.node)
        } else {
            infrastructure_outcome(outcome, reason)
        };
        if lost {
            self.lost.insert(test);
        } else {
            self.lost.remove(test);
        }
        // An import that differs stays satisfied, so that the test that removes its VM runs.
        let rejected = self.rejected.as_ref().is_some_and(|(id, _)| *id == test);
        self.results
            .insert(test, rejected || observation.successful());
        let repeat = matches!(outcome, "platform_error" | "inaccessible")
            && observation.retryable
            && step.remaining > 0
            && !cancelled;
        if repeat {
            self.repeated = Some(Step {
                attempt: step.attempt + 1,
                remaining: step.remaining - 1,
                ..step.clone()
            });
        }
        Recorded {
            reason: if blocked && lost {
                Some(ReasonCode::InfrastructureFailure)
            } else {
                reason
            },
            repeat,
        }
    }
}

/// What follows from the result of a step.
pub(super) struct Recorded {
    /// Reason to save with the result.
    pub(super) reason: Option<ReasonCode>,
    /// The next step repeats the same test.
    pub(super) repeat: bool,
}

pub(super) fn prerequisite_failure(
    requires: &[Requirement],
    results: &BTreeMap<&str, bool>,
    evidence: &Evidence,
) -> Option<String> {
    requires.iter().find_map(|requirement| match requirement {
        Requirement::Test(test) => (!results.get(test.as_str()).copied().unwrap_or(false))
            .then(|| format!("required test {test} did not complete successfully")),
        Requirement::Delivery(delivery) => missing_delivery(delivery, evidence),
    })
}

/// Like [`prerequisite_failure`], but a test that completed with a failure is enough.
pub(super) fn prerequisite_failure_for_results(
    requires: &[Requirement],
    results: &BTreeMap<&str, bool>,
    evidence: &Evidence,
) -> Option<String> {
    requires.iter().find_map(|requirement| match requirement {
        Requirement::Test(test) => {
            let completed = evidence
                .results
                .get(test)
                .is_some_and(|value| value["status"] == "completed");
            (!completed && !results.get(test.as_str()).copied().unwrap_or(false))
                .then(|| format!("required test {test} has no completed observation"))
        }
        Requirement::Delivery(delivery) => missing_delivery(delivery, evidence),
    })
}

fn missing_delivery(delivery: &str, evidence: &Evidence) -> Option<String> {
    (!evidence.has_delivery(delivery))
        .then(|| format!("required delivery {delivery} is unavailable"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nonzero_child_does_not_block_independent_bash_nodes() {
        let results = BTreeMap::from([("transfer-script", true), ("divide-by-zero", false)]);
        assert_eq!(
            prerequisite_failure(
                &[Requirement::Test("transfer-script".into())],
                &results,
                &Evidence::default()
            ),
            None
        );
        assert!(
            prerequisite_failure(
                &[Requirement::Test("divide-by-zero".into())],
                &results,
                &Evidence::default()
            )
            .unwrap()
            .contains("divide-by-zero")
        );
    }

    #[test]
    fn availability_and_node_success_have_separate_gates() {
        let available = Evidence {
            available: BTreeMap::from([("script".into(), json!({"available":true}))]),
            ..Evidence::default()
        };
        assert_eq!(
            prerequisite_failure(
                &[Requirement::Delivery("script".into())],
                &BTreeMap::new(),
                &available
            ),
            None
        );
        assert!(
            prerequisite_failure(
                &[Requirement::Test("acquire-script".into())],
                &BTreeMap::new(),
                &available
            )
            .is_some()
        );
    }

    #[test]
    fn data_operations_accept_completed_nonzero_sources_but_not_runner_failures() {
        let prerequisites = [Requirement::Test("source".into())];
        let results = BTreeMap::from([("source", false)]);
        let evidence = Evidence {
            results: BTreeMap::from([(
                "source".into(),
                json!({"status":"completed","exit_code":101}),
            )]),
            ..Evidence::default()
        };
        assert_eq!(
            prerequisite_failure_for_results(&prerequisites, &results, &evidence),
            None
        );
        let evidence = Evidence {
            results: BTreeMap::from([(
                "source".into(),
                json!({"status":"platform_error","exit_code":101}),
            )]),
            ..Evidence::default()
        };
        assert!(prerequisite_failure_for_results(&prerequisites, &results, &evidence).is_some());
    }
}
