use std::{fs, path::Path};
use thot_core::on_demand::discover;

/// List prepared and CSV-only assessment instance directories.
pub fn list(start: &Path, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if args.len() > 1 {
        return Err("usage: thot instance list [PROJECT]".into());
    }
    let project = args.first().map_or(start, Path::new);
    let root = discover(project, args.first().is_some())?;
    let directory = root.join("instances");
    let mut found = Vec::new();
    if directory.is_dir() {
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path();
            let prepared = path.join("instance.yaml").is_file();
            let roster = path.join("students.csv").is_file();
            if prepared || roster {
                found.push((
                    entry.file_name().to_string_lossy().into_owned(),
                    prepared,
                    roster,
                ));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    if found.is_empty() {
        println!("No instances found under {}", directory.display());
    } else {
        for (id, prepared, roster) in found {
            println!(
                "{id}\t{}{}",
                if prepared {
                    "prepared"
                } else {
                    "needs preparation"
                },
                if roster { "\tstudents.csv" } else { "" }
            );
        }
    }
    Ok(())
}
