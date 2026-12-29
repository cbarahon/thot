//! Packages that the tests need on this computer.
use std::{
    collections::BTreeSet,
    process::{Command, Stdio},
};

/// Steps that need administrator permission. They share one `sudo`, which asks once.
///
/// An old list of packages can name versions that the servers do not have any more. The
/// installation can still work if the update fails, for example with one broken server.
const INSTALL: &str = r#"apt-get update
exec apt-get install --yes --no-remove --no-install-recommends -- "$@""#;

/// Tell whether this system uses the packages of Debian.
pub fn supported() -> bool {
    std::fs::read_to_string("/etc/os-release").is_ok_and(|text| is_debian(&text))
}

/// - `os_release`: content of `/etc/os-release`.
fn is_debian(os_release: &str) -> bool {
    os_release
        .lines()
        .filter_map(|line| line.strip_prefix("ID=").or(line.strip_prefix("ID_LIKE=")))
        .flat_map(|value| value.trim_matches('"').split_whitespace())
        .any(|system| system == "debian")
}

/// Return the packages of `wanted` that are not installed.
///
/// On a system without Debian packages it is not possible to know, so the answer is empty.
pub fn missing_packages(wanted: &BTreeSet<String>) -> Result<BTreeSet<String>, String> {
    if wanted.is_empty() || !supported() {
        return Ok(BTreeSet::new());
    }
    check_names(wanted)?;
    // It ends with an error when it does not know one of the packages.
    let output = Command::new("dpkg-query")
        .args(["-W", "-f=${Package} ${db:Status-Status}\\n"])
        .args(wanted)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot read the installed packages: {error}"))?;
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(format!(
            "cannot read the installed packages: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(not_installed(
        wanted,
        &String::from_utf8_lossy(&output.stdout),
    ))
}

fn not_installed(wanted: &BTreeSet<String>, answer: &str) -> BTreeSet<String> {
    let installed: BTreeSet<&str> = answer
        .lines()
        .filter_map(|line| line.strip_suffix(" installed"))
        .collect();
    wanted
        .iter()
        .filter(|package| !installed.contains(package.as_str()))
        .cloned()
        .collect()
}

/// Command that the professor can use to install the packages.
pub fn manual_command(packages: &BTreeSet<String>) -> String {
    format!("sudo apt-get install {}", names(packages, " "))
}

/// Explain what to do when the packages are missing.
pub fn instructions(packages: &BTreeSet<String>) -> String {
    format!(
        "the tests need packages that are not installed on this computer: {}. Install them with:\n  {}",
        names(packages, ", "),
        manual_command(packages)
    )
}

/// Install packages with `sudo`, which can ask for the password in the terminal.
///
/// The caller has to ask for confirmation first. No installed package is removed.
pub fn install_packages(packages: &BTreeSet<String>) -> Result<(), String> {
    check_names(packages)?;
    if packages.is_empty() {
        return Ok(());
    }
    let status = Command::new("sudo")
        .args(["env", "DEBIAN_FRONTEND=noninteractive", "sh", "-c", INSTALL])
        .arg("thot")
        .args(packages)
        .status()
        .map_err(|error| format!("cannot use sudo: {error}"))?;
    if !status.success() {
        return Err("the installation did not finish".into());
    }
    let missing = missing_packages(packages)?;
    if !missing.is_empty() {
        return Err(instructions(&missing));
    }
    Ok(())
}

/// Refuse a name that the commands could read as an option.
fn check_names(packages: &BTreeSet<String>) -> Result<(), String> {
    for package in packages {
        if !package.starts_with(|first: char| first.is_ascii_alphanumeric())
            || !package
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
        {
            return Err(format!("{package:?} is not the name of a Debian package"));
        }
    }
    Ok(())
}

fn names(packages: &BTreeSet<String>, separator: &str) -> String {
    let names: Vec<&str> = packages.iter().map(String::as_str).collect();
    names.join(separator)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn debian_and_its_derivatives_are_recognised() {
        assert!(is_debian("NAME=x\nID=debian\n"));
        assert!(is_debian("ID=ubuntu\nID_LIKE=debian\n"));
        assert!(is_debian("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"));
        assert!(!is_debian("ID=fedora\nVARIANT_ID=debian\n"));
        assert!(!is_debian("ID=\"opensuse\"\nID_LIKE=\"suse\"\n"));
    }

    #[test]
    fn removed_and_unknown_packages_are_missing() {
        let answer = "bash installed\nnmap config-files\npoppler-utils not-installed\n";
        assert_eq!(
            not_installed(&set(&["bash", "nmap", "poppler-utils", "other"]), answer),
            set(&["nmap", "other", "poppler-utils"])
        );
    }

    #[test]
    fn names_that_look_like_options_are_refused_before_any_command() {
        for name in ["-oDebug=1", "a b", "a;b", "", "../a"] {
            assert!(install_packages(&set(&[name])).is_err(), "{name}");
        }
    }

    #[test]
    fn instructions_have_the_command_to_copy() {
        let text = instructions(&set(&["nmap", "bash"]));
        assert!(text.ends_with("sudo apt-get install bash nmap"), "{text}");
    }
}
