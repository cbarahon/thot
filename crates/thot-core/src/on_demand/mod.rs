//! Project discovery, composition and layer resolution for on-demand assessments.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.

mod settings;
pub mod standalone;
mod yaml;

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use serde_yaml::Value;
pub use settings::{resolve_settings, validate_effective, validate_test_settings};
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
    let root = discover(start, explicit)?;
    let project = Document::load(&root, &root.join("project.yaml"), "project", false)?;
    let group = select_group(&root, group)?;
    let instance = Document::load(
        &root,
        &root.join("instances").join(&group).join("instance.yaml"),
        "instance",
        false,
    )?;
    if instance.value["group_id"].as_str() != Some(&group) {
        return Err(format!(
            "instances/{group}/instance.yaml: group_id must equal {group:?}"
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
    keys(
        platform,
        "platforms[0]",
        &[
            "id",
            "profile",
            "platform",
            "student_timeout_seconds",
            "test",
            "tests",
        ],
    )?;
    let layers = [&defaults, &system, &user, &project, &instance, &assessment];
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

fn select_group(root: &Path, requested: Option<&str>) -> Result<String> {
    let instances = root.join("instances");
    if let Some(group) = requested {
        validate_id(group, "--group")?;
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
            && entry
                .path()
                .join("instance.yaml")
                .symlink_metadata()
                .is_ok()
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
        [] => Err("instances: no group with instance.yaml".into()),
        _ => {
            groups.sort();
            Err(format!(
                "instances: select a group with --group ({})",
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
