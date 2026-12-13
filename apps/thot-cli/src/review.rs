//! Purpose: Record immutable instructor decisions against completed on-demand runs.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

use chrono::Utc;
use std::{error::Error, path::Path};
use thot_engine::{
    control,
    grading::{self, ReviewRecord},
    sandbox_repository::on_demand as repository,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Record one pass/fail decision and refresh the frozen run's evaluation.
///
/// # Parameters
/// - `args`: run ID, student ID, review check ID, decision, and optional note.
pub fn handle(args: &[String]) -> Result<()> {
    if !(4..=5).contains(&args.len()) || !matches!(args[3].as_str(), "pass" | "fail") {
        return Err("usage: thot review RUN_ID STUDENT_ID CHECK_ID pass|fail [NOTE]".into());
    }
    let root = thot_core::on_demand::discover(Path::new("."), false)?;
    let run = repository::select(&root, Some(&args[0]))?;
    let (runtime, _, cache) = control::paths()?;
    let mut writer = repository::RunWriter::reopen(&run, &cache, &runtime)?;
    let reviewer =
        std::env::var("USER").map_err(|_| "USER must identify the instructor account")?;
    writer.record_review(
        &args[1],
        &args[2],
        ReviewRecord {
            decision: args[3] == "pass",
            reviewer,
            reviewed_at: Utc::now(),
            comment: args.get(4).cloned(),
        },
    )?;
    for evaluation in grading::evaluate_run(&run)? {
        writer.commit_evaluation(evaluation)?;
    }
    println!("Recorded {} review {} for {}", args[3], args[2], args[1]);
    Ok(())
}
