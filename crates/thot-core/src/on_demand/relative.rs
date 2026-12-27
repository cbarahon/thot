//! Paths saved inside a run, written relative to a folder that is known when they are read.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Result, validate_local_path};

/// A path below a known folder, such as the project, the run or the cache.
///
/// Saved files use this type so that a project can be moved, copied or shared.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RelativePath(String);

impl RelativePath {
    /// Express `path` relative to `root`.
    ///
    /// # Parameters
    /// - `root`: folder that contains the path.
    /// - `path`: path below `root`. Links are not followed.
    pub fn below(root: &Path, path: &Path) -> Result<Self> {
        let relative = path
            .strip_prefix(root)
            .map_err(|_| format!("{} is not below {}", path.display(), root.display()))?;
        if relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(format!("{}: path is not confined", path.display()));
        }
        relative
            .to_str()
            .ok_or_else(|| format!("{}: path is not UTF-8", path.display()))?
            .to_owned()
            .try_into()
    }

    /// Find the path again below the present location of its folder.
    ///
    /// # Parameters
    /// - `root`: folder that contains the path now.
    pub fn resolve(&self, root: &Path) -> PathBuf {
        root.join(&self.0)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RelativePath {
    type Error = String;

    fn try_from(value: String) -> Result<Self> {
        validate_local_path(&value, "saved path")?;
        Ok(Self(value))
    }
}

impl From<RelativePath> for String {
    fn from(path: RelativePath) -> Self {
        path.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_is_found_again_after_its_folder_moves() {
        let path = RelativePath::below(
            Path::new("/before/run"),
            Path::new("/before/run/runtime/disk.qcow2"),
        )
        .unwrap();
        assert_eq!(path.as_str(), "runtime/disk.qcow2");
        assert_eq!(
            path.resolve(Path::new("/after/run")),
            Path::new("/after/run/runtime/disk.qcow2")
        );
    }

    #[test]
    fn paths_that_leave_their_folder_are_refused() {
        let root = Path::new("/run");
        for path in ["/run", "/other/disk", "/run/../other/disk"] {
            assert!(
                RelativePath::below(root, Path::new(path)).is_err(),
                "{path}"
            );
        }
        for saved in ["/run/disk", "../disk", "a//b", "", "a/./b"] {
            assert!(
                serde_json::from_value::<RelativePath>(saved.into()).is_err(),
                "{saved}"
            );
        }
    }
}
