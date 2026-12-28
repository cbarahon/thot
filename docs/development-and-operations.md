# Development and Operations Guide

> **On-demand v1.** Keep originals in `instances/<group-id>/deliveries/`. Assign nested paths such as `file:student-01/divide.sh` in the instance and use only logical delivery IDs in the assessment. Staging and evidence belong to the run. See the [v1 source rules](configuration.md#instance-data-and-source-identities). The released workflows below use their existing intake rules.

This guide documents concrete development and operational procedures for the available tools. Its installation commands, schemas, and service setup are implementation-specific and are not the target architecture. For target behavior, see [architecture](architecture.md), [requirements](requirements.md), and [open architecture questions](architecture-questions.md); migration analysis is tracked separately in [migration plan](migration-plan.md).

---

## 1. Building and Developing

### 1.1. Workspace Build, Test, and Lint

Thot uses Rust 2024 conventions and a Cargo workspace (`crates/` and `apps/`):

- `make build`: Builds all workspace crates in release mode.
- `make test`: Runs workspace unit and integration tests.
- `make fmt`: Formats all Rust code with `cargo fmt`.
- `make lint`: Runs Clippy across workspace targets (`-D warnings`).
- `make check-links`: Reports Markdown links to files that do not exist.
- `make check`: Runs the formatting, lint, test and link checks. It changes no files.
- `make hooks`: Enables the Git hooks in `.githooks/`. Run it once in each clone. Formatting is then checked before each commit and `make check` runs before each push.
- `cargo check --workspace`: Quick local typecheck.

For the KVM guest agent (`thot-alpine-agent`) and native test modules (`thot-test-modules`), build static Linux x86-64 musl binaries:

```sh
rustup target add x86_64-unknown-linux-musl
RUSTFLAGS='-C target-feature=+crt-static' cargo build -p thot-alpine-agent --target x86_64-unknown-linux-musl --release
cargo build --release --target x86_64-unknown-linux-musl -p thot-test-modules
```

> VirtualBox integration tests require an SSH-accessible VirtualBox host with the pinned version; `cargo check --workspace` and unit tests do not establish host VM integration.

### 1.2. Developing Native Test Modules

The [standalone CLI decision](decisions/0016-standalone-test-cli.md) defines the next interface for internal and external executables. Use the [test developer guides](reference/tests-reference.md#develop-a-test) for registration, parameter encoding, short switches and infrastructure diagnostics. The instructions below describe the earlier SDK protocol.

Native test modules are static Linux x86-64 executables invoked inside the disposable guest by `thot-alpine-agent`.

1. **Implement the handler** in `apps/thot-test-modules/src/` and register a `[[bin]]` in `apps/thot-test-modules/Cargo.toml`. Use `thot_test_sdk::serve` with a handler taking `&TestRequest` and `&mut TestContext` (see `output_fixture.rs` for a compact example; ABI contracts live in `crates/thot-core/src/native_test.rs` and `crates/thot-test-sdk/src/lib.rs`).
   - Match `request.operation`, validate parameters, and return `Observation` (`exit_code`, `stdout`, `stderr`) or `ModuleError` (`ModuleError::Infrastructure` for missing tools or host/guest environment failures).
   - Write declared output files under the supplied output directory; the SDK validates outputs and generates the ABI v2 manifest.
2. **Add the specification** in `packaging/native-tests/<module>.json` declaring `module_id`, `package`, `capabilities`, `operations`, `parameter_specs` (`kind`, `cardinality`, `required`, `default`, `max_bytes`), and `output_specs`.
3. **Update packaging lists** in `.github/workflows/release.yml` and `deploy/install.sh` so the binary and manifest are shipped.
4. **Build and verify the catalogue**:
   ```sh
   cargo build --release --target x86_64-unknown-linux-musl -p thot-test-modules
   python3 packaging/native-tests/catalogue.py RELEASE_DIR vX.Y.Z
   python3 packaging/native-tests/catalogue.py RELEASE_DIR vX.Y.Z --verify
   ```
   `catalogue.py` hashes executable bytes (SHA-256) and rejects non-Linux-x86-64 ELF binaries or invalid manifests. Override the local catalogue directory at runtime with `THOT_NATIVE_MODULE_DIR`.
5. **Qualify guest dependencies**: Manifest `capabilities` do not install packages; ensure your project's `preparation.packages` / `preparation.scripts` install and smoke-test any required tools in the target sandbox.

### 1.3. Google Drive OAuth: Developer and Release Setup

Thot uses **one developer-registered OAuth Desktop client**; each professor consents individually using their own Google account. Never share developer access/refresh tokens.

#### Bundling Client Credentials

- **Local builds**: Set `THOT_GDRIVE_CLIENT_FILE` (pointing to Google's downloaded client JSON), place a single JSON file in the git-ignored `secrets/` directory, or set `THOT_GDRIVE_CLIENT_ID` and `THOT_GDRIVE_CLIENT_SECRET` at build time. Runtime environment variables override bundled values.
- **GitHub Releases**: Configure repository Actions secrets `THOT_GDRIVE_CLIENT_ID` and `THOT_GDRIVE_CLIENT_SECRET`.

#### Pilot Setup (External Testing Mode)

1. In [Google Cloud Console](https://console.cloud.google.com/), create a project and enable the **Google Drive API**.
2. Configure the Google Auth consent screen as **External** with publishing status **Testing** (do *not* use **Personal**, which cannot authorize other professors or convert to External).
3. Under **Audience -> Test users**, add every pilot professor's Google account.
4. Under **Data Access**, add scope `https://www.googleapis.com/auth/drive.readonly`.
5. Under **Clients**, create an OAuth client of type **Desktop app** (not web, device, or service account).
6. Note that External Testing refresh tokens expire after **7 days**, Workspace admins may block Testing/unverified apps, and switching client IDs requires moving/backing up old `~/.config/thot/google-drive-token.json` caches.

#### Pilot Acceptance Checks

Before trusting a Drive pilot:
- Verify consent, folder listing, and download with a separate test account and sample folder; compare SHA-256 against a known digest.
- Verify a second user obtains an isolated token cache.
- Test duplicate filenames, newly added files, token refresh, revoked consent, expired 7-day Testing auth, network interruption, and insufficient disk space.
- Confirm Drive originals remain untouched, credentials stay host-side in the default acquisition workflow, and neither credentials nor acquired file contents appear in result logs. If a future run explicitly enables sandbox-side credential use, verify that preflight identifies and authorizes that operation before execution.

#### Production Readiness

Before general distribution, register a production External OAuth app and complete Google's verification process (including restricted-scope assessment for `drive.readonly`), privacy policy, and branding. Note that installed Desktop client secrets are treated by Google as public client identifiers, not confidential server secrets.

---

## 2. Host Installation and Deployment

### 2.1. Installing a Published Release

On an x86-64 Linux host with systemd:

```sh
version=v0.2.1   # replace with the version you want
curl -fLO "https://github.com/cbarahon/thot/releases/download/$version/thot-install.sh"
sudo THOT_VERSION="$version" bash thot-install.sh
```

Choose the version on the [releases page](https://github.com/cbarahon/thot/releases). Versions `v0.x` are test releases, which GitHub's `releases/latest` address leaves out. Without `THOT_VERSION`, the installer uses that address and so does not find them.

The installer verifies the release checksum and installs `thot`, `thotd`, `thot-alpine-agent`, `thot-virtualbox-agent`, systemd socket/service units, `/usr/local/share/thot/VERSION`, `/usr/local/share/thot/modules/<version>/`, and sample configs under `/etc/thot/`.

### 2.2. KVM / Libvirt Host Setup (for `thot run`)

Follow the [KVM CLI host setup](../deploy/README.md#kvm-cli-host) for the on-demand Alpine provider. It requires KVM/VSOCK access for the professor and a working `qemu:///session` connection. The systemd user manager must receive the updated group membership before launching an engine.

A new run uses the latest official Alpine or Debian image, or the address in `platform.image_url`. Thot installs the packages inside the image with its own `apk` or `apt`, so preparation needs Internet access. Cache assets are immutable and digest-checked; writable overlays and cloud-init seeds belong to the run. Student network denial is enforced through the guest domain definition. See the [provider contract](../crates/thot-provider-alpine/README.md) and [how the image is chosen](configuration.md#choosing-the-image).

**Without Internet access.** Thot uses the last image that it prepared, and says so. This works only if that image was already prepared with the same packages and settings, so run the assessment once with Internet access before the exam.

**Space.** Each new image, list of packages or Thot version adds a prepared system to `~/.cache/thot`. `thot cache` lists them with their size and last use, the oldest first. Thot does not delete them: delete the folder of one that is not in use, and Thot prepares it again if a run needs it.

### 2.3. Detached Runs and systemd Lingering

**Instance operations.** [Plan 006](on-demand-architecture-migration/006-instance-flow-plan.md) introduces `--instance` with `--group` compatibility. Preview with `thot instance prepare --instance ID --dry-run`; `thot validate` and `thot run --plan` are read-only. A normal new launch prepares a selected or unique CSV-backed instance under the instance lock before compiling the final plan. Destructive conflicts stop the launch. Protect CSV inputs, generated files, overrides, backups and snapshots as student data. Every nonempty extra CSV column is retained as a student property; blank cells retain a null value and resolve as missing inputs. Recovery, reports and reevaluation use the saved run without regenerating the roster.

#### Upgrading and rolling back generated instances

Install the CLI, engine and matching catalog together while the agent is idle.
A v1 installation can reject a v2 instance even when the version strings match.
Back up the complete instance directory privately, including hidden state,
originals and overrides. Keep the previous distribution for rollback.
Run `thot validate --instance ID` and `thot instance prepare --instance ID --dry-run`
before publishing. A manual v1 instance without a CSV still works. For migration
use a fresh instance directory and transfer corrections explicitly.

To roll back, stop new launches and restore the saved directory as a unit.
An `instance.bak_*` file alone contains only generated YAML. Compare it with
the current output to recover corrections, or regenerate from the corresponding
original CSV, sources and overrides in a fresh directory. Restore the earlier
distribution together with the v1 project if reverting binaries. Retain the
run directories and snapshots. Never edit the digest to bypass a conflict.

The on-demand CLI installs `thot-engine` beside `thot` and uses `/etc/systemd/user/thot-local-agent.service`. Launch with `thot run [PROJECT] [--group ID]`. The launcher waits for engine confirmation and then for running or terminal status. Use `thot status --watch`, `thot cancel [RUN_ID]`, and `thot report [RUN_ID]` to inspect or control the run. For a terminal run, `thot run checks [RUN_ID]` recomputes and updates checks, marks, rubrics, and grades from committed evidence without rerunning tests or creating a run; omit the ID to use the project's selected run. For each frozen instructor-review check, record one immutable decision with `thot review RUN_ID STUDENT_ID CHECK_ID pass|fail [NOTE]`; the evaluation and report are refreshed from committed evidence. A review command must run as the instructor account that should be recorded and can only edit a terminal run.

System and personal YAML set `supervisor.restart_attempts` (0–20, default 5) and `supervisor.authorization_timeout_seconds` (1–86400, default 300). The launcher writes a private user-unit drop-in for that restart budget. The agent preserves an active engine across its own restart using the inherited account lock, process start identity and authenticated status. Durable run state stays under `runs/`; the private recovery pointer stays under `$XDG_STATE_HOME/thot/`, falling back to `~/.local/state/thot/`.

#### Run authorization

When a run needs authorization, `thot run` displays the warnings in the launching terminal and asks `Approve this run? [y/n]`. Enter `y` or `yes` to approve the exact run, plan digest and risk set; enter `n` or `no` to refuse and cancel before assessment starts. Answers are case insensitive. Empty or invalid answers repeat the question. The engine's authorization deadline continues while you decide; if it expires, the run fails with `authorization timed out`.

Runs without warnings proceed automatically. If stdin or stderr is not a terminal, or input reaches EOF, the launcher prints the project directory and the standalone commands `thot authorize --approve` and `thot authorize --refuse`, then continues monitoring without submitting a decision. Piped text cannot grant approval. If another client decides while the prompt is open, the launcher follows the engine's decision. The launcher returns when the engine starts running or the run ends.

#### Service lifecycle and recovery

The supervised engine now checks the extracted Alpine provider before dispatch. Step 6 supplies workflow scheduling; accepted plans currently report the pending scheduler as a durable failure. Reconciliation currently closes an engine-lost run only when its ownership manifest has no resources. Resource-bearing recovery remains assigned to step 8.

The target on-demand workflow uses a user-level `thot local agent` systemd service to supervise assessment engines after the CLI or Web launcher exits. Starting a run enables and starts the unit with `systemctl --user enable --now thot-local-agent.service`; `--now` starts it immediately and `enable` arranges for it to start with the user manager at boot. Thot disables its unit on terminal shutdown, without stopping the already-running agent before its clean exit. Use `Restart=on-failure` with five automatic restart attempts per recovery episode by default and a user configuration override so crashes can recover but successful completion does not restart the unit. Thot never enables or disables systemd lingering.

Systemd lingering is a per-user operating-system setting. When enabled, the user's service manager can start user services during boot and keep them available without an interactive login. This allows Thot's agent to recover an assessment after reboot, but it also means that user services configured for boot can run while the professor is logged out. Enable or disable lingering only when the professor chooses to do so, using the system's normal `loginctl` workflow (administrator authorization may be required): `loginctl enable-linger "$USER"` enables it and `loginctl disable-linger "$USER"` disables it. Check the current setting with `loginctl show-user "$USER" -p Linger`. Without lingering, a detached assessment may continue after the launcher exits and may survive logout depending on the session configuration, but automatic agent startup after reboot is not guaranteed. Lingering does not preserve a process through reboot; recovery depends on the agent restarting and the engine's persisted run state.

With lingering enabled, systemd starts the user manager at boot; the enabled Thot unit can then start and reconcile/recover the run. Without lingering, automatic startup after reboot is not guaranteed. The service and agent do not preserve an engine process through reboot: recovery uses persisted run state and repeats an interrupted test from its beginning at a safe boundary. On agent restart, the agent first searches for a live engine and queries its status/project/run identity before deciding whether recovery is needed. The engine is the controller and supervisor for the active assessment. Internal tests must be idempotent; professors are responsible for idempotent external tests.

During startup the launcher polls engine status and handles [run authorization](#run-authorization). Refusal cancels the run. An expired authorization deadline marks it failed. Once the engine reports `running`, the launcher can exit and the professor can follow progress with `thot status --watch`.

Only one assessment process is supported at a time. If another launch reports an active run, inspect its project/status through the local UI or CLI, cancel it explicitly if needed, or wait for completion before starting another.

For target guest acquisition, preflight warns that a credential-bearing template remains in a private cache and that every student clone inherits the token. Approval is required on every run that creates or reuses the template. Remove unused credential-bearing templates with explicit cache cleanup and revoke the token through the provider when needed. See [ADR 0013](decisions/0013-acquisition-boundary-and-risk-authorization.md).

### 2.4. Daemon (`thotd`) and VirtualBox Agent Deployment

Fresh installations enable socket activation (`thotd.socket` and `thot-virtualbox-agent.socket`) on loopback (`127.0.0.1:8081` by default for `thotd`), shutting down after an idle minute once work finishes.

- **Native sandbox runs via `thotd`**:
  - Configure `/etc/thot/thotd.env` (`THOT_ALPINE_AGENT` if not `/usr/local/bin/thot-alpine-agent`, `THOT_GDRIVE_TOKEN_FILE` with `0600` ownership for `thotd`, `THOTD_ARTIFACT_ROOT`, `THOTD_STORAGE_ROOT`).
  - Grant the `thotd` service user KVM/libvirt access and configure `runtime.storage_root` in `/etc/thot/sandbox-defaults.yaml` to a path accessible by `thotd`, `libvirt`, and QEMU.
  - Deploy `thotd` only behind a trusted administrative boundary; it has no built-in multi-user authentication.
- **VirtualBox agent (`/etc/thot/thot-virtualbox-agent.config.yaml`)**:
  - Set `ssh.host`, `ssh.user`, `ssh.port`, `ssh.known_hosts` (pinned host key), `ssh.vbox_user_home`, and exact `ssh.expected_vbox_version`.
  - Restrict `allowed_output_roots`, `allowed_delivery_roots`, and `allowed_vm_storage_roots`. Ensure both `thotd` and the VirtualBox host can access test output folders.
  - On first startup, `thot-virtualbox-agent` logs its generated Ed25519 public key; add it to `~/.ssh/authorized_keys` on the VirtualBox host.
  - Set `THOT_VBOX_AGENT_URL` (and `THOT_VBOX_AGENT_TOKEN` if listening beyond loopback) in `/etc/thot/thotd.env`.

---

## 3. Project Configuration and Deliverable Setup

### 3.1. Sandbox Project Configuration (`configuration.thot.yaml`)

A sandbox project directory contains `configuration.thot.yaml`, a roster (`students.yaml` or `students.csv`), assignments (`assignments.yaml`), and optional `extern/` scripts. Start from an example (`examples/ova-screening-kvm-debian` or `examples/kvm-alpine-poc`) and inspect expanded defaults with `thot config show --effective`.

#### Top-Level Properties

| Property | Meaning |
| --- | --- |
| `schema_version` | Use `thot.dev/v4` for `$.student` and `from_result` parameter bindings (`v2`/`v3` treat parameter strings literally). |
| `project_id` | Identifier used in generated sandbox names. |
| `name` | Human-readable project name. |
| `language` | Report language (default `en`). |
| `students_file` | Roster path (defaults to `students.yaml`, falling back to `students.csv`). |
| `assignments_file` | Assignment path (defaults to `assignments.yaml`). |
| `delivery_folder` | Local delivery directory (relative paths resolve under the project). |
| `delivery_agent` | `{kind: local, path: ...}` or `{kind: gdrive, folder_url: ...}`. Defaults to local delivery when omitted. |
| `delivery_limits` | `max_bytes` (default `134217728` / 128 MiB; max 64 GiB) and `max_files` (default `10000`; max 100,000). |
| `sandbox_platforms` | List of sandbox definitions (currently validated as 1 entry). |
| `runtime` | Host runtime overrides (must use absolute paths for storage/temp dirs). |

#### `sandbox_platforms[]` Properties

- **`id`**, **`kind`** (`kvm-debian` or `kvm-alpine`), **`profile`** (`debian-libvirt` or `alpine-ova`).
- **`resources`**: Shorthand `{cpus, memory_mib, disk_gib}` (do not duplicate with `lifecycle.template_vm`).
- **`preparation`**: Shorthand `{timeout_seconds, packages: [...], scripts: [{path, sha256, timeout_seconds}]}`.
- **`lifecycle`**: Fine-grained overrides for `template_name`, `template_image` (`distribution`, `release`, `architecture`, `image_url`, `sha512`), `template_vm` (`vcpu`, `memory_mib`, `disk_gib`, `firmware`), `template_packages`, `agent`, `project_clone`, `preparation`, and `student_clone`.
- **`limits`**: `vcpu`, `memory_mib`, `disk_gib`, `preparation_timeout_seconds`, `stdout_bytes`, `stderr_bytes`.
- **`network`**: Per-phase policies for `template_install`, `preparation`, and `student_tests`.
- **`inputs`**, **`extern`**: Input staging mappings (`role`, `path`/`path_template`, `copy_to`, `read_only`) and external test `parameter_specs`/`output_specs`.
- **`tests`** and **`evaluation`**: Ordered test definitions and scoring rules.

The target architecture captures raw stdout and stderr separately without validating or transforming them by default. Per-stream byte limits are configurable; output past a limit is truncated and truncation is recorded. Student expedient YAML has no file size cap. Configured filters and checks may parse captured data into processed views. No rounding is applied by default; evaluation modules document any rounding they perform. A result depending on an infrastructure-failed test remains null/pending, and Thot reports the infrastructure error in run status. Missing-submission policy is configured per project.

#### `tests[]` and Parameter Bindings (`thot.dev/v4`)

Each authoring test defines `id`, `test` (native operation or `extern/<path>`), optional `parameters`, `timeout_seconds`, and `requires` (earlier test ID or `{test: ID, JSONPath: expr}` within the same platform).

- **Student selectors**: Whole strings starting with `$.student` (e.g., `"$.student.ova"`, `"$.student.pdf[0]"`, `"$.student['website-url']"`) bind from the joined roster/assignment context. To pass a literal string starting with `$.student`, use `{literal: "$.student.name"}`. Parameters of kind `query` always remain literal.
- **Deferred result bindings**: Bind from an earlier test in the same platform/student run:
  ```yaml
  partition_number:
    from_result:
      test: inventory
      field: "$.stdout"          # stdout, stderr, or exit_code
      jsonpath: '$.partitions[?(@.os_hint == "arch")].partition_number'
      # or regex: 'partition=([0-9]+)', group: 1
  ```
- **Delivery filtering**: `deliverable_filter: '(?i).*\.pdf'` matches filenames by regex and expands `'{deliverables}'` in legacy `argv` form. Tests matching no files record **Not delivered** and skip VM creation if no other test needs staging.

#### `evaluation` and `runtime`

- **Checks**: Named entries under `evaluation` specifying `tests: [...]` and optional `predicate` (with optional `decode: stdout` to parse bounded JSON stdout into `observation`), or `review: instructor` (with optional `tests: []` for external artifacts like PDFs).
- **Rubric**: `calculation: weighted_sum`, `scale`, and `criteria: [{check, points}]`. Expanded form also supports `items[]` and `infrastructure_errors`.
- **Runtime overrides**: `storage_root`, `temp_dir`, `host_command_timeout_seconds`, `agent_idle_seconds`, `guest_boot_timeout_seconds`, `transfer_timeout_seconds`, `virtiofs_enabled` (default `false`), `virtiofs_output_bytes` (default 64 MiB, max 2 GiB), `virtiofs_output_inodes` (default 1,024, max 100,000). **Warning**: Virtiofs writes directly to the host directory and checks sizes post-write; configure OS filesystem quotas if enforcing strict in-run guest disk bounds.

### 3.2. Rosters, Assignments, and Delivery Agents

- **Rosters (`students.yaml` / `students.csv`)**: CSV accepts English, Spanish, and Catalan headers (e.g., `Nom,Cognoms,student_id,Adreça electrònica`). Extra columns become snake-case properties on `$.student` while preserving leading zeroes.
- **Assignments**:
  ```sh
  thot assignments guess > proposed-assignments.yaml
  # Review draft, add missing resources/locators, then import atomically:
  thot assignments import proposed-assignments.yaml
  thot assignments get
  ```
  Supports shared groups (`student_ids: [s1, s2]`), `deliverable` + `deliverable_id`, or named `resources` (`resources: { ova: { name: "...", locator: "gdrive:FILE_ID" } }`).
- **Google Drive professor setup**:
  1. Set `delivery_agent: { kind: gdrive, folder_url: "https://drive.google.com/drive/folders/..." }`.
  2. Run `thot deliveries list PROJECT` as your normal user and consent in the browser within 5 minutes.
  3. **Headless remote host over SSH**: Leave `thot deliveries list` running, note the printed `PORT`, and run from your local desktop terminal:
     ```sh
     ssh -N -L 127.0.0.1:PORT:127.0.0.1:PORT USER@REMOTE_HOST
     ```
     Open the printed URL in your local browser, then stop the tunnel with `Ctrl+C` once the terminal confirms listing succeeded. Tokens are stored in `~/.config/thot/google-drive-token.json` (`0600`).
  4. Test downloading one file without overwriting existing paths:
     ```sh
     thot deliveries get FILENAME PROJECT --output ./review/FILENAME
     ```

---

## 4. Packaged Native Test and Assessment Reference

### 4.1. Native Test Catalogue

For current on-demand operation availability and approved CLI changes, use the [tests reference](reference/tests-reference.md). The historical catalog below includes operations outside the current package.

Parameters marked **Req** must be supplied or resolved. File limits are in bytes. Preparation must install required guest packages (`libvirt`, `qemu`, `libguestfs-tools`, `guestfs-tools`, `nmap`, `tesseract-ocr`, etc.).

#### `thot.test.disk` (`thot-test-disk`, capabilities: none)

| Operation | Parameters (`kind (cardinality)`, required, default, max_bytes) | Purpose |
| --- | --- | --- |
| `libguestfs/disk_info` | `disk_path` (`file(one)`, req, 128 GiB), `disk_name` (`text(one)`) | Inspect disk/partition layout and filesystem metadata. |
| `libguestfs/linux_rootfs_info` | `disk_path` (`file(one)`, 128 GiB), `disk_name` (`text(one)`), `ova` (`file(one)`, 25 GiB), `imported_vm` (`text(one)`, 64 B), `disk_id` (`text(one)`, 41 B), `partition_number` (`integer(one)`) | Inspect Linux root filesystem (first root for standalone `disk_path`, or targeted partition via `ova`/`imported_vm` + `disk_id` + `partition_number`). |
| `libguestfs/linux_tinycore_info` | `disk_path` (`file(one)`, req, 128 GiB), `disk_name` (`text(one)`) | Inspect Tiny Core Linux CPIO initramfs and boot storage. |
| `ova/inspect_disks` | `ova` (`file(one)`, 25 GiB), `imported_vm` (`text(one)`, 64 B) | Pre-boot read-only inventory of OVA or imported VM disks, partitions, ESP, and root candidate hints. |
| `libguestfs/windows_system_info` | `disk_path` (`file(one)`, 128 GiB), `disk_name` (`text(one)`), `ova` (`file(one)`, 25 GiB), `imported_vm` (`text(one)`, 64 B), `disk_id` (`text(one)`, 41 B), `partition_number` (`integer(one)`, req) | Inspect a targeted Windows partition (system files, recovery markers, `CurrentVersion` registry). |

#### `thot.libvirt.ova-vm` (`thot-test-libvirt`, capabilities: `libvirt.system`)

| Operation | Parameters | Purpose & Notes |
| --- | --- | --- |
| `libvirt/import_ova` | `ova` (`file(one)`, req, 25 GiB), `name` (`text(one)`, req), `max_vcpus` (`int(one)`, def `32`), `max_memory_mib` (`int(one)`, def `65536`) | Import OVA into guest-local libvirt. A declared OVF NVRAM member seeds the owned UEFI variable store when its size and EDK2 store header match the installed OVMF template; absent NVRAM uses a fresh template, and incompatible NVRAM is rejected. Exit code `2` (`required OVA was not supplied`) when selector omits missing OVA; `1` for invalid OVA. |
| `libvirt/start_vm` | `name` (`text(one)`, req) | Start the named libvirt VM and inspect state. |
| `libvirt/stop_vm` | `name` (`text(one)`, req) | Stop the named libvirt VM (forced power-off after shutdown timeout). |
| `libvirt/destroy_vm` | `name` (`text(one)`, req) | Undefine the owned libvirt VM and remove owned files. |
| `libvirt/boot_capture` | `name` (`text(one)`, req), `boot_capture` (`bool(one)`, def `true`), `boot_option` (`int(one)`), `detection_timeout_ms` (`int(one)`, def `60000`, max `150000`), `capture_interval_ms` (`int(one)`, def `400`, range `100..2000`), `diagnostic_frame_count` (`int(one)`, def `16`, max `16` catalog artifacts), `time_to_capture_ms` (`int(one)`, def `60000`) | Cold-boot a transient overlay with a private copy of the imported OVMF variables (including verified OVA boot entries when available), sample the framebuffer at the configured interval, detect menu via OCR/serial, optionally select `boot_option`, and emit optional screenshots plus bounded diagnostic frames. Longer intervals reduce OCR overhead on nested KVM hosts; detection and node deadlines must leave enough wall time for pause/capture/OCR processing. |

#### `thot.test.network`, `thot.test.ssh`, `thot.test.output-fixture`

- **`network/nmap`** (`thot-test-network`, caps: `network.tcp-connect`, `network.nmap`): `host` (`text`, req), `ports` (`text`), `top_ports` (`int`, def `1000`), `exclude-ports` (`text`).
- **`ssh/get_host_info`** (`thot-test-ssh`, caps: `network.tcp-connect`, `network.ssh-password-auth`): `host` (`text`, def `127.0.0.1`), `port` (`int`, def `2222`), `user` (`text`, req), `pass` (`text`, req).
- **`test/output_fixture`** (`thot-test-output-fixture`, caps: none): `size_bytes` (`int`, req); emits `fixture.bin` (max `65011712` bytes).

#### `thot.stats` (`thot-test-stats`, capabilities: none)

- **`stats/regex_extract`**: `tests` (`text(many)`, req), `property` (`text(one)`, req), `data_type` (`text(one)`, def `text`), `regex` (`text(one)`, req).
- **`stats/yaml_extract`**: `tests` (`text(many)`, req), `property` (`text(one)`, req), `data_type` (`text(one)`, def `text`), `JSONPath` (`query(one)`, req).
- **`aggr/select`**: `tests` (`text(many)`, req), `property` (`text`, def `exit_code`), `condition` (`text`, def `==`), `value` (`any`, def `0`).
- **`aggr/join`**: `tests` (`text(many)`, req), `filter_property`, `filter_condition`, `filter_value`.
- **`import/csv`**: `filepath` (`file(one)`, req, 16 MiB), `external_id` (`text`), `delivery_name` (`text`).

#### `thot.virtualbox.ova-vm` (`thot-test-virtualbox`, capabilities: `virtualbox.manage`)

- **`VirtualBox/import_ova`**: `name` (`text`, req), `ova` (`file`, req, 20 GiB).
- **`VirtualBox/start_vm`**, **`VirtualBox/stop_vm`**, **`VirtualBox/destroy_vm`**: `name` (`text`, req).

### 4.2. Legacy VM Activity Engine Reference (`configuration.yaml`)

The legacy daemon path (`thot run create`) uses a distinct project syntax:

- **Project options**: `activity_name`, `delivery_folder`, `concurrency` (`1`–`64`; use `1` for VirtualBox/SSH shared port 2222), `timeout` (`1`–`86400`), `rubrics_multiplier` & `evaluation_multiplier` (default `1`; compounding emits warning), `not_delivered_mark` (number or `null`), `tests` (supporting `repeat`, `requirements`, `filter_grep`, `filter_jsonpath`), `checks`, `rubrics`, `evaluation`.
- **Current filters**: In the current-format runner, `filter_jsonpath` (evaluated first) and `filter_grep` accept a string, list, or labeled mapping (emitting YAML). Original streams remain in `stdout.txt`/`stderr.txt`. The target architecture makes these existing filter semantics available to every test with eligible output.
- **Checks**: `pass`, `regex_match`, `regex_extract`, `yaml_match`, `yaml_extract`, `stats/regex_extract`, `stats/yaml_extract`, `aggr/checks` (`all`, `any`, `one`, `none`, `majority`, or count comparisons), and `import/csv`. Comparisons support `<`, `<=`, `>`, `>=`, `==`, `!=`, `contains`, `r'<regex>'`, `json'<JSONPath>'` over `number`, `text`, `date` (`YYYY-MM-DD`), and `datetime` (RFC 3339).
- **Rubrics & Evaluation**: `avg`, `max`, `min`, `median`, `p1`–`p99`, `sum`, `weighted_avg` (`weights` list), and `import/csv` (keyed by `external_id` or `delivery_name`).

---

## 5. Running, Inspecting, Maintaining, and Troubleshooting

### 5.1. Sandbox CLI Workflow

```sh
thot validate
thot config show --effective
thot deliveries list .
thot run
thot status --watch
thot log --follow
thot report
thot sandbox report results/<run-id> --view student --html student-report.html
```

- `thot run` starts a background local worker and prints a run ID; results persist under `results/<run-id>/`.
- Never run `thot run` with `sudo` in normal operation (it alters config home and storage ownership).
- For `review: instructor` checks in the pilot, automatic marks remain pending; record human verdicts and artifact references using the instructor report and worksheet (`examples/ova-screening-kvm-debian/README.md`).

### 5.2. Daemon CLI and Maintenance Workflows

- **Runs**: `thot run create PROJECT [--deliveries DIR]`, `thot run list`, `thot run status [RUN_ID]`, `thot run checks [RUN_ID]`, `thot run expedient ID`, `thot run cancel RUN_ID`, `thot run cleanup ID`, `thot run delete RUN_ID`.
- **Reports**: `thot report test_stats|checks_stats|rubric_stats|expedients [RUN_ID]` (`--csv`, `--yaml`, `--json`), `thot report grades --students|--professor|--evaluation-items|--all [RUN_ID] [--output-dir DIR]`.
- **Maintenance**: `thot clean` (remove confirmed orphan runtime data), `thot prune` (keep latest run per project, interactive confirmation), `thot reset` (requires 6-digit confirmation challenge).
- **Native daemon HTTP routes**: `POST /api/v1/sandbox/runs`, `GET /api/v1/sandbox/runs`, `GET /api/v1/sandbox/runs/{run_id}?view=instructor|student|export`, `GET /api/v1/sandbox/runs/{run_id}/artifacts/{sha256}`.

### 5.3. Troubleshooting

| Symptom | Likely Cause | Resolution |
| --- | --- | --- |
| `/dev/kvm` permission denied or libvirt connection fails | User not in `kvm`/`libvirt`/`libvirt-qemu` groups, or session not reloaded | Run `usermod -aG kvm,libvirt,libvirt-qemu "$USER"`, log out and back in, check `groups`. |
| Preparation hangs or cannot install packages | `libvirt` `default` NAT network inactive | Run `sudo virsh net-start default` and `sudo virsh net-autostart default`. |
| `thot deliveries list` fails with OAuth/refresh error | 7-day External Testing token expired, consent revoked, Workspace block, or client ID mismatch | Re-run `thot deliveries list PROJECT`; if client ID changed, back up/remove `~/.config/thot/google-drive-token.json` first. For `thotd`, re-authorize with CLI and update `THOT_GDRIVE_TOKEN_FILE` (`0600`). |
| Headless OAuth browser cannot reach `127.0.0.1:PORT` | Callback binds on remote host's loopback | Open `ssh -N -L 127.0.0.1:PORT:127.0.0.1:PORT USER@HOST` from the local machine with the browser during the 5-minute window. |
| `ModuleError::Infrastructure` on `ova/inspect_disks` or `libguestfs/*` | Missing `virt-filesystems`/`virt-inspector`/`guestfish` inside guest (e.g., on `kvm-alpine`) | Use `kind: kvm-debian` (`profile: debian-libvirt`) and install `guestfs-tools`/`libguestfs-tools`/`guestfish` in preparation. |
| `virtiofs` mount fails or `virtiofsd` missing | Host lacks `virtiofsd` or shared memory support | Set `runtime.virtiofs_enabled: false` (default VSOCK transfer) or install `virtiofsd`. |
| Out-of-memory or disk full during large OVA import | OVA, extracted VMDK/VDI, and converted qcow2 coexist during import | Provision adequate host RAM and disk across `/var/lib/libvirt/images/thot-kvm-*`, `/tmp`, and project staging. |
| VirtualBox agent SSH/version failure | Host key not pinned, `VBoxManage` version mismatch, or path outside allowlist | Check `journalctl -u thot-virtualbox-agent`, verify `known_hosts`, `expected_vbox_version`, and `allowed_*_roots`. |
