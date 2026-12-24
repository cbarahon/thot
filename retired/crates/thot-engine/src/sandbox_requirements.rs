//! Evaluate native test prerequisites against prior observations in a student unit.
use serde_json::Value;
use thot_core::sandbox_project::Requirement;

#[derive(Debug, Clone, PartialEq)]
pub struct ObservationRecord {
    pub test_id: String,
    pub repetition: u32,
    pub execution_status: Option<thot_core::sandbox_protocol::ExecutionStatus>,
    pub observation: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    Ready,
    Unsatisfied { test_id: String, reason: String },
    UpstreamUnavailable { test_id: String, cause: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchDecision {
    Run,
    Skip { test_id: String, reason: String },
    Pending { test_id: String, cause: String },
}

/// Evaluate each prerequisite repetition against its persisted observation.
/// Academic assessments are intentionally ignored when deciding whether work can run.
pub fn evaluate_requirement(req: &Requirement, records: &[ObservationRecord]) -> Gate {
    let (test_id, predicate) = match req {
        Requirement::Test(test_id) => (test_id.as_str(), None),
        Requirement::Predicate { test, json_path } => (test.as_str(), Some(json_path.as_str())),
    };
    let matching = records
        .iter()
        .filter(|record| record.test_id == test_id)
        .collect::<Vec<_>>();
    if matching.is_empty() {
        return Gate::UpstreamUnavailable {
            test_id: test_id.into(),
            cause: "no execution record is available".into(),
        };
    }
    for record in matching {
        if matches!(
            record.execution_status,
            Some(
                thot_core::sandbox_protocol::ExecutionStatus::TimedOut
                    | thot_core::sandbox_protocol::ExecutionStatus::ResourceExceeded
                    | thot_core::sandbox_protocol::ExecutionStatus::PlatformError
                    | thot_core::sandbox_protocol::ExecutionStatus::Cancelled
                    | thot_core::sandbox_protocol::ExecutionStatus::Interrupted
                    | thot_core::sandbox_protocol::ExecutionStatus::Unsupported
            )
        ) || record.observation["pending"] == true
        {
            return Gate::UpstreamUnavailable {
                test_id: test_id.into(),
                cause: record.observation["reason"]
                    .as_str()
                    .or_else(|| record.observation["diagnostics"].as_str())
                    .unwrap_or("prerequisite execution is unavailable")
                    .into(),
            };
        }
        if record.execution_status != Some(thot_core::sandbox_protocol::ExecutionStatus::Completed)
        {
            return Gate::Unsatisfied {
                test_id: test_id.into(),
                reason: format!(
                    "prerequisite repetition {} has no completed observation",
                    record.repetition
                ),
            };
        }
        let satisfied = if let Some(expression) = predicate {
            serde_json_path::JsonPath::parse(expression).is_ok_and(|path| {
                !path
                    .query(&Value::Array(vec![record.observation.clone()]))
                    .all()
                    .is_empty()
            })
        } else {
            record.execution_status == Some(thot_core::sandbox_protocol::ExecutionStatus::Completed)
                && record.observation["exit_code"] == 0
        };
        if !satisfied {
            return Gate::Unsatisfied {
                test_id: test_id.into(),
                reason: format!(
                    "prerequisite repetition {} did not satisfy its requirement",
                    record.repetition
                ),
            };
        }
    }
    Gate::Ready
}

pub fn decide_launch(
    requirements: &[Requirement],
    records: &[ObservationRecord],
) -> LaunchDecision {
    for requirement in requirements {
        match evaluate_requirement(requirement, records) {
            Gate::Ready => {}
            Gate::Unsatisfied { test_id, reason } => {
                return LaunchDecision::Skip { test_id, reason };
            }
            Gate::UpstreamUnavailable { test_id, cause } => {
                return LaunchDecision::Pending { test_id, cause };
            }
        }
    }
    LaunchDecision::Run
}
