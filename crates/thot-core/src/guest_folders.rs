//! Folders where a guest keeps the files of a student.
//!
//! A virtual machine always uses the same ones. A platform that runs the tests on the computer
//! itself needs different ones for each student.
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

/// Variable that tells the tests included with Thot which folder replaces the usual ones.
pub const ROOT_VARIABLE: &str = "THOT_GUEST_ROOT";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestFolders {
    /// Submissions, test programs and the working folder of the tests.
    pub work: PathBuf,
    /// Files that the tests produce.
    pub runtime: PathBuf,
}

impl Default for GuestFolders {
    /// Folders of a virtual machine.
    fn default() -> Self {
        Self {
            work: "/work".into(),
            runtime: "/run/thot".into(),
        }
    }
}

impl GuestFolders {
    /// Folders of a student whose files are all below `root`.
    pub fn below(root: &Path) -> Self {
        Self {
            work: root.join("work"),
            runtime: root.join("run"),
        }
    }

    /// Folders of the guest in which this test runs.
    pub fn of_this_test() -> Self {
        std::env::var_os(ROOT_VARIABLE)
            .map_or_else(Self::default, |root| Self::below(Path::new(&root)))
    }

    /// Folder where the tests of the student run.
    pub fn student(&self) -> PathBuf {
        self.work.join("student")
    }

    pub fn inputs(&self) -> PathBuf {
        self.work.join(".thot/inputs")
    }

    pub fn modules(&self) -> PathBuf {
        self.work.join(".thot/modules")
    }

    pub fn captures(&self) -> PathBuf {
        self.work.join(".thot/captures")
    }

    pub fn results(&self) -> PathBuf {
        self.work.join(".thot/results")
    }

    /// Folder with one folder for each execution of a test that produces files.
    pub fn outputs(&self) -> PathBuf {
        self.runtime.join("outputs/attempts")
    }

    /// Tell whether Thot put this file in the guest for the tests.
    pub fn holds_input(&self, path: &Path) -> bool {
        path.starts_with(&self.work)
            || path.starts_with(self.runtime.join("inputs"))
            || (*self == Self::default() && path.starts_with("/run/thot-inputs"))
    }
}

/// Delete a folder of this account, even if a test left read-only folders in it.
///
/// Symbolic links are deleted and never followed.
pub fn remove_tree(root: &Path) -> io::Result<()> {
    fn open_folders(path: &Path) -> io::Result<()> {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                open_folders(&entry.path())?;
            }
        }
        Ok(())
    }
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
        Ok(metadata) if !metadata.is_dir() => {
            return Err(io::Error::other("expected a folder"));
        }
        Ok(_) => {}
    }
    open_folders(root)?;
    fs::remove_dir_all(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_machines_keep_their_usual_folders() {
        let folders = GuestFolders::default();
        assert_eq!(folders.student(), Path::new("/work/student"));
        assert_eq!(folders.modules(), Path::new("/work/.thot/modules"));
        assert_eq!(folders.outputs(), Path::new("/run/thot/outputs/attempts"));
        for input in ["/work/a", "/run/thot/inputs/a", "/run/thot-inputs/a"] {
            assert!(folders.holds_input(Path::new(input)), "{input}");
        }
        assert!(!folders.holds_input(Path::new("/etc/passwd")));
    }

    #[test]
    fn a_student_folder_only_accepts_its_own_inputs() {
        let folders = GuestFolders::below(Path::new("/home/ana/run/one"));
        assert!(folders.holds_input(Path::new("/home/ana/run/one/work/.thot/inputs/a")));
        for other in ["/work/a", "/run/thot-inputs/a", "/home/ana/run/two/work/a"] {
            assert!(!folders.holds_input(Path::new(other)), "{other}");
        }
    }

    #[test]
    fn removing_a_tree_opens_folders_but_does_not_follow_links() {
        let parent = std::env::temp_dir().join(format!("thot-tree-{}", uuid::Uuid::new_v4()));
        let (root, other) = (parent.join("student"), parent.join("professor"));
        fs::create_dir_all(root.join("closed/inner")).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("notes"), "keep").unwrap();
        fs::write(root.join("closed/inner/file"), "x").unwrap();
        std::os::unix::fs::symlink(&other, root.join("closed/link")).unwrap();
        for folder in ["closed/inner", "closed"] {
            fs::set_permissions(root.join(folder), fs::Permissions::from_mode(0o500)).unwrap();
        }
        fs::set_permissions(&other, fs::Permissions::from_mode(0o750)).unwrap();
        remove_tree(&root).unwrap();
        remove_tree(&root).unwrap();
        assert!(!root.exists());
        assert_eq!(fs::read_to_string(other.join("notes")).unwrap(), "keep");
        assert_eq!(
            fs::metadata(&other).unwrap().permissions().mode() & 0o777,
            0o750
        );
        fs::remove_dir_all(parent).unwrap();
    }
}
