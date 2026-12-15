//! Thot's reporting tool reads saved project runs and renders instructor and student reports.
//! Author: Codex; created and last edited 2026-12-15.

mod grades;
mod projection;
mod saved;
mod statistics;
mod tables;

use std::{error::Error, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Dispatch the report command from a project directory or a directory within it.
///
/// `cwd` is the starting directory for project discovery. `args` are the
/// operands and flags after `thot report`.
pub fn handle(cwd: &Path, args: &[String]) -> Result<()> {
    if let [option] = args
        && matches!(option.as_str(), "--help" | "-h")
    {
        println!("{HELP}");
        return Ok(());
    }
    if let [command, rest @ ..] = args
        && command == "grades"
    {
        return grades::handle(cwd, rest);
    }
    let (report, run_id, format) = tables::parse_args(args)?;
    let value = if report == tables::Report::Runs {
        statistics::runs(saved::paths(cwd)?.into_iter().map(saved::Run::open))?
    } else {
        match saved::select_optional(cwd, run_id.as_deref())? {
            Some(run) => statistics::build(&run, report),
            None if matches!(
                report,
                tables::Report::DeliveriesSummary
                    | tables::Report::DeliveryTests
                    | tables::Report::DeliveryChecks
            ) =>
            {
                serde_json::json!({"run_id": null, "deliveries": [], "test_names": [], "check_names": []})
            }
            None => {
                return Err("no runs are available; create a run before requesting reports".into());
            }
        }
    };
    tables::render(report, format, &value)
}

const HELP: &str = "\
thot report [expedients] [RUN_ID] [--csv|--yaml|--json]
thot report runs [--csv|--yaml|--json]
thot report deliveries [tests|checks] [RUN_ID] [--csv|--yaml|--json]
thot report test_stats|checks_stats|rubric_stats [RUN_ID] [--csv|--yaml|--json]
thot report grades --all [RUN_ID] [--output-dir DIR]
thot report grades --students|--professor --pdf [RUN_ID] [--output-dir DIR]
thot report grades --evaluation-items --csv [RUN_ID]";
