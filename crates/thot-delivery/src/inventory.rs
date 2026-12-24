//! Provider-neutral local source inventory for deterministic delivery matching.

use std::path::Path;

/// Recursively inventory regular files below `root`, returning stable relative locators and names.
///
/// Symlinks and special files are rejected. File contents are never opened or copied.
pub fn local_files(root: &Path) -> Result<Vec<(String, String)>, String> {
    local_entries(root, false)
}
pub fn local_entries(root: &Path, directories: bool) -> Result<Vec<(String, String)>, String> {
    let metadata =
        std::fs::symlink_metadata(root).map_err(|error| format!("{}: {error}", root.display()))?;
    if !metadata.file_type().is_dir() {
        return Err(format!(
            "local delivery source {} is not a directory",
            root.display()
        ));
    }
    let mut pending = vec![root.to_path_buf()];
    let mut files = Vec::new();
    while let Some(directory) = pending.pop() {
        let mut entries = std::fs::read_dir(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?
            .map(|entry| entry.map_err(|error| error.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries.into_iter().rev() {
            let file_type = entry.file_type().map_err(|error| error.to_string())?;
            if file_type.is_symlink() {
                return Err(format!(
                    "local delivery source contains a symlink: {}",
                    entry.path().display()
                ));
            }
            if file_type.is_dir() {
                if directories && directory == root {
                    let name = entry
                        .file_name()
                        .into_string()
                        .map_err(|_| "invalid directory name")?;
                    files.push((name.clone(), name));
                }
                pending.push(entry.path());
            } else if !directories && file_type.is_file() {
                let path = entry.path();
                let locator = path
                    .strip_prefix(root)
                    .map_err(|error| error.to_string())?
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/");
                let name = path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .ok_or("local delivery filename is not valid UTF-8")?
                    .to_owned();
                files.push((locator, name));
            }
        }
    }
    files.sort();
    Ok(files)
}
