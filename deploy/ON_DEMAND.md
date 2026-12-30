# Installation and operation

This page is for the person who maintains Thot on a computer. To learn how to use it, follow the [professor guide](../docs/guides/professor.md).

## Requirements

- Linux on x86-64, with systemd. Thot has been tested with Debian 13.
- KVM: `/dev/kvm` and `/dev/vhost-vsock` exist, and the professor's account can write to them.
- To assess submitted VMs (OVA files), nested virtualization.
- Preferably a physical computer. Thot also works in a virtual machine with nested virtualization, but a virtual machine inside another one was too slow: Alpine did not start in 180 seconds.
- The project and the home folder of the professor on a local disk, not in a folder kept in memory such as `/tmp` in Debian 13.

| Used by | Programs | Debian packages |
| --- | --- | --- |
| Installer | `curl`, `sha256sum`, `python3`, `install`, `systemctl`, `ldd` | `curl`, `python3` |
| Virtual machines | `qemu-img`, `virsh`, `virt-install`, `cloud-localds`, `guestfish`, `virt-customize`, `virt-copy-out` | `qemu-system-x86`, `qemu-utils`, `libvirt-daemon-system`, `libvirt-clients`, `virtinst`, `libguestfs-tools`, `cloud-image-utils` |

[Section 1 of the guide](../docs/guides/professor.md#1-install) has the commands. The professor must start a new session after joining the group `kvm`; restarting the computer is the simplest way. This command must work with the professor's account, without `sudo`:

```sh
virsh -c qemu:///session list --all
```

## Install

Follow [the guide](../docs/guides/professor.md#1-install) for a published version, or [install a local build](../docs/development-and-operations.md#install-a-local-build).

The installer checks the digests of the package and copies these files. It creates no account and starts no service.

| Place | Content |
| --- | --- |
| `/usr/local/bin/` | `thot` and `thot-engine` |
| `/usr/local/share/thot/` | Programs that run inside the VMs, and the catalogues with their digests |
| `/etc/thot/defaults.yaml`, `/etc/thot/platforms/` | Default settings and platforms. **Each installation replaces them** |
| `/etc/systemd/user/thot-local-agent.service` | Service that runs with the professor's account during an assessment |

Put your own settings in `/etc/thot/system.yaml`, which the installer never changes. For example, to allow Debian and forbid Internet access for student programs:

```yaml
schema_version: thot.system/v1
host:
  providers: [kvm-alpine, kvm-debian]
  allow_internet: false
```

To run tests [directly on the computer](../docs/configuration.md#local-platform), add `local` to `providers`; it is not compatible with `allow_internet: false`. Thot can then install packages with `sudo`, only after the professor accepts it. Removing Thot does not remove them.

See [all the settings](../docs/configuration.md#system-configuration).

## Update

1. **Let the active run finish**, or stop it with `thot cancel`. Replacing the programs during a run can make its remaining tests fail.
2. **Export the reports that you need.** Until `v1.0.0`, a new version may not read runs saved by an earlier one. It refuses them with a message and does not change them.
3. Copy the project folders if you may return to the earlier version. A project used with a newer version may not work with an older one.
4. Run the installer of the new version.

## Remove

```sh
sudo bash thot-install.sh --uninstall
```

This removes the programs and the service. It keeps projects, settings in `/etc/thot` and prepared images in `~/.cache/thot`, which you can delete by hand.

## Network of the VMs

The VMs have no network unless the assessment asks for it.

| `student_tests` | Use | On the computer |
| --- | --- | --- |
| `allow`, without network tests | Default | Nothing. The VM has no network |
| `internet` | HTTP, REST and programs that need the Internet | Nothing. No bridge or libvirt network is needed. `host.allow_internet: false` forbids it |
| `allow` with a named network | `network/nmap` and `ssh/get_host_info` in a private laboratory | An administrator creates an active, isolated libvirt network |

With `internet`, a VM can reach every address that the computer can reach, including private networks and VPNs. No computer can connect to the VM.

Preparing the system image needs Internet access in all cases, except when a prepared image is already in the cache.

## Interrupted runs

The service starts the engine again when it fails, up to 5 times. Change the number with `supervisor.restart_attempts`. Finished tests are kept; the interrupted one starts again in a new VM.

| What happened | What to do |
| --- | --- |
| The computer restarted | Log in, and the run continues. To continue without logging in, enable *lingering* first: `loginctl enable-linger USER`. Thot never changes this setting |
| The engine failed 5 times | Look at the reason with `thot status`, correct it and use `thot run retry` |
| The disk filled up | Free some space. If the run does not advance, use `thot cancel` and then `thot run retry`. A paused VM does not continue by itself |
| The run was cancelled or failed | `thot run retry` executes only what is missing. It also works after `thot cleanup` |
| The programs of Thot changed during the run | Install the earlier version again, or cancel and use `thot run retry` |

Do not edit or move a project during a run.

## Free space

| Command or folder | What it removes |
| --- | --- |
| `thot cleanup [RUN_ID]` | Disks and copies of submissions of a finished run. Results, reports and original submissions are kept |
| `thot cache` | Nothing: it lists the prepared images, their size and last use. Delete the folder of an old one by hand when no run is active; Thot prepares it again if needed |

`thot cleanup` checks that each VM and disk belongs to the run. If something does not match, it keeps it and says why.

## Diagnose

| Where | What it shows |
| --- | --- |
| `thot status` | State of the run, a table of students and tests, and students who need attention. `--yaml` gives only the state, for scripts |
| `journalctl --user -u thot-local-agent` | Messages of the service and the engine |
| `runs/<run ID>/<student>/<test>/<test>.log` | All the attempts of one test |
| `runs/<run ID>/runtime/ownership.yaml` | VMs and disks created by the run |
| `virsh -c qemu:///session list --all` | VMs of the account. Those of Thot start with `thot-` |

Never edit the files of a run to solve a problem.
