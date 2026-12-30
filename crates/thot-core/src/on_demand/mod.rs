//! Project discovery, composition and layer resolution for on-demand assessments.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.

pub mod frozen;
mod relative;
pub mod roster;
mod settings;
pub mod standalone;
pub mod student;
mod yaml;

use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub use relative::RelativePath;
use serde_yaml::Value;
pub use settings::{
    TEST_SETTINGS, resolve_settings, validate_effective, validate_image_url, validate_sha512,
    validate_test_settings,
};
pub use yaml::{Document, keys, list, map, string};

pub type Result<T> = std::result::Result<T, String>;

pub struct Installation {
    pub system: PathBuf,
    pub user: Option<PathBuf>,
    pub catalog: PathBuf,
    pub native: PathBuf,
}

impl Installation {
    pub fn installed() -> Self {
        let user = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|path| path.join("thot"));
        Self {
            system: "/etc/thot".into(),
            user,
            catalog: "/usr/local/share/thot/plan-catalog".into(),
            native: "/usr/local/share/thot/native".into(),
        }
    }

    /// Describe where configuration came from without saving a location of this computer.
    ///
    /// Project files are relative to the project. Installed files start with the name of
    /// their folder: `<system>`, `<user>` or `<native>`.
    ///
    /// # Parameters
    /// - `project`: current project folder.
    /// - `origins`: file that supplied each configuration value.
    pub fn saved_origins(
        &self,
        project: &Path,
        origins: BTreeMap<String, PathBuf>,
    ) -> Result<BTreeMap<String, RelativePath>> {
        // The most specific folders go first, because one can contain another.
        let mut roots = vec![("<system>/", self.system.clone())];
        roots.extend(self.user.clone().map(|path| ("<user>/", path)));
        roots.push(("<native>/", self.native.clone()));
        roots.push(("", project.to_owned()));
        for (_, root) in &mut roots {
            if let Ok(canonical) = root.canonicalize() {
                *root = canonical;
            }
        }
        origins
            .into_iter()
            .map(|(field, origin)| {
                let text = origin.to_string_lossy();
                let saved = if origin.is_relative() {
                    RelativePath::try_from(text.into_owned())?
                } else {
                    let (label, root) = roots
                        .iter()
                        .find(|(_, root)| origin.starts_with(root))
                        .ok_or_else(|| {
                            format!("{text}: configuration file is outside its folders")
                        })?;
                    let below = RelativePath::below(root, &origin)?;
                    RelativePath::try_from(format!("{label}{}", below.as_str()))?
                };
                Ok((field, saved))
            })
            .collect()
    }
}

pub struct ResolvedProject {
    pub root: PathBuf,
    pub group: String,
    pub project: Document,
    pub instance: Document,
    pub assessment: Document,
    pub profile_id: String,
    pub profile: Document,
    pub settings: Document,
}

pub fn resolve(
    start: &Path,
    explicit: bool,
    group: Option<&str>,
    install: &Installation,
) -> Result<ResolvedProject> {
    resolve_candidate(start, explicit, group, install, None)
}

pub fn resolve_candidate(
    start: &Path,
    explicit: bool,
    group: Option<&str>,
    install: &Installation,
    candidate: Option<Value>,
) -> Result<ResolvedProject> {
    let root = discover(start, explicit)?;
    let project = Document::load(&root, &root.join("project.yaml"), "project", false)?;
    let group = select_instance(&root, start, group)?;
    let instance_path = root.join("instances").join(&group).join("instance.yaml");
    if candidate.is_none() && !instance_path.is_file() {
        if roster::resolve_roster_csv(&root, &group, false)?.is_some() {
            return Err(format!(
                "{}: instance is not prepared; roster found at {}. Run thot instance prepare --instance {group}.",
                instance_path.display(),
                root.join("instances")
                    .join(&group)
                    .join("students.csv")
                    .display()
            ));
        }
        return Err(format!(
            "{}: No such file or directory",
            instance_path.display()
        ));
    }
    let instance = match candidate {
        Some(v) => Document::new(v, &instance_path),
        None => Document::load(&root, &instance_path, "instance", false)?,
    };
    let schema = instance.value["schema_version"].as_str();
    let stored_id = match schema {
        Some("thot.instance/v1") => instance.value["group_id"].as_str(),
        Some("thot.instance/v2") => instance.value["instance_id"].as_str(),
        _ => {
            return Err(format!(
                "{}: unsupported instance schema {schema:?}",
                instance_path.display()
            ));
        }
    };
    if stored_id != Some(&group) {
        return Err(format!(
            "instances/{group}/instance.yaml: instance identifier must equal {group:?}"
        ));
    }
    let assessment = Document::load(
        &root,
        &root.join("definition/assessment.yaml"),
        "assessment",
        false,
    )?;
    let defaults = configuration(&install.system, "defaults.yaml", "defaults", false)?;
    let system = configuration(&install.system, "system.yaml", "system", true)?;
    let user = install
        .user
        .as_ref()
        .map(|dir| configuration(dir, "config.yaml", "user", true))
        .transpose()?
        .unwrap_or_default();
    let platforms = list(&assessment.value["platforms"], "platforms")?;
    let [platform] = platforms else {
        return Err("platforms: expected exactly one platform".into());
    };
    let layers = [&defaults, &system, &user, &project, &instance, &assessment];
    for layer in layers {
        settings::reject_removed_student_timeout(layer)?;
    }
    keys(
        platform,
        "platforms[0]",
        &["id", "profile", "platform", "test", "tests"],
    )?;
    let profile_id = if let Some(profile) = platform.get("profile") {
        string(profile, "platforms[0].profile")?
    } else {
        layers
            .iter()
            .rev()
            .find_map(|doc| doc.value["settings"]["default_profile"].as_str())
            .unwrap_or("alpine")
    };
    validate_id(profile_id, "profile")?;
    let profile = configuration(
        &install.system,
        &format!("platforms/{profile_id}.yaml"),
        "platform",
        false,
    )?;
    let settings = resolve_settings(&defaults, &profile, &layers[1..], platform)?;
    Ok(ResolvedProject {
        root,
        group,
        profile_id: profile_id.to_owned(),
        project,
        instance,
        assessment,
        profile,
        settings,
    })
}

fn configuration(root: &Path, relative: &str, schema: &str, optional: bool) -> Result<Document> {
    Document::load(root, &root.join(relative), schema, optional)
}

pub fn discover(start: &Path, explicit: bool) -> Result<PathBuf> {
    let root = start
        .canonicalize()
        .map_err(|error| format!("{}: {error}", start.display()))?;
    if !root.is_dir() {
        return Err(format!("{}: expected a project directory", root.display()));
    }
    for candidate in root.ancestors() {
        match fs::symlink_metadata(candidate.join("project.yaml")) {
            Ok(_) => return Ok(candidate.to_owned()),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "{}: {error}",
                    candidate.join("project.yaml").display()
                ));
            }
        }
        if candidate.join("configuration.thot.yaml").exists()
            || candidate.join("project.thot.yaml").exists()
        {
            return Err(format!(
                "{}: legacy-only project is retired; use project.yaml (thot.project/v1), definition/assessment.yaml and instances/",
                candidate.display()
            ));
        }
        if explicit {
            break;
        }
    }
    Err(format!("{}: no project.yaml found", root.display()))
}

/// Return the instance whose folder contains `start`, if there is one.
///
/// # Parameters
/// - `root`: project folder, as `discover` returns it.
/// - `start`: folder where the command runs.
pub fn enclosing_instance(root: &Path, start: &Path) -> Result<Option<String>> {
    let start = start
        .canonicalize()
        .map_err(|error| format!("{}: {error}", start.display()))?;
    Ok(start
        .strip_prefix(root.join("instances"))
        .ok()
        .and_then(|path| path.iter().next())
        .and_then(|name| name.to_str())
        .map(str::to_owned))
}

pub fn select_instance(root: &Path, start: &Path, requested: Option<&str>) -> Result<String> {
    let nested = enclosing_instance(root, start)?;
    select_group(root, requested.or(nested.as_deref()))
}

fn select_group(root: &Path, requested: Option<&str>) -> Result<String> {
    let instances = root.join("instances");
    if let Some(group) = requested {
        validate_id(group, "--instance/--group")?;
        confined_directories(root, &instances.join(group))?;
        return Ok(group.to_owned());
    }
    confined_directories(root, &instances)?;
    let mut groups = Vec::new();
    for entry in
        fs::read_dir(&instances).map_err(|error| format!("{}: {error}", instances.display()))?
    {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_dir()
            && (entry
                .path()
                .join("instance.yaml")
                .symlink_metadata()
                .is_ok()
                || roster::resolve_roster_csv(root, &entry.file_name().to_string_lossy(), false)?
                    .is_some())
        {
            let group = entry
                .file_name()
                .into_string()
                .map_err(|_| "instances: non-UTF-8 group name")?;
            validate_id(&group, "instances")?;
            groups.push(group);
        }
    }
    match groups.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err("instances: no prepared instance or students.csv roster found".into()),
        _ => {
            groups.sort();
            Err(format!(
                "instances: select an instance with --instance/--group ({})",
                groups.join(", ")
            ))
        }
    }
}

fn confined_directories(root: &Path, path: &Path) -> Result<()> {
    for directory in path.ancestors().take_while(|directory| *directory != root) {
        let meta = directory
            .symlink_metadata()
            .map_err(|error| format!("{}: {error}", directory.display()))?;
        if !meta.is_dir() || meta.is_symlink() {
            return Err(format!(
                "{}: expected a directory without symlinks",
                directory.display()
            ));
        }
    }
    Ok(())
}

pub fn validate_id(id: &str, path: &str) -> Result<()> {
    if id.len() > 64
        || !id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(format!("{path}: invalid identifier {id:?}"));
    }
    Ok(())
}

pub fn validate_label(value: &Value, path: &str) -> Result<()> {
    let value = string(value, path)?;
    if value.trim().is_empty() || value.chars().count() > 256 {
        return Err(format!(
            "{path}: expected a nonblank label of at most 256 characters"
        ));
    }
    Ok(())
}

pub fn validate_local_path(value: &str, path: &str) -> Result<()> {
    if value.contains(['\\', '\0'])
        || value.split('/').any(|part| {
            matches!(part, "" | "." | "..")
                || part.as_bytes().get(1) == Some(&b':') && part.as_bytes()[0].is_ascii_alphabetic()
        })
    {
        return Err(format!("{path}: invalid local relative path {value:?}"));
    }
    Ok(())
}

#[cfg(test)]
mod instance_discovery_tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn fixture() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "thot-instance-discovery-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("project.yaml"),
            "schema_version: thot.project/v1\nproject_id: test\nname: Test\n",
        )
        .unwrap();
        path
    }

    #[test]
    fn selection_includes_csv_only_directories_and_reports_choices() {
        let root = fixture();
        let instances = root.join("instances");
        fs::create_dir_all(instances.join("csv-only")).unwrap();
        fs::write(
            instances.join("csv-only/students.csv"),
            "student_id,name\ns01,Student\n",
        )
        .unwrap();
        assert_eq!(select_group(&root, None).unwrap(), "csv-only");
        fs::create_dir_all(instances.join("prepared")).unwrap();
        fs::write(
            instances.join("prepared/instance.yaml"),
            "schema_version: thot.instance/v1\n",
        )
        .unwrap();
        let error = select_group(&root, None).unwrap_err();
        assert!(error.contains("--instance/--group"));
        assert!(error.contains("csv-only"));
        assert!(error.contains("prepared"));
        assert_eq!(select_group(&root, Some("csv-only")).unwrap(), "csv-only");
        fs::remove_dir_all(root).unwrap();
    }
}
