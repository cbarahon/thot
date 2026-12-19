//! Shared validation and submission for an authorization decision.
use std::io::{self, BufRead, Write};
use thot_engine::control::{self, Active, Authorization, ControlStatus};

/// The exact ordered risk IDs and plan digest shown for one pending run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingDecision {
    pub run_id: String,
    pub digest: String,
    pub risks: Vec<String>,
}

/// Explain risk IDs in their original order, leaving unknown IDs readable as-is.
pub(super) fn format_warnings(risks: &[String]) -> String {
    risks
        .iter()
        .map(|risk| match risk.as_str() {
            "student-internet" => "Internet access is enabled for student sandboxes. Guest programs may contact external services and services reachable through this workstation. Inbound port forwarding is disabled.",
            "student-network" => "Student sandboxes will use the configured isolated network.",
            other => other,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parse an explicit yes/no answer, ignoring surrounding whitespace and case.
pub(super) fn parse_answer(answer: &str) -> Option<bool> {
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Some(true),
        "n" | "no" => Some(false),
        _ => None,
    }
}

/// Present one pending snapshot on stderr and read an explicit answer.
/// Returns `None` when interactive input is unavailable or reaches EOF.
pub(super) fn ask<R: BufRead, W: Write>(
    active: &Active,
    pending: &PendingDecision,
    input: &mut R,
    output: &mut W,
) -> io::Result<Option<bool>> {
    writeln!(
        output,
        "Run {} in {}",
        pending.run_id,
        active.project.display()
    )?;
    writeln!(output, "{}", format_warnings(&pending.risks))?;
    loop {
        write!(output, "Approve this run? [y/n] ")?;
        output.flush()?;
        let mut answer = String::new();
        if input.read_line(&mut answer)? == 0 {
            return Ok(None);
        }
        if let Some(approve) = parse_answer(&answer) {
            return Ok(Some(approve));
        }
        writeln!(output, "Please answer yes or no.")?;
    }
}

pub(super) fn print_fallback<W: Write>(
    project: &std::path::Path,
    output: &mut W,
) -> io::Result<()> {
    writeln!(
        output,
        "Authorize this run from another terminal in {}:",
        project.display()
    )?;
    writeln!(output, "  thot authorize --approve")?;
    writeln!(output, "  thot authorize --refuse")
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
