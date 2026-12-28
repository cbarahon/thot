//! Files that are complete or absent, also after a power cut, and checks of the storage.
use super::*;

pub(super) fn io<T>(result: std::io::Result<T>) -> Result<T> {
    result.map_err(|error| error.to_string())
}

pub(super) fn writer_lock(path: &Path) -> Result<File> {
    let file = io(OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path.join("runtime-writer.lock")))?;
    file.try_lock()
        .map_err(|error| format!("{}: writer already active: {error}", path.display()))?;
    Ok(file)
}

pub(super) fn directory(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {
            io(fs::set_permissions(path, fs::Permissions::from_mode(0o700)))?;
            sync(path.parent().unwrap())?;
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::AlreadyExists
                && io(fs::symlink_metadata(path))?.is_dir() => {}
        Err(error) => return Err(format!("{}: {error}", path.display())),
    }
    Ok(())
}

pub(super) fn sync(path: &Path) -> Result<()> {
    io(io(File::open(path))?.sync_all())
}

pub(super) fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or("missing parent")?;
    let temporary = parent.join(format!(".partial-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = io(OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temporary))?;
        io(file.write_all(bytes))?;
        io(file.set_permissions(fs::Permissions::from_mode(0o400)))?;
        io(file.sync_all())?;
        io(fs::rename(&temporary, path))?;
        sync(parent)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// Write a file only if its content is different.
pub(super) fn refresh(path: &Path, bytes: &[u8]) -> Result<()> {
    let same = fs::symlink_metadata(path)
        .is_ok_and(|saved| saved.is_file() && saved.len() == bytes.len() as u64)
        && fs::read(path).is_ok_and(|saved| saved == bytes);
    if same { Ok(()) } else { atomic(path, bytes) }
}

pub(super) fn read_yaml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_yaml::from_reader(io(OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path))?)
    .map_err(|error| format!("{}: {error}", path.display()))
}

pub fn preflight(path: &Path, volatile: bool) -> Result<()> {
    let result = (|| {
        let canonical = io(path.canonicalize())?;
        let mounts = io(fs::read_to_string("/proc/self/mountinfo"))?;
        let mut selected = None;
        for line in mounts.lines() {
            let Some((fields, filesystem)) = line.split_once(" - ") else {
                continue;
            };
            let fields: Vec<_> = fields.split_whitespace().collect();
            if fields.len() < 6 {
                continue;
            }
            let mount = PathBuf::from(
                fields[4]
                    .replace("\\040", " ")
                    .replace("\\011", "\t")
                    .replace("\\134", "\\"),
            );
            if canonical.starts_with(&mount)
                && selected
                    .as_ref()
                    .is_none_or(|(old, _, _): &(PathBuf, String, String)| {
                        mount.components().count() > old.components().count()
                    })
            {
                selected = Some((
                    mount,
                    filesystem
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                    fields[2].to_owned(),
                ));
            }
        }
        let (_, filesystem, device) = selected.ok_or("cannot identify mount")?;
        if !matches!(
            filesystem.as_str(),
            "ext4" | "ext3" | "xfs" | "btrfs" | "zfs"
        ) && !(volatile && filesystem == "tmpfs")
        {
            return Err(format!("unsupported filesystem {filesystem}"));
        }
        let block = PathBuf::from("/sys/dev/block").join(device);
        if block.exists() {
            let actual = io(block.canonicalize())?;
            for ancestor in actual.ancestors() {
                let removable = ancestor.join("removable");
                if removable.is_file() && io(fs::read_to_string(removable))?.trim() == "1" {
                    return Err("removable storage".into());
                }
            }
        }
        let probe = canonical.join(format!(".thot-storage-probe-{}", uuid::Uuid::new_v4()));
        directory(&probe)?;
        let result = (|| {
            let first = writer_lock(&probe)?;
            let second = io(OpenOptions::new()
                .read(true)
                .write(true)
                .open(probe.join("runtime-writer.lock")))?;
            if second.try_lock().is_ok() {
                return Err("advisory locks are ineffective".into());
            }
            atomic(&probe.join("data"), b"durability probe")?;
            let mut actual = Vec::new();
            io(io(File::open(probe.join("data")))?.read_to_end(&mut actual))?;
            if actual != b"durability probe" {
                return Err("atomic publication verification failed".into());
            }
            drop(first);
            Ok(())
        })();
        io(fs::remove_dir_all(&probe))?;
        sync(&canonical)?;
        result
    })();
    result.map_err(|error: String| format!("{}: {error}; move active run storage to supported local storage with locking, atomic rename and fsync",path.display()))
}
