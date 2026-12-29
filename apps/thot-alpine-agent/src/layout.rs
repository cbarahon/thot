//! Folders and account of the tests: those of a virtual machine, or the ones that the local
//! platform chooses for each student.
use std::{
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, Instant},
};
use thot_core::guest_folders::GuestFolders;

/// Account of the tests in a virtual machine.
const GUEST_USER: u32 = 1001;

static LAYOUT: OnceLock<AgentLayout> = OnceLock::new();

#[derive(Debug)]
pub struct AgentLayout {
    pub folders: GuestFolders,
    /// Account of the tests. Without one they use the account of the agent, which then is a
    /// normal user: it cannot change owners or mount folders.
    pub user: Option<u32>,
    /// Folder that contains all the others, when it is not the usual one.
    pub root: Option<PathBuf>,
}

/// Layout of this agent. It is the one of a virtual machine unless [`use_folder`] was called.
pub fn layout() -> &'static AgentLayout {
    LAYOUT.get_or_init(|| AgentLayout {
        folders: GuestFolders::default(),
        user: Some(GUEST_USER),
        root: None,
    })
}

/// Work as a normal user, with every file below `root`.
///
/// # Parameters
/// - `root`: private folder of the student. It has to exist.
pub fn use_folder(root: &Path) -> Result<(), String> {
    if unsafe { libc::geteuid() } == 0 {
        return Err("the local agent must not run as root".into());
    }
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let folders = GuestFolders::below(&root);
    for folder in [folders.student(), folders.runtime.clone(), root.join("tmp")] {
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    }
    LAYOUT
        .set(AgentLayout {
            folders,
            user: None,
            root: Some(root),
        })
        .map_err(|_| "the agent already has its folders".into())
}

/// Give a file or a folder to the account of the tests.
pub fn give(path: &Path) -> io::Result<()> {
    match layout().user {
        Some(user) => own(path, user),
        None => Ok(()),
    }
}

/// Take a file or a folder back, so that the tests cannot change it.
pub fn take_back(path: &Path) -> io::Result<()> {
    match layout().user {
        Some(_) => own(path, 0),
        None => Ok(()),
    }
}

/// Change the owner of a file or a folder, and its group to the one with the same number.
pub fn own(path: &Path, user: u32) -> io::Result<()> {
    let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
    if unsafe { libc::chown(name.as_ptr(), user, user) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Change to the account of the tests, in a process that is about to run one.
///
/// It only makes system calls, because it runs between `fork` and `exec`.
///
/// # Parameters
/// - `user`: account of [`AgentLayout::user`].
/// - `groups`: additional groups of the test.
pub fn become_user(user: Option<u32>, groups: &[libc::gid_t]) -> io::Result<()> {
    let Some(user) = user else {
        return Ok(());
    };
    if unsafe { libc::setgroups(groups.len(), groups.as_ptr()) } != 0
        || unsafe { libc::setgid(user) } != 0
        || unsafe { libc::setuid(user) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Kill every process that the tests left, even those that changed their group.
///
/// The agent adopts the processes whose parent ended, so all of them descend from it. A virtual
/// machine does not need this, because it is removed whole.
pub fn stop_descendants() {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let found = descendants(std::process::id());
        if found.is_empty() || Instant::now() >= deadline {
            return;
        }
        for process in found {
            unsafe { libc::kill(process as i32, libc::SIGKILL) };
        }
        while unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// List the processes started by `ancestor`, directly or not.
fn descendants(ancestor: u32) -> Vec<u32> {
    let parents: Vec<(u32, u32)> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let process = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let status = std::fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
            // The name of the program is between parentheses and can contain spaces.
            let parent = status.rsplit_once(')')?.1.split_whitespace().nth(1)?;
            Some((process, parent.parse().ok()?))
        })
        .collect();
    let mut found = Vec::new();
    let mut pending = vec![ancestor];
    while let Some(current) = pending.pop() {
        for (process, _) in parents.iter().filter(|(_, parent)| *parent == current) {
            found.push(*process);
            pending.push(*process);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descendants_include_processes_of_other_groups() {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        assert!(descendants(std::process::id()).contains(&child.id()));
        assert!(!descendants(child.id()).contains(&std::process::id()));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_normal_user_keeps_its_account() {
        assert!(become_user(None, &[0]).is_ok());
    }
}
