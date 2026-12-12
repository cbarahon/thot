//! Evaluates statistics tests for legacy daemon projects.
use thot_core::test_results::TestStatus;
use thot_test_logic::statistics::summarize_results;

use crate::test_execution::{TestInvocation, TestOutcome};

pub async fn run(invocation: &TestInvocation) -> TestOutcome {
    let summary = match summarize_results(
        &invocation.test_reference,
        &invocation.parameters,
        &invocation.prior_test_results,
    ) {
        Ok(summary) => summary,
        Err(error) => return TestOutcome::error(error),
    };
    let stdout = match serde_yaml::to_string(&summary) {
        Ok(stdout) => stdout,
        Err(error) => {
            return TestOutcome::error(format!("cannot serialize stats as YAML: {error}"));
        }
    };
    TestOutcome {
        status: TestStatus::Passed,
        stdout,
        stderr: String::new(),
        exit_code: Some(0),
        diagnostics: String::new(),
        observation: summary,
        evidence: Vec::new(),
    }
}
