//! Purpose: Creates per-test artifact directories and atomically stores output and expedients.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub fn safe_component(value: &str) -> String {
    let cleaned = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    let cleaned = cleaned.trim_matches('.');
    if cleaned.is_empty() {
        "unnamed".into()
    } else {
        cleaned.chars().take(120).collect()
    }
}

pub fn paths_for_test(report_dir: &Path, test_name: &str) -> io::Result<(PathBuf, PathBuf)> {
    let test_dir = report_dir.join(safe_component(test_name));
    fs::create_dir_all(&test_dir)?;
    Ok((test_dir.clone(), test_dir))
}

pub fn persist_output(record_dir: &Path, stdout: &str, stderr: &str) -> io::Result<()> {
    atomic_write(&record_dir.join("stdout.txt"), stdout.as_bytes())?;
    atomic_write(&record_dir.join("stderr.txt"), stderr.as_bytes())
}

pub fn persist_report(path: &Path, report: &serde_json::Value) -> io::Result<()> {
    let bytes = match path.extension().and_then(|extension| extension.to_str()) {
        Some("yaml" | "yml") => serde_yaml::to_string(report)
            .map_err(io::Error::other)?
            .into_bytes(),
        _ => serde_json::to_vec_pretty(report).map_err(io::Error::other)?,
    };
    atomic_write(path, &bytes)
}

pub fn read_report(path: &Path) -> io::Result<serde_json::Value> {
    let bytes = fs::read(path)?;
    if let Ok(value) = serde_json::from_slice(&bytes) {
        return Ok(value);
    }
    let yaml: serde_yaml::Value = serde_yaml::from_slice(&bytes).map_err(io::Error::other)?;
    serde_json::to_value(yaml).map_err(io::Error::other)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("report path has no parent"))?;
    fs::create_dir_all(parent)?;
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&temp, bytes)?;
    fs::rename(temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_paths_are_directly_under_the_student_directory() {
        let root = std::env::temp_dir().join(format!("thot-record-{}", uuid::Uuid::new_v4()));
        let (record, artifacts) = paths_for_test(&root, "start_time_01").unwrap();
        assert_eq!(record, root.join("start_time_01"));
        assert_eq!(artifacts, record);
        assert!(record.starts_with(&root));
        fs::remove_dir_all(root).unwrap();
    }
}
