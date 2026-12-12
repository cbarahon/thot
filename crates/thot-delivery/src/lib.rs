//! Confined local acquisition. External credentialed providers are not shipped.
use std::path::{Path, PathBuf};
pub mod confined;
pub struct LocalFilesystemAgent {
    root: PathBuf,
    limits: thot_core::DeliveryLimits,
}
impl LocalFilesystemAgent {
    pub fn with_limits(
        project: &Path,
        source: &str,
        limits: &thot_core::DeliveryLimits,
    ) -> Result<Self, String> {
        if source != "."
            || limits.max_files == 0
            || limits.max_files > 100_000
            || limits.max_bytes == 0
            || limits.max_bytes > 64 * 1024 * 1024 * 1024
        {
            return Err("invalid local acquisition limits or root".into());
        }
        Ok(Self {
            root: project.canonicalize().map_err(|e| e.to_string())?,
            limits: limits.clone(),
        })
    }
}
