# Deploy Thot

Thot is a Rust workspace with three runtime pieces: `thotd` coordinates project runs, `thot-virtualbox-agent` executes VirtualBox tests as an independent HTTP service, and `thot` is the CLI. The agent connects to the VirtualBox host over SSH and invokes `VBoxManage` there. Built-in VirtualBox tests do not run `VBoxManage` inside the engine; the existing orphan-VM maintenance commands still use the daemon's local VirtualBox settings.

## Build and install

Create a release with `make deploy` after committing and pushing the release version. GitHub Actions publishes the CLI, daemon, VirtualBox agent, static Alpine guest agent, systemd units, and sample configuration. The installer places `thot-alpine-agent` beside `thot` so `thot run` can locate it automatically. Install a release on an x86_64 Linux systemd machine with:

```sh
sudo bash thot-install.sh
```

The installer creates the `thotd` service account, installs both services, and places configuration at `/etc/thot/thotd.env` and `/etc/thot/thot-virtualbox-agent.config.yaml`. It does not install VirtualBox on the remote execution host.

Fresh installations enable `thotd.socket` and `thot-virtualbox-agent.socket`. Their loopback listeners start the corresponding service on the first request. Active runs keep the daemon alive. Once requests and work finish, the service exits after an idle minute. For custom bind addresses or ports, change the socket's `ListenStream` and the service's bind configuration together. Existing active or enabled services are retained on upgrade. After their work finishes, follow the installer's printed command to switch to socket activation.

### KVM Alpine CLI host

For `thot run`, use a Linux host with hardware virtualization enabled and install the KVM host packages. On Debian 13:

```sh
sudo apt update
sudo apt install qemu-system-x86 libvirt-daemon-system libvirt-clients virtinst libguestfs-tools cloud-image-utils curl
sudo systemctl enable --now libvirtd
sudo virsh net-autostart default
sudo usermod -aG kvm,libvirt,libvirt-qemu "$USER"
sudo install -d -o "$USER" -g libvirt-qemu -m 2770 /var/lib/libvirt/images/thot-alpine-poc
```

The release build also packages the static Alpine guest agent. Maintainers building locally before `make deploy` need `musl-tools` and the Rust target `x86_64-unknown-linux-musl`; the GitHub release workflow installs both automatically.

After logging in again to apply group membership, confirm `/dev/kvm` exists and `sudo virsh net-list --all` shows the `default` network active. The `libvirt-qemu` group lets the CLI create linked images that QEMU can open and lets the professor create later overlays from libvirt-owned backing files. Keep the dedicated directory restricted to the professor and QEMU. The current preparation phase needs the default libvirt NAT network to install configured Alpine packages; student VMs launch without a network device. Thot's Alpine preparation persists the kernel argument `no-kvmapf` in `/etc/update-extlinux.conf` and regenerates the extlinux menu. This disables paravirtualized asynchronous page-fault handling in the Alpine guest that hosts nested KVM; it is not applied to the host kernel or imported student OS. Thot records the effective kernel command line in preparation evidence and rebuilds the prepared baseline when this platform policy changes. See the [KVM Alpine runtime policy](../docs/implementation/kvm-alpine-runtime.md). Run the CLI as `thot run PROJECT_DIR`, without `sudo`. The first run downloads a pinned cloud image and creates its template and prepared baseline under `/var/lib/libvirt/images/thot-alpine-poc` (override with `THOT_KVM_ALPINE_ROOT`). Ensure the host has free disk space for the base image, prepared baseline, and per-student overlays. This KVM workflow currently uses the CLI's detached local worker and durable project results; daemon supervision and crash recovery remain in migration work.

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

## Sandbox project API

`thotd` also exposes `POST /api/v1/sandbox/projects/validate` and
`POST /api/v1/sandbox/runs` for `configuration.thot.yaml` projects. The request
body is `{"project_path":"/srv/thot-projects/course"}`; run creation may also
include `delivery_directory`. Poll
`GET /api/v1/sandbox/runs/{run_id}?project_path=/srv/thot-projects/course` for
the verified run status. The API binds to loopback by default. Project and
delivery paths must be readable by `thotd`; results are written under the
project's `results/` directory.

This API executes the same local KVM worker as `thot run`. Prepare the daemon
host with the [KVM Alpine CLI host requirements](#kvm-alpine-cli-host), then
grant the `thotd` account the required `kvm`, `libvirt`, and `libvirt-qemu`
access, for example on Debian with `sudo usermod -aG kvm,libvirt,libvirt-qemu thotd`.
Create the configured storage directory writable by `thotd` and the QEMU group:

```sh
sudo install -d -o thotd -g libvirt-qemu -m 2770 /var/lib/libvirt/images/thot-alpine-poc
sudo systemctl edit thotd
```

Add this to the service drop-in, then restart `thotd` after updating group
membership and the drop-in:

```ini
[Service]
ReadWritePaths=/var/lib/libvirt/images/thot-alpine-poc
```

Set
`THOT_ALPINE_AGENT` only when the packaged `/usr/local/bin/thot-alpine-agent`
path is not suitable. The legacy `/api/v1/runs` VM Activity workflow remains
separate while its project format is migrated.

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
