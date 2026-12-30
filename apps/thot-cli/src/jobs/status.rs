//! `thot status`: the state of a run and the table of its students and tests.
use super::{Result, chosen_run, finished, print_attention};
use std::{
    io::{IsTerminal, Write},
    path::Path,
    process::ExitCode,
    time::Duration,
};
use thot_engine::sandbox_repository::on_demand::{self as repository, State, Status};
use thot_reporting::progress::{Progress, Screen};

/// Print the state of a run and its table once.
///
/// # Parameters
/// - `start`: folder where the command runs.
/// - `id`: run ID. Without it, the run in progress or the latest.
pub fn show(start: &Path, id: Option<&str>) -> Result<()> {
    let run = chosen_run(start, id)?;
    let status = repository::read_status(&run)?;
    let screen = Screen {
        height: None,
        ..Screen::detect()
    };
    match read(&run, &status) {
        Ok(progress) => print!("{}", page(&status, progress.as_ref(), &screen)),
        Err(error) => {
            print!("{}", page(&status, None, &screen));
            eprintln!("The table cannot be shown: {error}");
        }
    }
    print_attention(status.attention.as_ref());
    Ok(())
}

/// Show a run until it ends. A terminal shows the table all the time; a file gets one line for
/// each change, and the table at the end.
///
/// The exit code tells how the run ended: 0 completed, 1 failed or cancelled, 3 completed
/// with students who need attention.
///
/// # Parameters
/// - `start`: folder where the command runs.
/// - `id`: run ID. Without it, the run in progress or the latest.
pub fn watch(start: &Path, id: Option<&str>) -> Result<ExitCode> {
    let run = chosen_run(start, id)?;
    let terminal = std::io::stdout().is_terminal();
    let mut last = String::new();
    loop {
        let status = repository::read_status(&run)?;
        if status.state.terminal() {
            if terminal && !last.is_empty() {
                clear()?;
            }
            show(start, Some(&status.run_id))?;
            return Ok(finished(&status));
        }
        // The files can change while they are read. The next attempt finds them complete.
        if let Ok(progress) = read(&run, &status) {
            let text = if terminal {
                let mut screen = Screen::detect();
                // Lines used by the state of the run and by the cursor.
                screen.height = screen.height.map(|height| height.saturating_sub(4));
                page(&status, progress.as_ref(), &screen)
            } else {
                heading(&status, progress.as_ref())
            };
            if text != last {
                if terminal {
                    clear()?;
                }
                print!("{text}");
                std::io::stdout().flush()?;
                last = text;
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Read the table, once the run has a plan.
fn read(run: &Path, status: &Status) -> Result<Option<Progress>> {
    if matches!(status.state, State::Starting | State::Validating) {
        return Ok(None);
    }
    Progress::read(run, chrono::Utc::now())
}

/// Move to the beginning of an empty screen.
fn clear() -> std::io::Result<()> {
    print!("\x1b[H\x1b[2J");
    std::io::stdout().flush()
}

fn page(status: &Status, progress: Option<&Progress>, screen: &Screen) -> String {
    let mut text = heading(status, progress);
    if let Some(progress) = progress {
        text.push('\n');
        text.push_str(&progress.render(screen));
    }
    text
}

/// Describe the state of a run in one line, and what the professor has to know or do.
fn heading(status: &Status, progress: Option<&Progress>) -> String {
    let state = match status.state {
        State::Starting => "starting",
        State::Validating => "preparing",
        State::AwaitingAuthorization => "waiting for authorization",
        State::Running => "running",
        State::Completed => "completed",
        State::Failed => "failed",
        State::Cancelled => "cancelled",
    };
    let mut text = format!("Run {}", status.run_id);
    if let Some(instance) = &status.group {
        text.push_str(&format!(" of {instance}"));
    }
    text.push_str(&format!(": {state}"));
    if let Some(progress) = progress {
        let (ended, all) = progress.ended();
        text.push_str(&format!(", {ended} of {all} tests ended"));
    }
    text.push('\n');
    if status.state == State::AwaitingAuthorization {
        text.push_str("Use thot authorize --approve or thot authorize --refuse\n");
    }
    if let Some(error) = &status.error {
        text.push_str(&format!("Error: {error}\n"));
    }
    if let Some(error) = &status.retry_error {
        text.push_str(&format!("The last retry did not start: {error}\n"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_tells_the_state_and_what_to_do() {
        let mut status: Status = serde_json::from_value(serde_json::json!({
            "schema_version":"thot.status/v3", "run_id":"run_1", "group":"demo",
            "state":"awaiting_authorization", "updated_at":"2026-12-30T10:00:00Z",
            "committed_attempts":0, "error":null
        }))
        .unwrap();
        assert_eq!(
            heading(&status, None),
            "Run run_1 of demo: waiting for authorization\nUse thot authorize --approve or thot authorize --refuse\n"
        );
        status.state = State::Failed;
        status.error = Some("no image".into());
        assert_eq!(
            heading(&status, None),
            "Run run_1 of demo: failed\nError: no image\n"
        );
    }
}
