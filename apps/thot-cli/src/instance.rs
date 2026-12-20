use std::{fs, path::Path};
use thot_core::on_demand::discover;

/// List prepared and CSV-only assessment instance directories.
pub fn list(start: &Path, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if args.len() > 1 {
        return Err("usage: thot instance list [PROJECT]".into());
    }
    let project = args.first().map_or(start, Path::new);
    let root = discover(project, !args.is_empty())?;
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

/// Prepare a roster-only instance from its CSV.
pub fn prepare(start: &Path, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut project = None;
    let mut instance = None;
    let mut dry_run = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--project" => {
                index += 1;
                project = Some(args.get(index).ok_or("--project needs a path")?.as_str());
            }
            "--instance" | "--group" => {
                index += 1;
                instance = Some(args.get(index).ok_or("--instance needs an ID")?.as_str());
            }
            "--dry-run" => dry_run = true,
            value if !value.starts_with('-') && project.is_none() => project = Some(value),
            value => return Err(format!("unsupported prepare argument {value:?}").into()),
        }
        index += 1;
    }
    let root = discover(project.map_or(start, Path::new), project.is_some())?;
    let instances = root.join("instances");
    let id =
        match instance {
            Some(id) => id.to_owned(),
            None => {
                let candidates = fs::read_dir(&instances)?
                    .filter_map(Result::ok)
                    .filter(|entry| {
                        entry.file_type().is_ok_and(|t| t.is_dir())
                            && entry.path().join("students.csv").is_file()
                    })
                    .collect::<Vec<_>>();
                match candidates.as_slice() {
                    [entry] => entry.file_name().to_string_lossy().into_owned(),
                    [] => return Err(
                        "no students.csv roster found; specify an instance containing students.csv"
                            .into(),
                    ),
                    _ => {
                        return Err(format!(
                            "select an instance with --instance ({})",
                            candidates
                                .iter()
                                .map(|e| e.file_name().to_string_lossy().into_owned())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                        .into());
                    }
                }
            }
        };
    thot_core::on_demand::validate_id(&id, "instance")?;
    let directory = instances.join(&id);
    let roster_path = directory.join("students.csv");
    let csv = fs::read_to_string(&roster_path)?;
    let students = thot_core::on_demand::roster::parse_roster_csv(&csv)?;
    let assessment_path = root.join("definition/assessment.yaml");
    let assessment: serde_yaml::Value = serde_yaml::from_slice(&fs::read(&assessment_path)?)?;
    let needs_deliveries = assessment["deliveries"]
        .as_mapping()
        .is_some_and(|m| !m.is_empty());
    let mut instance_doc = serde_yaml::Mapping::new();
    instance_doc.insert("schema_version".into(), "thot.instance/v2".into());
    instance_doc.insert("instance_id".into(), id.as_str().into());
    instance_doc.insert(
        "students".into(),
        serde_yaml::Value::Sequence(students.clone()),
    );
    let output = serde_yaml::to_string(&serde_yaml::Value::Mapping(instance_doc))?;
    let target = directory.join("instance.yaml");
    if dry_run {
        println!(
            "Would write {} students to {}",
            students.len(),
            target.display()
        );
        print!("{output}");
        return Ok(());
    }
    fs::create_dir_all(&directory)?;
    if target.exists() {
        return Err(format!(
            "{} already exists; safe refresh is planned for Sprint 5",
            target.display()
        )
        .into());
    }
    let temp = directory.join(format!(".instance.yaml.{}.tmp", std::process::id()));
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    file.write_all(output.as_bytes())?;
    file.sync_all()?;
    fs::rename(&temp, &target)?;
    println!(
        "Prepared {} students in {}",
        students.len(),
        target.display()
    );
    if needs_deliveries {
        crate::deliveries::handle(&[
            "guess".into(),
            "--project".into(),
            root.to_string_lossy().into_owned(),
            "--instance".into(),
            id,
        ])?;
    }
    Ok(())
}
