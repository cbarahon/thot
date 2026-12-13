//! Purpose: Build and verify the immutable Debian cloud baseline used by Thot KVM runs.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

use std::{fs, path::Path, process::Command};
use thot_core::sandbox_contracts::provider::{
    Ownership, PreparationContext, ProviderConfiguration,
};

/// Results and diagnostics captured while preparing the Debian image.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PreparationRecord {
    /// Installed Debian packages requested by the frozen profile.
    pub packages: Vec<String>,
    /// Ordered preparation script outcomes.
    pub scripts: Vec<ScriptResult>,
    /// Debian release identifier used to build the baseline.
    pub release: String,
}

/// Outcome of one frozen preparation script.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ScriptResult {
    /// Project-relative or built-in script identity.
    pub path: String,
    /// Exit status, if the script ran to completion.
    pub exit_code: Option<i32>,
    /// Bounded diagnostic text captured from the script.
    pub diagnostic: String,
}

/// Prepare an image using the pinned agent, Debian packages, and frozen scripts.
///
/// The provider cache lock owns the private image while this function runs. This
/// image customization is offline with respect to student input and creates no guest.
///
/// # Parameters
/// - `config`: frozen Debian image, package, agent, and script settings.
/// - `image`: verified source cloud image path.
/// - `context`: run ownership and cancellation context.
/// - `owner`: journal interface for resources created during preparation.
pub fn build_debian(
    config: &ProviderConfiguration,
    image: &Path,
    context: &PreparationContext,
    _owner: &mut dyn Ownership,
) -> Result<PreparationRecord, String> {
    if context.cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return Err("Debian preparation cancelled before image customization".into());
    }
    let unit = image.with_file_name(".thot-agent.service");
    fs::write(
        &unit,
        include_str!("../../../deploy/native/thot-agent.service"),
    )
    .map_err(|error| error.to_string())?;
    let mut command = Command::new("timeout");
    command
        .args(["--kill-after=5s", &config.preparation_timeout_seconds.to_string(), "virt-customize", "-a"])
        .arg(image)
        .args(["--upload"])
        .arg(format!("{}:/usr/local/bin/thot-agent", config.agent.display()))
        .args(["--upload"])
        .arg(format!("{}:/etc/systemd/system/thot-agent.service", unit.display()))
        .args(["--run-command", "chmod 0755 /usr/local/bin/thot-agent && chmod 0644 /etc/systemd/system/thot-agent.service"])
        .args(["--run-command", "printf '%s\\n' 'Types: deb' 'URIs: https://deb.debian.org/debian' 'Suites: trixie trixie-updates' 'Components: main' 'Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg' > /etc/apt/sources.list.d/debian.sources && printf '%s\\n' 'Types: deb' 'URIs: https://security.debian.org/debian-security' 'Suites: trixie-security' 'Components: main' 'Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg' > /etc/apt/sources.list.d/security.sources && rm -f /etc/apt/sources.list"]);
    let packages = config
        .packages
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    if !packages.is_empty() {
        command.arg("--install").arg(packages.join(","));
    }
    command.args(["--run-command", "systemctl enable thot-agent.service && cloud-init clean --logs --seed && truncate -s 0 /etc/machine-id"]);
    let output = command.output().map_err(|error| error.to_string())?;
    let _ = fs::remove_file(&unit);
    if !output.status.success() {
        return Err(format!(
            "Debian package and agent setup failed: {}",
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(16384)
                .collect::<String>()
        ));
    }
    let mut scripts = Vec::new();
    for (index, script) in config.preparation_scripts.iter().enumerate() {
        if format!("{:x}", sha2::Sha256::digest(&script.bytes)) != script.sha256 {
            return Err(format!(
                "preparation script {} changed after planning",
                script.path
            ));
        }
        let staged = image.with_file_name(format!(".thot-preparation-{index}.sh"));
        fs::write(&staged, &script.bytes).map_err(|error| error.to_string())?;
        let result = Command::new("timeout")
            .env("THOT_IMAGE_CUSTOMIZATION", "1")
            .args([
                "--kill-after=5s",
                &script.timeout_seconds.to_string(),
                "virt-customize",
                "-a",
            ])
            .arg(image)
            .args(["--upload"])
            .arg(format!(
                "{}:/tmp/thot-preparation-{index}.sh",
                staged.display()
            ))
            .args(["--run-command"])
            .arg(format!(
                "THOT_IMAGE_CUSTOMIZATION=1 timeout --kill-after=5s {} unshare -n /bin/sh /tmp/thot-preparation-{index}.sh",
                script.timeout_seconds
            ))
            .output()
            .map_err(|error| error.to_string());
        let _ = fs::remove_file(&staged);
        let output = result?;
        let diagnostic = String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(16_384)
            .collect();
        scripts.push(ScriptResult {
            path: script.path.clone(),
            exit_code: output.status.code(),
            diagnostic,
        });
        if !output.status.success() {
            return Err(format!("Debian preparation script {} failed", script.path));
        }
    }
    if context.cancel.load(std::sync::atomic::Ordering::SeqCst) {
        return Err("Debian preparation cancelled after image customization".into());
    }
    Ok(PreparationRecord {
        packages: config.packages.clone(),
        scripts,
        release: config.release.clone(),
    })
}

use sha2::Digest;
