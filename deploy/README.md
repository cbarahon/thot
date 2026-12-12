# Deploy Thot

Thot is a Rust workspace with three runtime pieces: `thotd` coordinates project runs, `thot-virtualbox-agent` executes VirtualBox tests as an independent HTTP service, and `thot` is the CLI. The agent connects to the VirtualBox host over SSH and invokes `VBoxManage` there. Built-in VirtualBox tests do not run `VBoxManage` inside the engine; the existing orphan-VM maintenance commands still use the daemon's local VirtualBox settings.

## Build and install

Create a release with `make deploy` after committing and pushing the release version. GitHub Actions publishes the CLI, daemon, VirtualBox agent, static Alpine guest agent, systemd units, and sample configuration. The installer places `thot-alpine-agent` beside `thot` so `thot run` can locate it automatically. Install a release on an x86_64 Linux systemd machine with:

```sh
sudo bash thot-install.sh
```

The installer creates the `thotd` service account, installs both services, and places configuration at `/etc/thot/thotd.env` and `/etc/thot/thot-virtualbox-agent.config.yaml`. It does not install VirtualBox on the remote execution host.

Fresh installations enable `thotd.socket` and `thot-virtualbox-agent.socket`. Their loopback listeners start the corresponding service on the first request. Active runs keep the daemon alive. Once requests and work finish, the service exits after an idle minute. For custom bind addresses or ports, change the socket's `ListenStream` and the service's bind configuration together. Existing active or enabled services are retained on upgrade. After their work finishes, follow the installer's printed command to switch to socket activation.

### KVM CLI host

The on-demand Alpine provider uses Linux KVM and an ordinary user's libvirt session. On Debian 13, install the host tools and grant KVM access during workstation setup.

```sh
sudo apt update
sudo apt install qemu-system-x86 libvirt-daemon-system libvirt-clients virtinst libguestfs-tools cloud-image-utils
sudo modprobe vhost_vsock
sudo usermod -aG kvm "$USER"
```

Apply the group change to both the login session and systemd user manager before launching Thot. A host reboot applies both. Verify access as the professor.

```sh
test -r /dev/kvm && test -w /dev/kvm
test -r /dev/vhost-vsock && test -w /dev/vhost-vsock
virsh -c qemu:///session list --all
```

The release packages a static musl guest agent. Local maintainers need `musl-tools` and the Rust target `x86_64-unknown-linux-musl`. Prepared assets live under `~/.cache/thot/alpine/`; student overlays and seeds live in the owning run's `runtime/` directory.

Preparation installs host-fetched Alpine mirror packages into the image offline and records Bash/awk availability, package inventory and the generated `no-kvmapf` APPEND line. Student guests launch with networking denied by omitting the NIC. Run the CLI as the ordinary professor account. The provider checks unprivileged access and resources before dispatch. See the [provider boundary and qualification harness](../crates/thot-provider-alpine/README.md).

The supervised engine now uses this provider for preflight. Step 6 adds workflow scheduling and deliverable execution to the migrated path.

### Google Drive deliverables

The developer registers the Google OAuth Desktop application and bundles its client credentials at build time. A professor configures a Drive folder and consents as their own account. See the [professor instructions](../docs/guides/delivery-agents.md#google-drive-professor-setup)
and [developer testing and production setup](../docs/guides/google-drive-developer.md).
The private token cache is outside the project. Initial consent currently uses a
browser and a localhost callback; headless use requires the documented manual
cache transfer. Workspace policies can still block institutional accounts.

For daemon runs and assignment API calls, authorize with the CLI using the
same OAuth client, then securely provision the token cache for the `thotd`
service account. Set `THOT_GDRIVE_TOKEN_FILE` in `/etc/thot/thotd.env` to
the private cache path. The service user must own the file (mode `0600`)
and be able to write its parent directory to refresh the cache. Keep this
cache outside projects and guest storage. The daemon reports an authorization
error when it needs fresh consent. Its Drive identity and project filesystem
access are shared by requests handled by that daemon.

## Configure the VirtualBox agent

Edit `/etc/thot/thot-virtualbox-agent.config.yaml`. Set `ssh.host`, `ssh.user`, `ssh.port`, `ssh.known_hosts`, the remote `ssh.vbox_user_home`, and the exact qualified `ssh.expected_vbox_version`. Configure `allowed_output_roots`, `allowed_delivery_roots`, and `allowed_vm_storage_roots` to contain only approved paths. The sample maps engine paths `/srv/thot-projects`, `/var/lib/thot/artifacts`, and `/var/lib/thot/vms` to `/srv/thot-projects`, `/srv/thot-artifacts`, and `/srv/thot-vms` on the VirtualBox host. Mount or copy the project and retained OVA into those remote paths, and create `/srv/thot-vms` writable by the SSH account. Adjust both roots and mappings when your host uses different mounts. The engine and agent must both access each test output folder so agent evidence is available to the engine.

The agent creates an Ed25519 key pair on first startup and logs its public key. Add that key to the configured host account's `~/.ssh/authorized_keys`; that account must be able to run `VBoxManage` and write only to the dedicated VirtualBox profile and VM storage. Pin the host key in the configured `known_hosts` file. Do not enable password login, forwarding, or an interactive shell for agent use. Restart with `sudo systemctl restart thot-virtualbox-agent` after configuration changes. Check `journalctl -u thot-virtualbox-agent` for SSH, version, and profile readiness errors.

Set `THOT_VBOX_AGENT_URL` in `/etc/thot/thotd.env` to the agent URL. If the service listens beyond loopback, configure a protected `auth_token` in the agent file and set the same `THOT_VBOX_AGENT_TOKEN` for `thotd`. Keep the agent on a trusted network and firewall its HTTP port.

## Project files and run layout

A project is an unpacked directory or supported `.thot.gz`, `.thot.tgz`, or `.thot.zip` archive. Its canonical configuration is `configuration.thot.yaml` (legacy `configuration.yaml` is accepted). Rosters use `students.csv` or `students.yaml`; assignments use `assignments.yaml` or `assignments.json`. Deliverables are selected by `delivery_folder` or a CLI/API override.

Runs are stored under the project directory at `runs/<run-id>/`; archive projects use `/var/lib/thot/artifacts/projects/<project-id>/runs/<run-id>/`. Each run contains `run.yaml`, an immutable `snapshot/project/`, `expedients/<expedient-id>.yaml`, and per-test outputs in `tests/<submission-id>/<test-id>/`. Agents may write only inside their assigned test folder; expedient reports are written by the engine.

```sh
thot run create /srv/thot-projects/course/project
thot run status <run-id>
thot run expedient <expedient-id>
thot run cleanup <expedient-id>
thot run delete <run-id>
```

Deleting a finished run removes its run folder and database records. Project files and original deliveries remain. Test VM integration requires an SSH-accessible VirtualBox host with the pinned version, a dedicated empty profile, approved storage paths, and shared output/delivery access. A local workspace `cargo check --workspace` does not validate that host integration.

### Native Alpine test modules

New Linux releases install the built-in test catalogue and its executable
packages under `/usr/local/share/thot/modules/<version>/`. The workspace build
uses the Linux x86-64 musl target for the Alpine agent and test executables. The
release workflow hashes the executables after building them. For a development
installation, place the musl binaries in a private directory and generate the
catalogue with `python3 packaging/native-tests/catalogue.py DIRECTORY VERSION`.
Set `THOT_NATIVE_MODULE_DIR` to that directory when launching the CLI.
