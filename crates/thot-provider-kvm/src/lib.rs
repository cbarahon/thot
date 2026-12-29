//! Purpose: Shared user-session KVM guest lifecycle, VSOCK, and module transfer support.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-13.

pub mod cache;
pub mod guest;
pub mod images;
pub mod resources;
pub mod transfer;
pub mod vsock;

use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufReader, Read, Seek, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::Command,
};
use thot_core::sandbox_contracts::provider::ProviderConfiguration;

/// Let `libguestfs` give network access to the image that it is changing.
///
/// It creates the socket of `passt`, its network helper, in `XDG_RUNTIME_DIR` or else in `/tmp`.
/// The AppArmor profile of `passt` in Debian allows only the second.
///
/// # Parameters
/// - `command`: a `libguestfs` program that has not been started.
pub fn allow_guestfs_network(command: &mut Command) {
    command.env_remove("XDG_RUNTIME_DIR");
}

/// Shell command that waits for IPv4 inside a `libguestfs` appliance, for up to 20 seconds.
///
/// Where the network also has IPv6, the appliance starts before it receives its IPv4 address,
/// and the servers of packages may be reachable only with IPv4.
pub const WAIT_FOR_NETWORK: &str =
    "i=0; until ip -4 route | grep -q '^default' || [ $i -ge 20 ]; do sleep 1; i=$((i+1)); done";

/// Run one host-side guest command with the configured deadline and session URI.
///
/// # Parameters
/// - `config`: resolved provider configuration containing the host command timeout.
/// - `program`: executable invoked through the system `timeout` utility.
/// - `args`: literal command arguments.
pub(crate) fn run(
    config: &ProviderConfiguration,
    program: &str,
    args: &[&str],
) -> Result<String, String> {
    let output = Command::new("timeout")
        .args([
            "--kill-after=5s",
            &config.host_timeout_seconds.to_string(),
            program,
        ])
        .args(args)
        .env("LIBVIRT_DEFAULT_URI", "qemu:///session")
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program}: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}

/// Require a pre-created, active libvirt network with no forwarding rule.
/// This admits isolated L2 lab services while rejecting NAT/route/bridge uplinks.
pub fn verify_isolated_network(config: &ProviderConfiguration, name: &str) -> Result<(), String> {
    if name.is_empty()
        || name == "disconnected"
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err("student networking requires an explicit isolated libvirt network name".into());
    }
    let info = run(config, "virsh", &["-c", "qemu:///session", "net-info", name])
        .map_err(|error| {
            if error.contains("Network not found") || error.contains("no network with matching name") {
                let available = run(config, "virsh", &["-c", "qemu:///session", "net-list", "--all"])
                    .unwrap_or_else(|list_error| format!("Could not list networks: {list_error}"));
                format!(
                    "{error}\n\nThot uses libvirt connection qemu:///session. Available networks from `virsh -c qemu:///session net-list --all`:\n{available}\nUse a listed, active isolated network, or create one as described below.\n\nTo select an existing network, edit your project’s definition/assessment.yaml at platforms[].platform.network.default. The current required network name is {name:?}. Change that value to the name of an active isolated network in the list. Do not select a network that forwards traffic because Thot permits only isolated networks here.\n\nTo create a suitable isolated network, save this as /tmp/thot-isolated-lab.xml:\n<network>\n  <name>{name}</name>\n  <bridge name='virbr-thot' stp='on' delay='0'/>\n  <ip address='192.168.250.1' netmask='255.255.255.0'>\n    <dhcp><range start='192.168.250.10' end='192.168.250.200'/></dhcp>\n  </ip>\n</network>\nThen run `virsh -c qemu:///session net-define /tmp/thot-isolated-lab.xml`, `virsh -c qemu:///session net-start {name}` and `virsh -c qemu:///session net-autostart {name}`. Ensure this subnet does not overlap another host network."
                )
            } else {
                error
            }
        })?;
    if !info.lines().any(|line| line.trim() == "Active: yes") {
        return Err(format!("libvirt network {name:?} is not active"));
    }
    let xml = run(
        config,
        "virsh",
        &["-c", "qemu:///session", "net-dumpxml", name],
    )?;
    validate_isolated_network_xml(name, &xml)
}

/// Verify that the requested guest network can be supplied by this unprivileged KVM host.
pub fn verify_guest_network(config: &ProviderConfiguration) -> Result<(), String> {
    use thot_core::sandbox_contracts::provider::GuestNetwork;
    match &config.guest_network {
        GuestNetwork::Disabled => Ok(()),
        GuestNetwork::Host => Err("a virtual machine cannot use the host network directly".into()),
        GuestNetwork::Isolated { name } => verify_isolated_network(config, name),
        GuestNetwork::UserNat => {
            let qemu = run(config, "qemu-system-x86_64", &["-netdev", "help"])
                .map_err(|error| format!("QEMU userspace networking unavailable: {error}"))?;
            if !qemu.contains("user") {
                return Err(
                    "QEMU lacks the user networking backend required for student Internet access"
                        .into(),
                );
            }
            let version = run(config, "virt-install", &["--version"]).map_err(|error| {
                format!("virt-install user networking support could not be checked: {error}")
            })?;
            if version.trim().is_empty() {
                return Err(
                    "virt-install returned no version while checking user networking".into(),
                );
            }
            Ok(())
        }
    }
}

fn validate_isolated_network_xml(name: &str, xml: &str) -> Result<(), String> {
    let document = roxmltree::Document::parse(xml).map_err(|_| "invalid libvirt network XML")?;
    if document
        .descendants()
        .any(|node| node.has_tag_name("forward"))
    {
        return Err(format!(
            "libvirt network {name:?} forwards traffic and is not isolated"
        ));
    }
    Ok(())
}

/// Convert an operating-system path to UTF-8 for external tools.
///
/// # Parameters
/// - `path`: path passed as a literal argument to a host utility.
pub fn text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| "provider path is not UTF-8".into())
}

/// Compute the SHA-256 or SHA-512 digest of a file using bounded memory.
///
/// # Parameters
/// - `path`: file whose bytes are hashed.
/// - `sha512`: select SHA-512 when true, otherwise SHA-256.
pub fn hash(path: &Path, sha512: bool) -> Result<String, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    // Large image and OVA digests are part of every cache/session verification;
    // a 1 MiB buffer avoids issuing hundreds of thousands of small reads.
    let mut file = BufReader::with_capacity(1024 * 1024, file);
    if sha512 {
        let mut digest = sha2::Sha512::new();
        std::io::copy(&mut file, &mut digest).map_err(|error| error.to_string())?;
        Ok(format!("{:x}", digest.finalize()))
    } else {
        let mut digest = Sha256::new();
        std::io::copy(&mut file, &mut digest).map_err(|error| error.to_string())?;
        Ok(format!("{:x}", digest.finalize()))
    }
}

/// Verify that the configured static agent matches its frozen digest and ELF target.
///
/// # Parameters
/// - `config`: provider configuration carrying the agent path and SHA-256.
pub fn verify_agent(config: &ProviderConfiguration) -> Result<(), String> {
    if hash(&config.agent, false)? != config.agent_sha256 {
        return Err("guest agent SHA-256 mismatch".into());
    }
    let mut header = [0u8; 64];
    File::open(&config.agent)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|error| error.to_string())?;
    if &header[..7] != b"\x7fELF\x02\x01\x01" || u16::from_le_bytes([header[18], header[19]]) != 62
    {
        return Err("guest agent must be a static Linux x86-64 ELF".into());
    }
    let offset = u64::from_le_bytes(header[32..40].try_into().unwrap());
    let count = u16::from_le_bytes(header[56..58].try_into().unwrap());
    let size = u16::from_le_bytes(header[54..56].try_into().unwrap());
    let mut file = File::open(&config.agent).map_err(|error| error.to_string())?;
    if size != 56
        || count == 0
        || count > 128
        || offset
            .checked_add(u64::from(count) * 56)
            .is_none_or(|end| end > file.metadata().map(|meta| meta.len()).unwrap_or(0))
    {
        return Err("invalid guest agent ELF program headers".into());
    }
    file.seek(std::io::SeekFrom::Start(offset))
        .map_err(|error| error.to_string())?;
    for _ in 0..count {
        let mut program = [0u8; 56];
        file.read_exact(&mut program)
            .map_err(|error| error.to_string())?;
        if u32::from_le_bytes(program[..4].try_into().unwrap()) == 3 {
            return Err("guest agent has a dynamic interpreter; install the static build".into());
        }
    }
    Ok(())
}

/// Atomically write a private file and sync its parent directory.
///
/// # Parameters
/// - `path`: destination file.
/// - `bytes`: complete file contents.
pub fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temp = path.with_extension(format!("partial-{}", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temp)
        .map_err(|error| error.to_string())?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| error.to_string())?;
    fs::rename(&temp, path).map_err(|error| error.to_string())?;
    sync(path.parent().ok_or("path has no parent")?)
}

/// Sync file contents or a directory entry to stable storage.
///
/// # Parameters
/// - `path`: file or directory to synchronize.
pub fn sync(path: &Path) -> Result<(), String> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())
}

/// Ensure the filesystem has at least the requested number of available bytes.
///
/// # Parameters
/// - `path`: existing directory on the filesystem being checked.
/// - `bytes`: minimum available bytes required.
pub fn check_space(path: &Path, bytes: u64) -> Result<(), String> {
    let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|error| error.to_string())?;
    let mut info = std::mem::MaybeUninit::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let info = unsafe { info.assume_init() };
    if info.f_bavail.saturating_mul(info.f_frsize) < bytes {
        return Err("insufficient free disk space for KVM staging and overlays".into());
    }
    Ok(())
}

#[cfg(test)]
mod isolated_network_tests {
    use super::*;

    #[test]
    fn only_non_forwarding_network_xml_is_accepted() {
        validate_isolated_network_xml(
            "lab",
            "<network><name>lab</name><bridge name='virbr9'/></network>",
        )
        .unwrap();
        assert!(
            validate_isolated_network_xml("lab", "<network><forward mode='nat'/></network>")
                .is_err()
        );
        assert!(validate_isolated_network_xml("lab", "<network").is_err());
    }
}
