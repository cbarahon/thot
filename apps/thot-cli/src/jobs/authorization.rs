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

/// Print the pending snapshot and initial question once.
pub(super) fn begin<W: Write>(
    active: &Active,
    pending: &PendingDecision,
    output: &mut W,
) -> io::Result<()> {
    writeln!(
        output,
        "Run {} in {}",
        pending.run_id,
        active.project.display()
    )?;
    writeln!(output, "{}", format_warnings(&pending.risks))?;
    prompt(output)
}

pub(super) fn prompt<W: Write>(output: &mut W) -> io::Result<()> {
    write!(output, "Approve this run? [y/n] ")?;
    output.flush()
}

/// Poll canonical terminal input without blocking the caller's status loop.
pub(super) fn poll_answer<R: BufRead, W: Write>(
    input: &mut R,
    output: &mut W,
) -> io::Result<Option<Option<bool>>> {
    use std::os::fd::AsRawFd;
    let mut descriptor = libc::pollfd {
        fd: std::io::stdin().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: descriptor points to one initialized pollfd for the duration of poll.
    let ready = unsafe { libc::poll(&mut descriptor, 1, 0) };
    if ready < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            return Ok(None);
        }
        return Err(error);
    }
    if ready == 0 {
        return Ok(None);
    }
    if descriptor.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
        return Ok(Some(None));
    }
    let mut answer = String::new();
    if input.read_line(&mut answer)? == 0 {
        return Ok(Some(None));
    }
    if let Some(answer) = parse_answer(&answer) {
        return Ok(Some(Some(answer)));
    }
    writeln!(output, "Please answer yes or no.")?;
    prompt(output)?;
    Ok(None)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use thot_engine::sandbox_repository::on_demand::State;

    fn active() -> Active {
        Active {
            version: 1,
            run: PathBuf::from("/project/runs/run-1"),
            project: PathBuf::from("/project"),
            run_id: "run-1".into(),
            pid: 7,
            start_identity: "start".into(),
            boot_id: "boot".into(),
            endpoint: Some("http://127.0.0.1:1234".into()),
        }
    }

    fn status() -> ControlStatus {
        ControlStatus {
            version: 1,
            run_id: "run-1".into(),
            project: PathBuf::from("/project"),
            state: State::AwaitingAuthorization,
            progress: 0,
            warnings: vec!["student-internet".into(), "unknown-risk".into()],
            error: None,
            digest: Some("digest-1".into()),
            attention: None,
        }
    }

    #[test]
    fn parses_only_explicit_yes_no_answers() {
        for answer in ["y", " YES ", "Yes"] {
            assert_eq!(parse_answer(answer), Some(true));
        }
        for answer in ["n", " NO ", "No"] {
            assert_eq!(parse_answer(answer), Some(false));
        }
        for answer in ["", "maybe", "yesterday"] {
            assert_eq!(parse_answer(answer), None);
        }
    }

    #[test]
    fn formats_warnings_in_order_and_keeps_unknown_ids() {
        let warnings = format_warnings(&status().warnings);
        assert!(warnings.starts_with("Internet access is enabled"));
        assert!(warnings.ends_with("unknown-risk"));
        assert!(warnings.find("Internet access").unwrap() < warnings.find("unknown-risk").unwrap());
    }

    #[test]
    fn requires_exact_pending_identity_digest_and_risks() {
        let active = active();
        let pending = PendingDecision::from_status(&active, &status()).unwrap();
        assert_eq!(pending.run_id, "run-1");
        assert_eq!(pending.risks, vec!["student-internet", "unknown-risk"]);
        let mut bad = status();
        bad.digest = None;
        assert!(PendingDecision::from_status(&active, &bad).is_err());
        let mut bad = status();
        bad.run_id = "other".into();
        assert!(PendingDecision::from_status(&active, &bad).is_err());
        let mut bad = status();
        bad.state = State::Running;
        assert!(PendingDecision::from_status(&active, &bad).is_err());
        let mut bad = status();
        bad.warnings.clear();
        assert!(PendingDecision::from_status(&active, &bad).is_err());
    }

    #[test]
    fn prompt_flushes_and_fallback_names_both_commands() {
        let mut output = Vec::new();
        begin(
            &active(),
            &PendingDecision::from_status(&active(), &status()).unwrap(),
            &mut output,
        )
        .unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("run-1 in /project"));
        assert!(text.contains("Approve this run? [y/n] "));
        let mut fallback = Vec::new();
        print_fallback(std::path::Path::new("/project"), &mut fallback).unwrap();
        let text = String::from_utf8(fallback).unwrap();
        assert!(
            text.contains("thot authorize --approve") && text.contains("thot authorize --refuse")
        );
    }
}
