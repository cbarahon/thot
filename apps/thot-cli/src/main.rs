//! The on-demand CLI. Independent inspection never starts the supervisor.
//! Author: Carlos; created 2026-10-22; last edited by Codex on 2026-12-15.
mod assignments;
mod deliveries;
mod instance;
mod jobs;
mod review;
use std::{error::Error, path::Path, process::ExitCode};
/// Dispatch one command in the independent on-demand CLI.
///
/// # Parameters
/// This entry point reads command-line arguments from the process environment.
fn main() -> ExitCode {
    run().unwrap_or_else(|error| {
        eprintln!("Error: {error}");
        ExitCode::FAILURE
    })
}

/// Run the command and return its exit code. An error always gives 1.
fn run() -> Result<ExitCode, Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let cwd = Path::new(".");
    match args.as_slice() {
  []=>help(),
  [flag] if flag=="--help" || flag=="-h"=>help(),
  [flag] if flag=="--version" || flag=="-V"=>println!("thot {}",env!("CARGO_PKG_VERSION")),
  [local,agent] if local=="local" && agent=="agent"=>{
   let engine=std::env::current_exe()?.parent().ok_or("executable directory missing")?.join("thot-engine");
   thot_engine::control::agent_main(&engine)?;
  },
  [command,args @ ..] if command=="run"=>return jobs::run(args).map_err(|error|std::io::Error::other(error.to_string()).into()),
  [command,args @ ..] if command=="validate"=>jobs::validate_project(args,false)?,
  [command,show,effective,args @ ..] if command=="config" && show=="show" && effective=="--effective"=>jobs::validate_project(args,true)?,
  [command,args @ ..] if command=="report"=>thot_reporting::handle(cwd,args)?,
  [command,args @ ..] if command=="review"=>review::handle(args)?,
  [command,subcommand,args @ ..] if command=="instance" && subcommand=="list"=>instance::list(cwd,args)?,
  [command,subcommand,args @ ..] if command=="instance" && subcommand=="prepare"=>instance::prepare(cwd,args)?,
  [command,subcommand,args @ ..] if command=="instance" && subcommand=="show"=>instance::show(cwd,args)?,
  [command,subcommand,args @ ..] if command=="instance" && subcommand=="review"=>instance::review(cwd,args)?,
  [command,subcommand,args @ ..] if command=="instance" && subcommand=="set"=>instance::set(cwd,args)?,
  [command,subcommand,args @ ..] if command=="instance" && subcommand=="assign"=>instance::assign(cwd,args)?,
  [command,args @ ..] if command=="deliveries"=>deliveries::handle(args).map_err(std::io::Error::other)?,
  [command,args @ ..] if command=="assignments"=>assignments::handle(args).map_err(std::io::Error::other)?,
  [command,args @ ..] if command=="status" || command=="log"=>{
   let (flags,ids):(Vec<_>,Vec<_>)=args.iter().map(String::as_str).partition(|a|a.starts_with('-'));
   let id=ids.first().copied();
   match flags.as_slice() {
    _ if ids.len()>1=>return Err(STATUS_USAGE.into()),
    []=>jobs::show(cwd,id)?,
    ["--watch"]=>return jobs::watch(cwd,id),
    ["--yaml"]=>jobs::inspect(cwd,id)?,
    _=>return Err(STATUS_USAGE.into()),
   }
  },
  [command,args @ ..] if command=="cancel" && args.len()<=1=>jobs::request_cancel(cwd,args.first().map(String::as_str))?,
  [command,choice] if command=="authorize" && (choice=="--approve" || choice=="--refuse")=>jobs::authorize(choice=="--approve")?,
  [command] if command=="cache"=>jobs::show_cache()?,
  [command,args @ ..] if command=="cleanup" && args.len()<=1=>{
   let run=jobs::chosen_run(cwd,args.first().map(String::as_str))?;
   thot_engine::recovery::cleanup_run(&run)?;
   println!("Removed verified inactive runtime for {}",run.display());
  },
  _=>return Err("unsupported command; use thot --help. Legacy daemon and VirtualBox commands are retired".into()),
 };
    Ok(ExitCode::SUCCESS)
}
const STATUS_USAGE: &str = "usage: thot status [RUN_ID] [--watch|--yaml]";
/// Print supported commands and their project-layout guidance.
///
/// # Parameters
/// This function does not accept parameters.
fn help() {
    println!(
        "Thot on-demand\n\n  thot instance list [PROJECT]\n  thot instance prepare [PROJECT] [--instance ID] [--dry-run]\n  thot instance show [PROJECT] --instance ID\n  thot instance review [PROJECT] --instance ID\n  thot instance set [--project PATH] --instance ID --student ID --property KEY --value VALUE\n  thot instance assign [--project PATH] --instance ID --student ID --delivery ID (--file NAME | --source ID --locator LOCATOR) [--name NAME]\n  thot validate [PROJECT] [--instance ID] [--group ID]\n  thot run [PROJECT] [--instance ID] [--group ID] [--student ID]... [--plan] [--yes]\n  thot run retry [RUN_ID] [--plan] [--student ID]... [--test ID]... [--yes]\n  thot run checks [RUN_ID]\n  thot deliveries guess [--project PATH] [--group ID] [--source ID] [--student ID]\n  thot deliveries list [PROJECT] [INSTANCE] SOURCE\n  thot deliveries get [PROJECT] [INSTANCE] SOURCE FILE_ID DESTINATION [NAME]\n  thot assignments import PROJECT INSTANCE STUDENT_ID DELIVERY_ID SOURCE_ID LOCATOR [NAME]\n  thot status [RUN_ID] [--watch|--yaml]\n  thot cancel [RUN_ID]\n  thot authorize --approve|--refuse\n  thot report [expedients] [RUN_ID] [--instance ID] [--csv|--yaml|--json]\n  thot report --help\n  thot report grades --all [RUN_ID] [--output-dir DIR]\n  thot report grades --students|--professor --pdf [RUN_ID] [--output-dir DIR]\n  thot report grades --evaluation-items --csv [RUN_ID]\n  thot review RUN_ID STUDENT_ID CHECK_ID pass|fail [NOTE]\n  thot cleanup [RUN_ID]\n  thot cache\n  thot config show --effective [PROJECT] [--instance ID] [--group ID]\n\nWhen `thot run` needs risk authorization, answer `Approve this run? [y/n]` in the launching terminal. Use `y`/`yes` to approve or `n`/`no` to refuse. With redirected input, use `thot authorize --approve|--refuse` from the project directory.\n\n`--student` runs only that student; repeat it for more. Without it, the whole class runs.\nInside `instances/ID/`, commands use that instance and its runs; `--instance` or a run ID selects another.\n`thot status` shows a table with a row per student and a column per test. `--watch` updates it until the run ends, and `--yaml` prints only the state of the run.\nExit codes of `thot run` and `thot status --watch`: 0 completed; 1 error, failed or cancelled; 3 completed, but some students need attention. `thot run` returns 0 when the run continues in the background.\n\n`thot run` starts a new run. `thot run retry` completes a finished one: it executes only the tests without a result, new students, new tests and changed submissions. `--test` repeats a test that has a result, and `--plan` only shows what it would do.\nOn the `local` platform the tests run directly on this computer. `--yes` accepts its warning and installs the packages that are missing without asking. It does not approve the risks of `thot authorize`.\n`thot run checks` refreshes an existing terminal run from saved evidence without rerunning tests.\n`thot report grades --all` writes the grades of a run to `grades/RUN_ID/`: `professor_grades.pdf` for the class, `moodle_grades.csv` to import into Moodle (one column per grade; a pending grade is empty) and one PDF per student in `students/`. `--students` or `--professor` with `--pdf` create only that PDF; `--evaluation-items --csv` prints the grades of the CSV.\n`thot cache` lists the prepared systems, the space they take and when they were last used.\nRun and recovery use one user agent and engine. Inspection reads stored files.\nUse the migrated project.yaml / definition/ / instances/ layout."
    );
}
