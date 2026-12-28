//! Execution success is separate from academic correctness.
pub fn successful(outcome: &str, exit_code: Option<i32>) -> bool {
    outcome == "completed" && exit_code.unwrap_or(0) == 0
}

pub use thot_core::run_files::infrastructure_outcome;

#[cfg(test)]
mod tests {
    #[test]
    fn nonzero_is_not_a_successful_prerequisite() {
        assert!(!super::successful("completed", Some(75)));
        assert!(super::successful("completed", None));
        assert!(!super::successful("platform_error", Some(0)));
    }
}
