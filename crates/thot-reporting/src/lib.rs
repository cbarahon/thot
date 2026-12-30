//! Thot's reporting tool reads saved project runs and renders instructor and student reports.
//! Author: Codex; created and last edited 2026-12-15.

mod grades;
pub mod progress;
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
    let mut filtered = Vec::new();
    let mut instance = None;
    let mut args_iter = args.iter();
    while let Some(arg) = args_iter.next() {
        if arg == "--instance" {
            if instance.is_some() {
                return Err("--instance was repeated".into());
            }
            instance = Some(args_iter.next().ok_or("--instance needs an ID")?.as_str());
        } else {
            filtered.push(arg.clone());
        }
    }
    let (report, run_id, format) = tables::parse_args(&filtered)?;
    let value = if report == tables::Report::Runs {
        let nested = saved::enclosing_instance(cwd)?;
        let instance = instance.or(nested.as_deref());
        let (paths, others): (Vec<_>, Vec<_>) = saved::paths(cwd)?
            .into_iter()
            .partition(|path| saved::readable(path));
        if !others.is_empty() {
            eprintln!(
                "Not listed: {} run(s) that this version of Thot cannot read. Use \
                 thot report RUN_ID to see why.",
                others.len()
            );
        }
        let runs = paths
            .into_iter()
            .map(saved::Run::open)
            .collect::<Result<Vec<_>>>()?;
        let runs = runs.into_iter().filter(|run| {
            instance.is_none_or(|selected| run.status.group.as_deref() == Some(selected))
        });
        statistics::runs(runs.map(Ok))?
    } else {
        match if let Some(instance) = instance {
            saved::select_instance(cwd, run_id.as_deref(), instance)?
        } else {
            saved::select_optional(cwd, run_id.as_deref())?
        } {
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
                return Err(saved::no_runs(cwd));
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
