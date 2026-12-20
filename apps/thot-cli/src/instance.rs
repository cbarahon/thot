use serde_yaml::{Mapping, Value};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
};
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

/// Print the generated instance document for an explicit instance.
pub fn show(start: &Path, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let (root, id) = context(start, args)?;
    let path = root.join("instances").join(id).join("instance.yaml");
    let value: Value = serde_yaml::from_slice(&fs::read(&path)?)?;
    print!("{}", serde_yaml::to_string(&value)?);
    Ok(())
}

/// Show per-student delivery readiness and unresolved assignment rows.
pub fn review(start: &Path, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let (root, id) = context(start, args)?;
    let path = root.join("instances").join(&id).join("instance.yaml");
    let instance: Value = serde_yaml::from_slice(&fs::read(&path)?)?;
    let assessment: Value =
        serde_yaml::from_slice(&fs::read(root.join("definition/assessment.yaml"))?)?;
    let roles = assessment["deliveries"]
        .as_mapping()
        .into_iter()
        .flatten()
        .filter_map(|(key, _)| key.as_str())
        .collect::<Vec<_>>();
    println!(
        "Instance {id}: {} students, {} delivery roles",
        instance["students"].as_sequence().map_or(0, Vec::len),
        roles.len()
    );
    let assignments = instance["assignments"]
        .as_sequence()
        .cloned()
        .unwrap_or_default();
    let mut source_counts = BTreeMap::<String, usize>::new();
    let mut unresolved = 0;
    for assignment in &assignments {
        if assignment["student_id"].as_str().unwrap_or("").is_empty() {
            unresolved += 1;
        }
        if let Some(resources) = assignment["resources"].as_mapping() {
            for binding in resources.values() {
                if let Some(source) = binding["source"].as_str() {
                    *source_counts.entry(source.to_owned()).or_default() += 1;
                }
            }
        }
    }
    println!(
        "Recorded files: {}; unresolved rows: {unresolved}",
        source_counts.values().sum::<usize>()
    );
    for (source, count) in source_counts {
        println!("source\t{source}\t{count}");
    }
    for student in instance["students"].as_sequence().into_iter().flatten() {
        let id = student["student_id"].as_str().unwrap_or("");
        let resources = assignments
            .iter()
            .find(|row| row["student_id"].as_str() == Some(id))
            .and_then(|row| row["resources"].as_mapping());
        for role in &roles {
            println!(
                "{id}\t{role}\t{}",
                if resources
                    .and_then(|map| map.get(Value::from(*role)))
                    .is_some()
                {
                    "assigned"
                } else {
                    "missing"
                }
            );
        }
    }
    for assignment in &assignments {
        if assignment["student_id"].as_str().unwrap_or("").is_empty() {
            println!(
                "unresolved\t{}",
                serde_yaml::to_string(&assignment["resources"])?.trim()
            );
        }
    }
    Ok(())
}

/// Set one exact student property through the persistent override file.
pub fn set(start: &Path, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let options = options(args)?;
    check_options(
        &options,
        &["project", "instance", "student", "property", "value"],
    )?;
    let root = thot_core::on_demand::discover(Path::new(required(&options, "project")?), true)?;
    let id = required(&options, "instance")?;
    let student = required(&options, "student")?;
    let property = required(&options, "property")?;
    let value = required(&options, "value")?;
    if property.is_empty() || matches!(property, "student_id" | "name" | "email" | "resources") {
        return Err("property must be a nonempty student property name".into());
    }
    println!("Proposed property correction: {student}.{property} = {value:?}");
    update_override(
        &root,
        id,
        student,
        "properties",
        property,
        Value::String(value.to_owned()),
    )?;
    let _ = start;
    Ok(())
}

/// Assign an inventoried or explicitly selected source locator to one student role.
pub fn assign(start: &Path, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let options = options(args)?;
    check_options(
        &options,
        &[
            "project", "instance", "student", "delivery", "source", "locator", "name",
        ],
    )?;
    let root = thot_core::on_demand::discover(Path::new(required(&options, "project")?), true)?;
    let id = required(&options, "instance")?;
    let student = required(&options, "student")?;
    let role = required(&options, "delivery")?;
    let source = required(&options, "source")?;
    let locator = required(&options, "locator")?;
    let name = options.get("name");
    let directory = root.join("instances").join(id);
    let _lock = InstanceLock::acquire(&directory)?;
    let instance_path = directory.join("instance.yaml");
    let mut instance: Value = serde_yaml::from_slice(&fs::read(&instance_path)?)?;
    let assessment: Value =
        serde_yaml::from_slice(&fs::read(root.join("definition/assessment.yaml"))?)?;
    if assessment["deliveries"].get(role).is_none() {
        return Err(format!("unknown logical delivery {role:?}").into());
    }
    if !instance["students"].as_sequence().is_some_and(|rows| {
        rows.iter()
            .any(|row| row["student_id"].as_str() == Some(student))
    }) {
        return Err(format!("unknown student ID {student:?}").into());
    }
    if instance["sources"][source].is_null() {
        return Err(format!("unknown source {source:?}").into());
    }
    match instance["sources"][source]["kind"].as_str() {
        Some("local") => {
            let relative = locator
                .strip_prefix("file:")
                .ok_or("local assignments require a file: locator")?;
            thot_core::on_demand::validate_local_path(relative, "locator")?;
            let source_root = instance["sources"][source]["path"]
                .as_str()
                .unwrap_or("deliveries");
            thot_core::on_demand::validate_local_path(source_root, "source.path")?;
            if source_root != "deliveries" && !source_root.starts_with("deliveries/") {
                return Err("local source.path must be inside deliveries/".into());
            }
            let inventory = thot_delivery::inventory::local_files(&directory.join(source_root))?;
            if !inventory.iter().any(|(path, _)| path == relative) {
                return Err(
                    format!("local locator {relative:?} is absent from source {source:?}").into(),
                );
            }
        }
        Some("gdrive") => {
            let folder = thot_delivery::drive::parse_folder_url(
                instance["sources"][source]["folder_url"]
                    .as_str()
                    .ok_or("Drive folder_url missing")?,
            )
            .map_err(|error| error.reason)?;
            let provider_id = locator
                .strip_prefix("gdrive:")
                .ok_or("Drive assignments require a gdrive: locator")?;
            if provider_id.is_empty()
                || provider_id.len() > 256
                || !provider_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            {
                return Err("invalid Drive file ID".into());
            }
            let mut auth =
                thot_delivery::drive::HostAuth::load(true).map_err(|error| error.reason)?;
            let files =
                thot_delivery::drive::list(&folder, &mut auth).map_err(|error| error.reason)?;
            if !files.iter().any(|file| file.provider_id == provider_id) {
                return Err(format!(
                    "Drive locator {provider_id:?} is absent from source {source:?}"
                )
                .into());
            }
        }
        _ => return Err("unsupported source kind".into()),
    }
    if name
        .is_some_and(|value| value.is_empty() || value.len() > 255 || value.contains(['/', '\0']))
    {
        return Err("name must be a display filename without separators".into());
    }
    println!("Proposed delivery correction: {student}.{role} = {source}:{locator}");
    if !instance["assignments"].is_sequence() {
        instance["assignments"] = Value::Sequence(Vec::new());
    }
    let assignments = instance["assignments"].as_sequence_mut().unwrap();
    let mut index = assignments
        .iter()
        .position(|row| row["student_id"].as_str() == Some(student));
    if index.is_none() {
        assignments.push(Value::Mapping(Mapping::from_iter([
            (Value::from("student_id"), Value::from(student)),
            (Value::from("resources"), Value::Mapping(Mapping::new())),
        ])));
        index = Some(assignments.len() - 1);
    }
    let mut binding = Mapping::new();
    binding.insert(Value::from("source"), Value::from(source));
    binding.insert(Value::from("locator"), Value::from(locator));
    if let Some(name) = name {
        binding.insert(Value::from("name"), Value::from(name.as_str()));
    }
    assignments[index.unwrap()]["resources"][role] = Value::Mapping(binding.clone());
    update_overrides_and_instance(
        &root,
        id,
        student,
        "deliveries",
        role,
        Value::Mapping(binding),
        instance,
    )?;
    let _ = start;
    Ok(())
}

fn context(start: &Path, args: &[String]) -> Result<(PathBuf, String), Box<dyn std::error::Error>> {
    let options = options(args)?;
    check_options(&options, &["project", "instance"])?;
    let root = thot_core::on_demand::discover(
        options.get("project").map_or(start, Path::new),
        options.contains_key("project"),
    )?;
    let id = required(&options, "instance")?.to_owned();
    thot_core::on_demand::validate_id(&id, "instance")?;
    Ok((root, id))
}

fn options(args: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut result = BTreeMap::new();
    let mut index = 0;
    while index < args.len() {
        let key = args[index]
            .strip_prefix("--")
            .ok_or_else(|| format!("expected option, got {:?}", args[index]))?;
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("--{key} requires a value"))?;
        if result.insert(key.to_owned(), value.clone()).is_some() {
            return Err(format!("--{key} was repeated"));
        }
        index += 2;
    }
    Ok(result)
}

fn required<'a>(options: &'a BTreeMap<String, String>, key: &str) -> Result<&'a str, String> {
    options
        .get(key)
        .map(String::as_str)
        .ok_or_else(|| format!("--{key} is required"))
}

fn check_options(options: &BTreeMap<String, String>, allowed: &[&str]) -> Result<(), String> {
    if let Some(key) = options.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("unknown option --{key}"));
    }
    Ok(())
}

fn update_override(
    root: &Path,
    id: &str,
    student: &str,
    section: &str,
    key: &str,
    value: Value,
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = root.join("instances").join(id);
    let _lock = InstanceLock::acquire(&directory)?;
    let path = root.join("instances").join(id).join("instance.yaml");
    let mut instance: Value = serde_yaml::from_slice(&fs::read(&path)?)?;
    if !instance["students"].as_sequence().is_some_and(|rows| {
        rows.iter()
            .any(|row| row["student_id"].as_str() == Some(student))
    }) {
        return Err(format!("unknown student ID {student:?}").into());
    }
    if section == "properties" {
        let row = instance["students"]
            .as_sequence_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["student_id"].as_str() == Some(student))
            .unwrap();
        if !row["properties"].is_mapping() {
            row["properties"] = Value::Mapping(Mapping::new());
        }
        row["properties"][key] = value.clone();
    }
    update_overrides_and_instance(root, id, student, section, key, value, instance)
}

fn update_overrides_and_instance(
    root: &Path,
    id: &str,
    student: &str,
    section: &str,
    key: &str,
    value: Value,
    instance: Value,
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = root.join("instances").join(id);
    let instance_path = directory.join("instance.yaml");
    let metadata = fs::symlink_metadata(&instance_path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("instance document must be a regular file".into());
    }
    let current = fs::read(&instance_path)?;
    let state_path = directory.join(".instance-state.yaml");
    let managed = if state_path.is_file() {
        let state: Value = serde_yaml::from_slice(&fs::read(&state_path)?)?;
        if state["output_sha256"].as_str() != Some(&digest(&current)) {
            return Err(
                "instance has manual edits; refusing to replace it with an override".into(),
            );
        }
        true
    } else {
        false
    };
    let override_path = directory.join("overrides.yaml");
    let mut overrides: Value = if override_path.is_file() {
        serde_yaml::from_slice(&fs::read(&override_path)?)?
    } else {
        serde_yaml::from_str("schema_version: thot.instance-overrides/v1\nstudents: {}\n")?
    };
    if !overrides["students"].is_mapping() {
        return Err("overrides.yaml students must be a mapping".into());
    }
    if !overrides["students"][student].is_mapping() {
        overrides["students"][student] = Value::Mapping(Mapping::new());
    }
    if !overrides["students"][student][section].is_mapping() {
        overrides["students"][student][section] = Value::Mapping(Mapping::new());
    }
    overrides["students"][student][section][key] = value;
    atomic_write(
        &override_path,
        serde_yaml::to_string(&overrides)?.as_bytes(),
    )?;
    let bytes = serde_yaml::to_string(&instance)?.into_bytes();
    if bytes != current {
        let backup = directory.join(format!(
            "instance.bak_{}",
            chrono::Utc::now().format("%Y%m%d_%H%M%S_%9f")
        ));
        fs::copy(&instance_path, &backup)?;
        crate::assignments::atomic_replace(
            &instance_path,
            &bytes,
            metadata.permissions().mode() & 0o777,
        )?;
    }
    if managed {
        update_state(&directory, &bytes, &preparation_input_digest(root, id)?)?;
    }
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let temporary = path.with_file_name(format!(
        ".{}.{}.tmp",
        path.file_name().unwrap().to_string_lossy(),
        uuid::Uuid::new_v4()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    use std::io::Write;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    fs::File::open(path.parent().unwrap())?.sync_all()?;
    Ok(())
}

pub(crate) struct InstanceLock(fs::File);
impl InstanceLock {
    pub(crate) fn acquire(directory: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        fs::create_dir_all(directory)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(directory.join(".instance.lock"))?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Self(file))
    }
}
impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    fn project() -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("thot-instance-refresh-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("definition")).unwrap();
        fs::create_dir_all(root.join("instances/demo")).unwrap();
        fs::write(
            root.join("project.yaml"),
            "schema_version: thot.project/v1\nproject_id: fixture\nname: Fixture\n",
        )
        .unwrap();
        fs::write(
            root.join("definition/assessment.yaml"),
            "schema_version: thot.assessment/v1\ndeliveries: {}\n",
        )
        .unwrap();
        fs::write(
            root.join("instances/demo/students.csv"),
            "student_id,name,api_ip\ns01,Alex,https://api.example.test\n",
        )
        .unwrap();
        root
    }

    #[test]
    fn refresh_replays_overrides_and_rejects_manual_edits() {
        let root = project();
        prepare(&root, &["--instance".into(), "demo".into()]).unwrap();
        set(
            &root,
            &[
                "--project".into(),
                root.to_string_lossy().into_owned(),
                "--instance".into(),
                "demo".into(),
                "--student".into(),
                "s01".into(),
                "--property".into(),
                "api_ip".into(),
                "--value".into(),
                "https://override.example.test".into(),
            ],
        )
        .unwrap();
        let backups_before = fs::read_dir(root.join("instances/demo"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("instance.bak_")
            })
            .count();
        prepare(&root, &["--instance".into(), "demo".into()]).unwrap();
        let backups_after = fs::read_dir(root.join("instances/demo"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("instance.bak_")
            })
            .count();
        assert_eq!(backups_after, backups_before);
        assert!(
            fs::read_dir(root.join("instances/demo"))
                .unwrap()
                .filter_map(Result::ok)
                .any(|entry| entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("instance.bak_"))
        );
        fs::write(root.join("instances/demo/students.csv"), "student_id,name,api_ip\ns01,Alex,https://api.example.test\ns02,Sam,https://api2.example.test\n").unwrap();
        prepare(&root, &["--instance".into(), "demo".into()]).unwrap();
        let path = root.join("instances/demo/instance.yaml");
        let instance: Value = serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(instance["students"].as_sequence().unwrap().len(), 2);
        assert_eq!(
            instance["students"][0]["properties"]["api_ip"],
            "https://override.example.test"
        );
        let before_stale_override = fs::read(&path).unwrap();
        fs::write(
            root.join("instances/demo/students.csv"),
            "student_id,name,api_ip\ns02,Sam,https://api2.example.test\n",
        )
        .unwrap();
        assert!(prepare(&root, &["--instance".into(), "demo".into()]).is_err());
        assert_eq!(fs::read(&path).unwrap(), before_stale_override);
        fs::write(&path, "# manual edit\n").unwrap();
        assert!(prepare(&root, &["--instance".into(), "demo".into()]).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn dry_run_does_not_create_instance_lock_or_state() {
        let root = project();
        prepare(
            &root,
            &["--instance".into(), "demo".into(), "--dry-run".into()],
        )
        .unwrap();
        let directory = root.join("instances/demo");
        assert!(!directory.join("instance.yaml").exists());
        assert!(!directory.join(".instance.lock").exists());
        assert!(!directory.join(".instance-state.yaml").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn assign_persists_a_delivery_override_and_updates_generated_instance() {
        let root = project();
        let directory = root.join("instances/demo");
        fs::write(
            root.join("definition/assessment.yaml"),
            "schema_version: thot.assessment/v1\ndeliveries: {ova: {kind: file}}\n",
        )
        .unwrap();
        let instance: Value = serde_yaml::from_str(
            "schema_version: thot.instance/v2\ninstance_id: demo\nstudents: [{student_id: s01, name: Alex}]\nsources: {local: {kind: local}}\nassignments: []\n",
        )
        .unwrap();
        fs::write(
            directory.join("instance.yaml"),
            serde_yaml::to_string(&instance).unwrap(),
        )
        .unwrap();
        fs::create_dir_all(directory.join("deliveries/nested")).unwrap();
        fs::write(directory.join("deliveries/nested/s01.ova"), b"ova").unwrap();
        assign(
            &root,
            &[
                "--project".into(),
                root.to_string_lossy().into_owned(),
                "--instance".into(),
                "demo".into(),
                "--student".into(),
                "s01".into(),
                "--delivery".into(),
                "ova".into(),
                "--source".into(),
                "local".into(),
                "--locator".into(),
                "file:nested/s01.ova".into(),
            ],
        )
        .unwrap();
        let updated: Value =
            serde_yaml::from_slice(&fs::read(directory.join("instance.yaml")).unwrap()).unwrap();
        assert_eq!(
            updated["assignments"][0]["resources"]["ova"]["locator"],
            "file:nested/s01.ova"
        );
        let overrides: Value =
            serde_yaml::from_slice(&fs::read(directory.join("overrides.yaml")).unwrap()).unwrap();
        assert_eq!(
            overrides["students"]["s01"]["deliveries"]["ova"]["source"],
            "local"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn instance_lock_serializes_writers() {
        use std::{sync::mpsc, time::Duration};
        let root = project();
        let directory = root.join("instances/demo");
        let first = InstanceLock::acquire(&directory).unwrap();
        let second_directory = directory.clone();
        let (sender, receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _second = InstanceLock::acquire(&second_directory).unwrap();
            sender.send(()).unwrap();
        });
        assert!(receiver.recv_timeout(Duration::from_millis(25)).is_err());
        drop(first);
        receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        worker.join().unwrap();
        let _ = fs::remove_dir_all(root);
    }
}

fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn update_state(
    directory: &Path,
    output: &[u8],
    input_digest: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let state = serde_yaml::to_string(
        &serde_json::json!({"schema_version":"thot.instance-state/v1","input_sha256":input_digest,"output_sha256":digest(output)}),
    )?;
    atomic_write(&directory.join(".instance-state.yaml"), state.as_bytes())
}

pub(crate) fn preparation_input_digest(
    root: &Path,
    id: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    use sha2::{Digest, Sha256};
    let directory = root.join("instances").join(id);
    let paths = [
        directory.join("students.csv"),
        root.join("sources.yaml"),
        directory.join("sources.yaml"),
        root.join("definition/assessment.yaml"),
        directory.join("overrides.yaml"),
    ];
    let mut hasher = Sha256::new();
    for path in paths {
        hasher.update(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .as_bytes(),
        );
        match fs::read(path) {
            Ok(bytes) => {
                hasher.update([1]);
                hasher.update(bytes);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => hasher.update([0]),
            Err(error) => return Err(error.into()),
        }
        hasher.update([0xff]);
    }
    Ok(format!("{:x}", hasher.finalize()))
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
    fs::create_dir_all(&directory)?;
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
    instance_doc.insert("assignments".into(), Value::Sequence(Vec::new()));
    let target = directory.join("instance.yaml");
    if target.is_file() {
        let current: Value = serde_yaml::from_slice(&fs::read(&target)?)?;
        if let Some(sources) = current.get("sources") {
            instance_doc.insert(Value::from("sources"), sources.clone());
        }
    }
    let output = serde_yaml::to_string(&serde_yaml::Value::Mapping(instance_doc))?;
    if dry_run {
        preview(&target, &output, &students)?;
        return Ok(());
    }
    let _lock = InstanceLock::acquire(&directory)?;
    if target.is_file() && !needs_deliveries {
        let current = fs::read(&target)?;
        let state_path = directory.join(".instance-state.yaml");
        if !state_path.is_file() {
            return Err(format!(
                "{} is unmanaged; refusing to overwrite it",
                target.display()
            )
            .into());
        }
        let state: Value = serde_yaml::from_slice(&fs::read(state_path)?)?;
        if state["output_sha256"].as_str() != Some(&digest(&current)) {
            return Err(format!(
                "{} differs from the last generated version; refusing to overwrite manual edits",
                target.display()
            )
            .into());
        }
        let mut candidate: Value = serde_yaml::from_str(&output)?;
        let override_path = directory.join("overrides.yaml");
        if override_path.is_file() {
            let overrides: Value = serde_yaml::from_slice(&fs::read(override_path)?)?;
            apply_overrides(&mut candidate, &overrides, &assessment)?;
        }
        let current_value: Value = serde_yaml::from_slice(&current)?;
        if candidate == current_value {
            update_state(&directory, &current, &preparation_input_digest(&root, &id)?)?;
            println!(
                "{} already matches current inputs; no instance write needed",
                target.display()
            );
            return Ok(());
        }
    }
    let previous = if target.exists() {
        let current = fs::read(&target)?;
        let state_path = directory.join(".instance-state.yaml");
        if !state_path.is_file() {
            return Err(format!(
                "{} is unmanaged; add corrections to overrides.yaml or inspect before refreshing",
                target.display()
            )
            .into());
        }
        let state: Value = serde_yaml::from_slice(&fs::read(state_path)?)?;
        if state["output_sha256"].as_str() != Some(&digest(&current)) {
            return Err(format!(
                "{} differs from the last generated version; refusing to overwrite manual edits",
                target.display()
            )
            .into());
        }
        let backup = directory.join(format!(
            "instance.bak_{}",
            chrono::Utc::now().format("%Y%m%d_%H%M%S_%9f")
        ));
        fs::copy(&target, &backup)?;
        Some(backup)
    } else {
        None
    };
    if target.exists() {
        let metadata = fs::symlink_metadata(&target)?;
        crate::assignments::atomic_replace(
            &target,
            output.as_bytes(),
            metadata.permissions().mode() & 0o777,
        )?;
    } else {
        atomic_write(&target, output.as_bytes())?;
    }
    let finalized = (|| -> Result<(), Box<dyn std::error::Error>> {
        if needs_deliveries {
            crate::deliveries::guess_for_prepare(&[
                "--project".into(),
                root.to_string_lossy().into_owned(),
                "--instance".into(),
                id.clone(),
            ])?;
        }
        let mut prepared: Value = serde_yaml::from_slice(&fs::read(&target)?)?;
        let override_path = directory.join("overrides.yaml");
        if override_path.is_file() {
            let overrides: Value = serde_yaml::from_slice(&fs::read(&override_path)?)?;
            apply_overrides(&mut prepared, &overrides, &assessment)?;
            let bytes = serde_yaml::to_string(&prepared)?.into_bytes();
            let metadata = fs::symlink_metadata(&target)?;
            crate::assignments::atomic_replace(
                &target,
                &bytes,
                metadata.permissions().mode() & 0o777,
            )?;
        }
        update_state(
            &directory,
            &fs::read(&target)?,
            &preparation_input_digest(&root, &id)?,
        )?;
        Ok(())
    })();
    if let Err(error) = finalized {
        if let Some(backup) = &previous {
            let bytes = fs::read(backup)?;
            let metadata = fs::symlink_metadata(&target)?;
            crate::assignments::atomic_replace(
                &target,
                &bytes,
                metadata.permissions().mode() & 0o777,
            )?;
        } else {
            let _ = fs::remove_file(&target);
            let _ = fs::remove_file(directory.join(".instance-state.yaml"));
        }
        return Err(error);
    }
    println!(
        "Prepared/refreshed {} students in {}",
        students.len(),
        target.display()
    );
    if let Some(backup) = previous {
        println!(
            "Refreshed instance; previous version saved to {}",
            backup.display()
        );
    }
    Ok(())
}

fn preview(
    target: &Path,
    candidate: &str,
    students: &[Value],
) -> Result<(), Box<dyn std::error::Error>> {
    let candidate_ids = students
        .iter()
        .filter_map(|row| row["student_id"].as_str())
        .collect::<std::collections::BTreeSet<_>>();
    if target.is_file() {
        let old: Value = serde_yaml::from_slice(&fs::read(target)?)?;
        let old_ids = old["students"]
            .as_sequence()
            .into_iter()
            .flatten()
            .filter_map(|row| row["student_id"].as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let added = candidate_ids
            .difference(&old_ids)
            .copied()
            .collect::<Vec<_>>();
        let removed = old_ids
            .difference(&candidate_ids)
            .copied()
            .collect::<Vec<_>>();
        println!(
            "Preview {}: {} students; added {:?}; removed {:?}. No files or inventory were changed.",
            target.display(),
            candidate_ids.len(),
            added,
            removed
        );
    } else {
        println!(
            "Preview {}: create with {} students. No files or inventory were changed.",
            target.display(),
            candidate_ids.len()
        );
    }
    let _ = candidate;
    Ok(())
}

fn apply_overrides(
    instance: &mut Value,
    overrides: &Value,
    assessment: &Value,
) -> Result<(), String> {
    if overrides["schema_version"].as_str() != Some("thot.instance-overrides/v1") {
        return Err("overrides.yaml has an unsupported schema_version".into());
    }
    let students = overrides["students"]
        .as_mapping()
        .ok_or("overrides.yaml students must be a mapping")?;
    let mut roster = instance["students"]
        .as_sequence()
        .cloned()
        .ok_or("instance students must be a sequence")?;
    let sources = instance["sources"].clone();
    let mut assignments = instance["assignments"]
        .as_sequence()
        .cloned()
        .unwrap_or_default();
    for (student_key, correction) in students {
        let student_id = student_key
            .as_str()
            .ok_or("override student IDs must be strings")?;
        let row = roster
            .iter_mut()
            .find(|row| row["student_id"].as_str() == Some(student_id))
            .ok_or_else(|| format!("orphaned override for removed student {student_id:?}"))?;
        if let Some(properties) = correction["properties"].as_mapping() {
            if !row["properties"].is_mapping() {
                row["properties"] = Value::Mapping(Mapping::new());
            }
            for (key, value) in properties {
                row["properties"][key.clone()] = value.clone();
            }
        }
        if let Some(deliveries) = correction["deliveries"].as_mapping() {
            for (role_key, binding) in deliveries {
                let role = role_key
                    .as_str()
                    .ok_or("override delivery IDs must be strings")?;
                if assessment["deliveries"].get(role).is_none() {
                    return Err(format!(
                        "orphaned override for removed delivery role {role:?}"
                    ));
                }
                if sources
                    .get(binding["source"].as_str().unwrap_or(""))
                    .is_none()
                {
                    return Err(format!(
                        "override for {student_id:?}/{role:?} uses an unknown source"
                    ));
                }
                let source_id = binding["source"].as_str().unwrap_or("");
                let locator = binding["locator"].as_str().ok_or_else(|| {
                    format!("override for {student_id:?}/{role:?} needs a locator")
                })?;
                let inventoried = assignments.iter().any(|assignment| {
                    assignment["resources"]
                        .as_mapping()
                        .is_some_and(|resources| {
                            resources.values().any(|resource| {
                                resource["source"].as_str() == Some(source_id)
                                    && resource["locator"].as_str() == Some(locator)
                            })
                        })
                });
                if !inventoried {
                    return Err(format!(
                        "stale delivery override for {student_id:?}/{role:?}: {source_id}:{locator} is not in the current inventory"
                    ));
                }
                let index = assignments
                    .iter()
                    .position(|row| row["student_id"].as_str() == Some(student_id));
                if index.is_none() {
                    assignments.push(Value::Mapping(Mapping::from_iter([
                        (Value::from("student_id"), Value::from(student_id)),
                        (Value::from("resources"), Value::Mapping(Mapping::new())),
                    ])));
                }
                let index = index.unwrap_or(assignments.len() - 1);
                assignments[index]["resources"][role] = binding.clone();
            }
        }
    }
    instance["students"] = Value::Sequence(roster);
    instance["assignments"] = Value::Sequence(assignments);
    Ok(())
}
