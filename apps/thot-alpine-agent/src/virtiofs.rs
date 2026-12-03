use sha2::Digest;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use thot_core::sandbox_protocol::{ExchangeDescriptor, ExchangeReadyResponse, InputProjection};

const INPUT_MOUNT: &str = "/run/thot/inputs";
const OUTPUT_MOUNT: &str = "/run/thot/outputs";

pub fn mount_exchange(
    descriptor: ExchangeDescriptor,
    run_id: &str,
    unit_id: &str,
) -> Result<ExchangeReadyResponse, String> {
    if descriptor.run_id != run_id || descriptor.student_unit_id != unit_id {
        return Err("virtiofs exchange is outside the authenticated unit".into());
    }
    if descriptor.input_mount_path != Path::new(INPUT_MOUNT)
        || descriptor.output_mount_path != Path::new(OUTPUT_MOUNT)
        || !valid_tag(&descriptor.input_tag)
        || !valid_tag(&descriptor.output_tag)
        || descriptor.input_tag == descriptor.output_tag
        || !valid_digest(&descriptor.input_manifest_sha256)
        || descriptor
            .input_projections
            .iter()
            .any(|projection| !valid_projection(projection))
    {
        return Err("invalid virtiofs exchange descriptor".into());
    }
    fs::create_dir_all(INPUT_MOUNT).map_err(|error| error.to_string())?;
    fs::create_dir_all(OUTPUT_MOUNT).map_err(|error| error.to_string())?;
    mount_tag(&descriptor.input_tag, INPUT_MOUNT, true)?;
    if let Err(error) = mount_tag(&descriptor.output_tag, OUTPUT_MOUNT, false) {
        let _ = Command::new("umount").arg(INPUT_MOUNT).status();
        return Err(error);
    }

    let result = verify_exchange(&descriptor, run_id, unit_id);
    if result.is_err() {
        // A failed readiness handshake must not leave a half-configured share
        // available to any later request in this guest session.
        let _ = Command::new("umount").arg(OUTPUT_MOUNT).status();
        let _ = Command::new("umount").arg(INPUT_MOUNT).status();
    }
    result
}

fn verify_exchange(
    descriptor: &ExchangeDescriptor,
    run_id: &str,
    unit_id: &str,
) -> Result<ExchangeReadyResponse, String> {
    let manifest = fs::read_to_string(Path::new(INPUT_MOUNT).join(".thot-manifest.json"))
        .map_err(|error| format!("cannot read shared input manifest: {error}"))?;
    let manifest: serde_json::Value = serde_json::from_str(&manifest)
        .map_err(|error| format!("invalid shared input manifest: {error}"))?;
    let declared_digest = manifest
        .get("sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or("shared input manifest has no digest")?;
    let mut payload = manifest.clone();
    payload
        .as_object_mut()
        .ok_or("shared input manifest is not an object")?
        .remove("sha256");
    let computed_digest = format!(
        "{:x}",
        sha2::Sha256::digest(serde_json::to_vec(&payload).map_err(|error| error.to_string())?)
    );
    if declared_digest != descriptor.input_manifest_sha256 || computed_digest != declared_digest {
        return Err("shared input manifest digest does not match the session".into());
    }
    if !mounted_as(INPUT_MOUNT, &descriptor.input_tag, true)
        || !mounted_as(OUTPUT_MOUNT, &descriptor.output_tag, false)
    {
        return Err("virtiofs mount identity or access mode verification failed".into());
    }
    let probe = PathBuf::from(OUTPUT_MOUNT).join(format!(".ready-{unit_id}"));
    fs::write(&probe, b"ready")
        .map_err(|error| format!("output share is not writable: {error}"))?;
    fs::remove_file(probe).map_err(|error| error.to_string())?;
    mount_input_projections(&descriptor.input_projections)?;
    Ok(ExchangeReadyResponse {
        run_id: run_id.into(),
        student_unit_id: unit_id.into(),
        input_manifest_sha256: descriptor.input_manifest_sha256.clone(),
        input_read_only: true,
        output_writable: true,
    })
}

fn valid_projection(projection: &InputProjection) -> bool {
    let destination = &projection.destination;
    !projection.source_relative_path.as_os_str().is_empty()
        && projection.source_relative_path.is_relative()
        && projection
            .source_relative_path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
        && destination.is_absolute()
        && destination.starts_with("/work")
        && destination != Path::new("/work")
        && destination.components().all(|component| {
            matches!(
                component,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
}

fn mount_input_projections(projections: &[InputProjection]) -> Result<(), String> {
    let mut mounted: Vec<(PathBuf, bool)> = Vec::new();
    for projection in projections {
        if let Err(error) = mount_input_projection(projection) {
            for (destination, is_directory) in mounted.iter().rev() {
                let _ = Command::new("umount").arg(destination).status();
                let _ = if *is_directory {
                    fs::remove_dir(destination)
                } else {
                    fs::remove_file(destination)
                };
            }
            return Err(error);
        }
        mounted.push((projection.destination.clone(), projection.is_directory));
    }
    Ok(())
}

fn mount_input_projection(projection: &InputProjection) -> Result<(), String> {
    let source = Path::new(INPUT_MOUNT).join(&projection.source_relative_path);
    let source_metadata = fs::symlink_metadata(&source).map_err(|error| error.to_string())?;
    if source_metadata.file_type().is_symlink()
        || source_metadata.is_dir() != projection.is_directory
        || (!source_metadata.is_dir() && !source_metadata.is_file())
    {
        return Err("input projection source is not the declared regular resource".into());
    }
    let canonical_root = Path::new(INPUT_MOUNT)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !source
        .canonicalize()
        .map_err(|error| error.to_string())?
        .starts_with(&canonical_root)
    {
        return Err("input projection source escaped the read-only export".into());
    }
    let destination = &projection.destination;
    let parent = destination
        .parent()
        .ok_or("projection destination has no parent")?;
    ensure_work_parent(parent)?;
    let canonical_work = Path::new("/work")
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let canonical_parent = parent.canonicalize().map_err(|error| error.to_string())?;
    if !canonical_parent.starts_with(&canonical_work) {
        return Err("input projection destination traverses outside /work".into());
    }
    match fs::symlink_metadata(destination) {
        Ok(_) => {
            return Err(format!(
                "input projection destination already exists: {}",
                destination.display()
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.to_string()),
    }
    if projection.is_directory {
        fs::create_dir(destination).map_err(|error| error.to_string())?;
    } else {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)
            .map_err(|error| error.to_string())?;
    }
    let mounted = Command::new("mount")
        .args(["--bind"])
        .arg(&source)
        .arg(destination)
        .output()
        .map_err(|error| {
            remove_projection_target(destination, projection.is_directory);
            error.to_string()
        })?;
    if !mounted.status.success() {
        remove_projection_target(destination, projection.is_directory);
        return Err(format!(
            "cannot bind input projection: {}",
            String::from_utf8_lossy(&mounted.stderr).trim()
        ));
    }
    let readonly = Command::new("mount")
        .args(["-o", "remount,bind,ro,nodev,nosuid,noexec"])
        .arg(&source)
        .arg(destination)
        .output()
        .map_err(|error| {
            let _ = Command::new("umount").arg(destination).status();
            remove_projection_target(destination, projection.is_directory);
            error.to_string()
        })?;
    if !readonly.status.success() || !projection_is_read_only(destination) {
        let _ = Command::new("umount").arg(destination).status();
        remove_projection_target(destination, projection.is_directory);
        return Err(format!(
            "cannot enforce read-only input projection: {}",
            String::from_utf8_lossy(&readonly.stderr).trim()
        ));
    }
    Ok(())
}

fn ensure_work_parent(parent: &Path) -> Result<(), String> {
    let relative = parent
        .strip_prefix("/work")
        .map_err(|_| "input projection parent is outside /work")?;
    let mut current = PathBuf::from("/work");
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err("input projection parent has an unsafe component".into());
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => (),
            Ok(_) => {
                return Err("input projection parent contains a non-directory or symlink".into());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|error| error.to_string())?;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn projection_is_read_only(path: &Path) -> bool {
    let Ok(mounts) = fs::read_to_string("/proc/mounts") else {
        return false;
    };
    let target = path.to_string_lossy().replace(' ', "\\040");
    mounts.lines().any(|line| {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        fields.len() >= 4
            && fields[1] == target
            && fields[2] == "virtiofs"
            && fields[3].split(',').any(|option| option == "ro")
    })
}

fn remove_projection_target(path: &Path, is_directory: bool) {
    if is_directory {
        let _ = fs::remove_dir(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

fn mount_tag(tag: &str, path: &str, read_only: bool) -> Result<(), String> {
    let mut command = Command::new("mount");
    command.args(["-t", "virtiofs", "-o"]);
    command.arg(if read_only {
        "ro,nodev,nosuid,noexec"
    } else {
        "rw,nodev,nosuid,noexec"
    });
    command.arg(tag).arg(path);
    let output = command.output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "mounting virtiofs tag {tag:?} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn mounted_as(path: &str, tag: &str, read_only: bool) -> bool {
    let Ok(mounts) = fs::read_to_string("/proc/mounts") else {
        return false;
    };
    mounts.lines().any(|line| {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        fields.len() >= 4
            && fields[0] == tag
            && fields[1] == path
            && fields[2] == "virtiofs"
            && fields[3]
                .split(',')
                .any(|option| option == if read_only { "ro" } else { "rw" })
    })
}

fn valid_tag(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_fixed_mount_points_and_safe_tags() {
        assert!(valid_tag("thot-in-0123456789abcdef"));
        assert!(!valid_tag("../unsafe"));
        assert!(!valid_tag("tag,readonly"));
        assert!(valid_digest(&"a".repeat(64)));
        assert!(!valid_digest("not-a-digest"));
        assert_eq!(Path::new(INPUT_MOUNT), PathBuf::from("/run/thot/inputs"));
        assert_eq!(Path::new(OUTPUT_MOUNT), PathBuf::from("/run/thot/outputs"));
    }
}
