//! What the professor sees and confirms before tests run directly on this computer.
use std::{
    collections::BTreeSet,
    io::{BufRead, IsTerminal, Write},
};

use thot_core::sandbox_contracts::ProviderKind;
use thot_engine::{
    planning::CompiledPlan,
    providers::{LOCAL_WARNING, local_packages},
};

use super::{Result, authorization::parse_answer};

/// Show the warning of the local platform. Nothing is shown for the others.
pub(super) fn describe(plan: &CompiledPlan) -> Result<()> {
    if plan.provider_kind()? != ProviderKind::Local {
        return Ok(());
    }
    eprintln!("{LOCAL_WARNING}");
    for note in plan.notes() {
        eprintln!("Note: {note}");
    }
    let needed = plan.needed_packages();
    if !needed.is_empty() && !local_packages::supported() {
        eprintln!(
            "Thot only installs packages on Debian and its derivatives. The tests need these programs, with their Debian names: {}",
            list(&needed)
        );
    }
    Ok(())
}

/// Install the packages that are missing, if the professor accepts.
///
/// # Parameters
/// - `plan`: plan of the run.
/// - `yes`: whether the professor has already accepted, with `--yes`.
pub(super) fn ensure_packages(plan: &CompiledPlan, yes: bool) -> Result<()> {
    if plan.provider_kind()? != ProviderKind::Local {
        return Ok(());
    }
    let missing = local_packages::missing_packages(&plan.needed_packages())?;
    if missing.is_empty() {
        return Ok(());
    }
    let stdin = std::io::stdin();
    let interactive = stdin.is_terminal();
    if !confirmed(
        &missing,
        yes,
        interactive,
        &mut stdin.lock(),
        &mut std::io::stderr(),
    )? {
        let reason = if interactive {
            "nothing was installed"
        } else {
            "nobody can answer here, so nothing was installed. Use --yes to accept it in advance"
        };
        return Err(not_started(reason, &missing).into());
    }
    local_packages::install_packages(&missing).map_err(|error| not_started(&error, &missing).into())
}

fn not_started(reason: &str, packages: &BTreeSet<String>) -> String {
    format!(
        "the run was not started: {reason}. To install the packages yourself, use:\n  {}",
        local_packages::manual_command(packages)
    )
}

/// List the packages and ask whether to install them.
///
/// # Parameters
/// - `packages`: packages to install.
/// - `yes`: accept without asking.
/// - `interactive`: whether somebody can answer.
fn confirmed(
    packages: &BTreeSet<String>,
    yes: bool,
    interactive: bool,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
) -> Result<bool> {
    writeln!(
        output,
        "These packages will be installed on this computer: {}",
        list(packages)
    )?;
    if yes {
        return Ok(true);
    }
    if !interactive {
        return Ok(false);
    }
    write!(
        output,
        "Administrator permission is required. Continue? [y/N] "
    )?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(parse_answer(&answer) == Some(true))
}

fn list(packages: &BTreeSet<String>) -> String {
    let names: Vec<&str> = packages.iter().map(String::as_str).collect();
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(yes: bool, interactive: bool, answer: &str) -> (bool, String) {
        let packages = BTreeSet::from(["nmap".to_owned(), "bash".to_owned()]);
        let mut output = Vec::new();
        let accepted = confirmed(
            &packages,
            yes,
            interactive,
            &mut answer.as_bytes(),
            &mut output,
        )
        .unwrap();
        (accepted, String::from_utf8(output).unwrap())
    }

    #[test]
    fn packages_are_installed_only_after_a_clear_yes() {
        for (answer, accepted) in [
            ("y\n", true),
            ("yes\n", true),
            ("n\n", false),
            ("\n", false),
            ("", false),
            ("maybe\n", false),
        ] {
            assert_eq!(ask(false, true, answer).0, accepted, "{answer:?}");
        }
        assert_eq!(
            ask(false, true, "y\n").1,
            "These packages will be installed on this computer: bash, nmap\n\
             Administrator permission is required. Continue? [y/N] "
        );
    }

    #[test]
    fn without_a_terminal_only_the_option_accepts() {
        assert!(!ask(false, false, "y\n").0);
        let (accepted, text) = ask(true, false, "");
        assert!(accepted);
        assert!(!text.contains("Continue?"), "{text}");
    }
}
