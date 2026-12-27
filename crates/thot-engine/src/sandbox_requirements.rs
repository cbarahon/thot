//! Execution success is separate from academic correctness.
use thot_core::run_files::ReasonCode;

pub fn successful(outcome: &str, exit_code: Option<i32>) -> bool {
    outcome == "completed" && exit_code.unwrap_or(0) == 0
}

/// Tell whether a test has no result because of the infrastructure.
///
/// A blocked test is not included: its cause is in an earlier test.
///
/// # Parameters
/// - `outcome`: saved outcome of the attempt.
/// - `reason`: saved reason, which separates the two kinds of timeout.
pub fn infrastructure_outcome(outcome: &str, reason: Option<ReasonCode>) -> bool {
    match outcome {
        "completed" | "test_error" | "missing" | "not_delivered" | "skipped" | "blocked" => false,
        "timed_out" => reason != Some(ReasonCode::TestTimeout),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn nonzero_is_not_a_successful_prerequisite() {
        assert!(!super::successful("completed", Some(75)));
        assert!(super::successful("completed", None));
        assert!(!super::successful("platform_error", Some(0)));
    }
}
