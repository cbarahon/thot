use std::path::PathBuf;
use thot_core::sandbox_contracts::ProviderKind;

pub(super) struct ResolvedPreparationScript {
    pub path: String,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub timeout_seconds: u32,
}

pub(super) struct GuestPlatform {
    pub kind: ProviderKind,
    pub slug: &'static str,
    pub distribution: &'static str,
    pub package_manager: &'static str,
    pub package_stdout: &'static str,
    pub package_stderr: &'static str,
    pub guest_shell: &'static str,
    pub preparation_revision: u32,
    pub kernel_arguments: &'static [&'static str],
}

impl GuestPlatform {
    pub fn for_kind(kind: ProviderKind) -> Result<Self, String> {
        match kind {
            ProviderKind::KvmAlpine => Ok(Self {
                kind,
                slug: "alpine",
                distribution: "Alpine Linux",
                package_manager: "apk",
                package_stdout: "/var/lib/thot-preparation/apk.stdout",
                package_stderr: "/var/lib/thot-preparation/apk.stderr",
                guest_shell: "/bin/ash",
                preparation_revision: 3,
                kernel_arguments: &["no-kvmapf"],
            }),
            ProviderKind::KvmDebian => Ok(Self {
                kind,
                slug: "debian",
                distribution: "Debian GNU/Linux",
                package_manager: "apt",
                package_stdout: "/var/lib/thot-preparation/apt.stdout",
                package_stderr: "/var/lib/thot-preparation/apt.stderr",
                guest_shell: "/bin/sh",
                preparation_revision: 1,
                kernel_arguments: &[],
            }),
            other => Err(format!("unsupported guest provider `{other:?}`")),
        }
    }

    pub fn image_cache_path(&self, root: &std::path::Path, release: &str) -> PathBuf {
        let release = release
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || matches!(character, '-' | '.') {
                    character
                } else {
                    '-'
                }
            })
            .collect::<String>();
        root.join(format!("{}-{release}.qcow2", self.slug))
    }

    pub fn render_preparation(
        &self,
        packages: &[String],
        scripts: &[ResolvedPreparationScript],
    ) -> Result<String, String> {
        for package in packages {
            let mut chars = package.chars();
            if !chars
                .next()
                .is_some_and(|first| first.is_ascii_alphanumeric())
                || !chars.all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '+' | '.' | '_' | '-')
                })
            {
                return Err(format!(
                    "invalid {} package name `{package}`",
                    self.package_manager
                ));
            }
        }
        let mut script = format!(
            "#!/bin/sh\nset -eu\nmkdir -p /var/lib/thot-preparation\n: > {stdout}\n: > {stderr}\n",
            stdout = self.package_stdout,
            stderr = self.package_stderr,
        );
        if !packages.is_empty() {
            let install = match self.kind {
                ProviderKind::KvmAlpine => format!("apk add --no-progress {}", packages.join(" ")),
                ProviderKind::KvmDebian => format!(
                    "apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends {}",
                    packages.join(" ")
                ),
                _ => unreachable!("provider kinds were validated by for_kind"),
            };
            script.push_str(&format!(
                "if ! ({install}) > {stdout} 2> {stderr}; then\n  head -c 1048576 {stdout} > {stdout}.cap && mv {stdout}.cap {stdout}\n  head -c 1048576 {stderr} > {stderr}.cap && mv {stderr}.cap {stderr}\n  echo package-install-failed > /var/lib/thot-preparation-failed\n  sync\n  poweroff\n  exit 1\nfi\n",
                stdout = self.package_stdout,
                stderr = self.package_stderr,
            ));
        }
        for (index, preparation) in scripts.iter().enumerate() {
            let guest_script = format!("/var/lib/thot-preparation/script-{index:03}.sh");
            let stdout = format!("/var/lib/thot-preparation/script-{index:03}.stdout");
            let stderr = format!("/var/lib/thot-preparation/script-{index:03}.stderr");
            let status = format!("/var/lib/thot-preparation/script-{index:03}.exit");
            let timeout = match self.kind {
                ProviderKind::KvmAlpine => "/bin/busybox timeout",
                ProviderKind::KvmDebian => "/usr/bin/timeout",
                _ => unreachable!("provider kinds were validated by for_kind"),
            };
            script.push_str(&format!(
                "if {timeout} -s KILL {} /bin/sh {guest_script} > {stdout} 2> {stderr}; then\n  rc=0\nelse\n  rc=$?\nfi\nhead -c 1048576 {stdout} > {stdout}.cap && mv {stdout}.cap {stdout}\nhead -c 1048576 {stderr} > {stderr}.cap && mv {stderr}.cap {stderr}\nprintf '%s\\n' \"$rc\" > {status}\nif [ \"$rc\" -ne 0 ]; then\n  touch /var/lib/thot-preparation-failed\n  sync\n  poweroff\n  exit \"$rc\"\nfi\n",
                preparation.timeout_seconds
            ));
        }
        if self.kind == ProviderKind::KvmAlpine {
            script.push_str(include_str!(
                "../../../deploy/native/alpine-kernel-policy.sh"
            ));
            script.push_str(&format!(
                "head -c 1048576 {stdout} > {stdout}.cap && mv {stdout}.cap {stdout}\nhead -c 1048576 {stderr} > {stderr}.cap && mv {stderr}.cap {stderr}\n",
                stdout = self.package_stdout,
                stderr = self.package_stderr,
            ));
            script.push_str("apk info -v > /var/lib/thot-preparation/packages.txt\n");
        } else {
            script.push_str("cat /proc/cmdline > /var/lib/thot-preparation/kernel-command-line.txt\ndpkg-query -W -f='${binary:Package} ${Version}\\n' > /var/lib/thot-preparation/packages.txt\n");
        }
        script.push_str("touch /var/lib/thot-preparation-complete\nsync\npoweroff\n");
        Ok(script)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debian_preparation_uses_apt_timeout_and_records_kernel_command_line() {
        let platform = GuestPlatform::for_kind(ProviderKind::KvmDebian).unwrap();
        let script = platform
            .render_preparation(&["libvirt-daemon-system".into()], &[])
            .unwrap();
        assert!(script.contains("apt-get update && DEBIAN_FRONTEND=noninteractive"));
        assert!(script.contains("/proc/cmdline"));
        assert!(!script.contains("no-kvmapf"));
    }

    #[test]
    fn preparation_rejects_shell_metacharacters_in_package_names() {
        let platform = GuestPlatform::for_kind(ProviderKind::KvmDebian).unwrap();
        assert!(
            platform
                .render_preparation(&["curl; touch /tmp/pwned".into()], &[])
                .is_err()
        );
    }
}
