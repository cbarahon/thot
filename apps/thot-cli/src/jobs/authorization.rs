//! Shared validation and submission for an authorization decision.
use thot_engine::control::{self, Active, Authorization, ControlStatus};

/// The exact ordered risk IDs and plan digest shown for one pending run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingDecision {
    pub run_id: String,
    pub digest: String,
    pub risks: Vec<String>,
}

impl PendingDecision {
    /// Validate that live status describes the active run and a complete pending decision.
    pub(super) fn from_status(active: &Active, status: &ControlStatus) -> Result<Self, String> {
        if status.version != 1 || active.run_id != status.run_id || active.project != status.project
        {
            return Err("engine identity mismatch".into());
        }
        if status.state != thot_engine::sandbox_repository::on_demand::State::AwaitingAuthorization
        {
            return Err("run is not awaiting authorization".into());
        }
        let digest = status
            .digest
            .as_ref()
            .filter(|digest| !digest.is_empty())
            .ok_or("plan is not awaiting authorization")?
            .clone();
        if status.warnings.is_empty() {
            return Err("authorization has no risks".into());
        }
        Ok(Self {
            run_id: status.run_id.clone(),
            digest,
            risks: status.warnings.clone(),
        })
    }
}

/// Submit a validated decision through the authenticated control client.
pub(super) fn submit(
    active: &Active,
    pending: &PendingDecision,
    approve: bool,
) -> Result<(), String> {
    if active.run_id != pending.run_id {
        return Err("engine identity mismatch".into());
    }
    let authorization = Authorization {
        version: 1,
        run_id: pending.run_id.clone(),
        digest: pending.digest.clone(),
        risks: pending.risks.clone(),
        approve,
    };
    control::request(
        active,
        "POST",
        "/v1/authorization",
        Some(serde_json::to_value(authorization).map_err(|error| error.to_string())?),
    )?;
    Ok(())
}
