# Migration Plan: Current Implementation to On-Demand Architecture

This document analyses the concrete gaps between Thot's current implementation and the target **on-demand architecture** defined in [architecture.md](architecture.md) and [requirements.md](requirements.md), and outlines an incremental migration plan that preserves compatibility for existing projects and workflows.

For the proposed first implementation slice, its dependencies and acceptance cases, see the [architecture review and POC decision record](architecture-review.md). The phases below describe the wider migration.

## 1. Executive Summary of Current vs. Target Model

| Dimension | Current Implementation | Target On-Demand Architecture |
| --- | --- | --- |
| **Execution topology** | Split: `thot run` spawns a detached `thot-kvm-alpine` worker; `thotd` runs a socket-activated HTTP + SQLite daemon for VirtualBox activities and `/api/v1/sandbox/runs`. | User-level `thot local agent` systemd service launches/supervises the engine; CLI/Web UI starts it, polls REST status, handles risk approval, and can detach. Lingering is professor-managed for reboot recovery. |
| **Project layout** | Flat directory (`configuration.thot.yaml` or `configuration.yaml`, single `students.*`, `assignments.*`, `results/<run-id>/` or `runs/<run-id>/`). | Structured separation: `project.yaml`, reusable `definition/`, multiple `instances/<group>/`, `deliveries/`, and immutable `runs/<run-id>/`. |
| **Deliverables** | Separate `thot-delivery` subsystem (`local` / `gdrive` `list`/`get`, per-student `InputLease` staging). | Acquisition, verification, and release modeled as workflow tests in the dependency graph with locks/reference counts/leases. |
| **Platform providers** | `SandboxProvider` trait exists in `thot-runner` with no registered implementations; `thot-kvm-alpine` dispatches `kvm-alpine`/`kvm-debian` directly; single-platform validation only. | Pluggable `SandboxProvider` implementations (`kvm-alpine`, `kvm-debian`, rootless `docker-container`, restricted `local`) with multi-platform task planning. |
| **Runtime & cache storage** | KVM images/baselines/overlays stored in `/var/lib/libvirt/images/thot-kvm-*` (`libvirt-qemu` group); VirtualBox uses remote SSH + `/var/lib/thot/vms`. | Project-specific runtime artifacts and manifests under `runs/<run-id>/runtime/`; reusable immutable assets in `~/.cache/thot/`; ephemeral state in `$XDG_RUNTIME_DIR`. |
| **Privilege & host helpers** | Legacy `thot-virtualbox-agent` is a socket-activated HTTP-to-SSH daemon; `thotd` maintenance calls local `VBoxManage`; virtiofs may require host mounts. | Initial target runs host-side components as the professor and does not include privilege escalation; any future need requires a separate decision. |
| **Assessment hierarchy** | Sandbox: checks (`0`/`1`, `decode: stdout`, `review: instructor`) + `weighted_sum` rubrics; Legacy: checks + rubrics + evaluation items. | Unified 4-level hierarchy: **Checks** (`0`/`1`), **Marks** (`0..1`) with applicability conditions, **Rubrics**, and multi-outcome **Grades** + persistent instructor review records. |
| **Concurrency & recovery** | Sandbox processes students sequentially; `thotd` marks stale SQLite rows `interrupted` on restart; cleanup manifests exist per VM operation. | Single assessment process per professor account on a host initially; user-agent supervision, atomic checkpoints, reconnect/recovery, safe-boundary retry, and resource reconciliation. |
| **Frontends & tools** | CLI (`thot`) + `thotd` HTTP API; some independent tools (`validate`, `deliveries`, `assignments`, `sandbox report`). | Full suite of engine-independent CLI tools (`validate`, `students`, `deliveries`, `inspect`, `reports`, `stats`, `archive`, `clean`) + customizable Web GUI with ephemeral local launcher. |

---

## 2. Detailed Gap Analysis

### Gap 1: Standalone On-Demand Engine Process and IPC (`thot-engine`, `thotd`, `thot-cli`)
- **Current state**: `crates/thot-engine` is a library crate; orchestration lives split across `crates/thot-engine/src/delivery_run_service.rs` (VirtualBox/daemon), `apps/thot-alpine-poc/src/main.rs` (`thot-kvm-alpine::run_with_id`), `apps/thot-cli/src/jobs.rs` (detached CLI worker), and `apps/thotd/` (HTTP + SQLite daemon).
- **Target gap**: Extract a single independently executable engine entry point launched on demand by the CLI or Web GUI backend over stdio, Unix domain socket, or ephemeral loopback HTTP. Support cooperative cancellation, optional detach/re-attach, progress streaming, and clean exit without requiring `thotd` or SQLite as authoritative state.

### Gap 2: Project Directory Evolution (`definition/`, `instances/`, `deliveries/`, `runs/`)
- **Current state**: `crates/thot-core/src/sandbox_project.rs` and `crates/thot-engine/src/project_config.rs` expect flat project directories with a single active roster/assignments pair and write outputs to `results/<run-id>/` (sandbox) or `runs/<run-id>/` (daemon).
- **Target gap**: Support the hierarchical `project.yaml` + `definition/` + `instances/<group>/` + `deliveries/` + `runs/<run-id>/` layout so one assessment definition can be reused cleanly across cohorts and years, while keeping a compatibility loader for existing flat `thot.dev/v4` and legacy projects.

### Gap 3: Deliverable Lifecycle Integrated into Test Dependencies
- **Current state**: `crates/thot-delivery` implements intake (`list`/`get`, Google Drive OAuth, `InputLease`), invoked by the runner outside the user-authored `tests[]` DAG. `requires` only references earlier test IDs or JSONPath predicates on prior test results, not deliverable availability.
- **Target gap**:
  - Represent acquisition and release as workflow tests; default credentialed downloads are brokered to the host-side Thot local agent, with run-scoped staging exposed by folder sharing or an explicit transfer test. Keep professor-managed `deliveries/` originals read-only.
  - Extend `requires` to express deliverable availability prerequisites and distinguish *not yet acquired*, *missing submission*, and *acquisition failure*.
  - Add engine-managed locks/reference counts/leases on `deliveries/` entries so concurrent tests or runs never prematurely delete a shared deliverable.

### Gap 4: Provider Abstraction Wiring and Container / Local Platforms
- **Current state**: `crates/thot-runner/src/sandbox_provider.rs` defines `SandboxProvider`, and `ProviderKind` includes `KvmAlpine`, `KvmDebian`, and `Host`, but no providers implement `SandboxProvider`. `thot_kvm_alpine::run_with_id` is called directly, and `sandbox_project.rs` enforces exactly one `sandbox_platforms` entry per project.
- **Target gap**:
  - Implement `SandboxProvider` for `kvm-alpine` and `kvm-debian`, routing both CLI and API through the trait dispatcher.
  - Add a rootless `docker-container` (Podman/Docker) provider and a restricted `local` provider (for explicitly safe/pre-isolated workloads).
  - Lift the single-platform restriction to support multi-platform projects. Keep `requires` and `from_result` references same-platform; shared folders are the only current cross-platform file-sharing mechanism and must record provenance.

### Gap 5: Userspace Virtualization, Project-Local Runtime Storage, and Shared User Caches
- **Current state**: `deploy/sandbox-defaults.yaml` and `apps/thot-alpine-poc/src/settings.rs` place KVM templates, baselines, and student overlays in `/var/lib/libvirt/images/thot-alpine-poc` and `/var/lib/libvirt/images/thot-kvm-debian`, requiring `libvirt-qemu` group membership. There is no `~/.cache/thot/` cache manager or cache cleanup command.
- **Target gap**:
  - Prefer user-scoped libvirt (`qemu:///session`) and rootless containers. Privileged escalation is outside the initial target; if a platform cannot work without it, document the gap and make a separate decision before implementation.
  - Store all project-specific VM definitions, writable qcow2 overlays, container storage, temporary files, and resource manifests inside `<project>/runs/<run-id>/runtime/`.
  - Store immutable base OS images, container images, downloaded package caches, and module caches in versioned/fingerprinted `~/.cache/thot/` directories keyed by artifact/version, source digest, platform/architecture, and relevant preparation inputs. Publish atomically, validate and lock entries, lease for active runs, avoid automatic eviction initially, and expose explicit inspect/cleanup commands (`thot cache ...`).

### Gap 6: Legacy Privileged Integrations and Deferred Privilege Decisions
- **Current state**: `apps/thot-virtualbox-agent` runs as a systemd socket-activated HTTP service talking SSH to a VirtualBox host; `crates/thot-engine/src/maintenance_vms.rs` retains local `VBoxManage` cleanup calls; no general narrow-scope helper exists for KVM/virtiofs operations.
- **Target gap**:
  - Document and constrain existing legacy VirtualBox/daemon privilege paths while they remain supported.
  - Keep current target components in user space or sandboxed environments; do not introduce host privilege escalation as part of this migration.
  - If a concrete host operation cannot run unprivileged, write a separate decision defining its authorization and narrow API before implementation.

### Gap 7: Unified Four-Level Assessment Model and Persistent Instructor Reviews
- **Current state**: Sandbox projects support checks (`decode: stdout`, JSONPath predicates, `review: instructor`) and `weighted_sum` rubrics, but `review: instructor` verdicts are not yet persisted (leaving automatic marks pending). Legacy VM activity projects support checks, rubrics, and evaluation items (`not_delivered_mark`, multipliers) without a dedicated `0..1` Mark abstraction or unified applicability rules.
- **Target gap**:
  - Implement persistent, revision-checked instructor review records (`crates/thot-engine/src/sandbox_repository.rs`) integrated into report projections and automatic grade calculations.
  - Unify sandbox and legacy assessment models around the 4-level hierarchy (**Checks** `0`/`1`, **Marks** `0..1`, **Rubrics**, **Grades** / RAs) with first-class applicability conditions so inapplicable criteria never silently convert to `0`.

### Gap 8: Independent Project Tools, Resume Recovery, and Resource Reconciliation
- **Current state**: `thot validate`, `thot config show`, `thot deliveries`, `thot assignments`, `thot sandbox report`, and daemon maintenance (`clean`, `prune`, `reset`) exist, but `thotd` startup only marks interrupted runs `interrupted` without resume-from-checkpoint, and `inspect`/`stats`/`archive` are partially coupled to daemon endpoints or missing for native sandbox runs.
- **Target gap**:
  - Provide complete engine-independent CLI commands (`validate`, `students`, `deliveries`, `inspect`, `reports`, `stats`, `archive`, `clean`) reading/writing project directories directly via shared Rust libraries.
  - Implement atomic incremental checkpointing, resume-from-consistent-state recovery, and conservative manifest-driven reconciliation for leftover VMs, containers, locks, and stale deliverables after crashes or interruptions.

### Gap 9: Central Concurrency Scheduling and Resource Controls
- **Current state**: `thot-kvm-alpine` evaluates students sequentially; `concurrency` (`1`–`64`) is only implemented in the legacy daemon runner. Virtiofs output limits are checked post-write rather than bounded in-run.
- **Target gap**: Add engine-level scheduling across students bounded by configurable CPU, RAM, disk, VM count, and parallelism limits with conservative workstation defaults.

### Gap 10: Web GUI, Native-Test Branch Integration, Reporting, and Qualification
- **Current state**: No Web GUI exists; PDF rendering has built-in font Unicode glyph limitations; `make lint` has 32 pre-existing Clippy warnings; features from the separate `native-test` branch remain partially integrated; live real-OVA multiboot, Google Drive transfer, virtiofs, and cancellation recovery still await host qualification.
- **Target gap**: Build a customizable Web GUI backed by an ephemeral local launcher; finish integrating remaining `native-test` branch changes; resolve PDF Unicode font coverage and Clippy lints; complete live host qualification.

---

## 3. Phased Migration Plan

Each phase preserves existing compatible project configurations (`configuration.thot.yaml` `thot.dev/v2`–`v4` and legacy `configuration.yaml`) through compatibility adapters until deprecated explicitly.

### Phase 1: Stabilize Current Capabilities and Complete Core Assessment & Qualification
1. **Persist instructor reviews**: Store revision-checked verdicts and external evidence links (`review: instructor`, including `tests: []`) in `sandbox_repository.rs` and compute final marks when reviews complete.
2. **Qualify multiboot & Drive workflows**: Complete real-host qualification for `kvm-debian` multiboot screening (`ova/inspect_disks`, Linux/Windows probes, `libvirt/boot_capture` OCR, Btrfs/NTFS/hivex), live Google Drive OAuth + transfer, and `kvm-alpine` regression.
3. **Code health**: Clear pre-existing Clippy warnings (`make lint`), complete remaining `native-test` branch integration, and address PDF Unicode font support.

### Phase 2: Decouple Providers, Project-Local Runtime Storage, and Shared Caches
1. **Wire `SandboxProvider` (`thot-runner`)**: Adapt `kvm-alpine` and `kvm-debian` to implement `SandboxProvider`, replacing direct calls to `thot_kvm_alpine::run_with_id` in `thot-cli` and `thotd`.
2. **Project-local runtime & `~/.cache/thot/`**: Move per-run VM definitions, overlays, temporary files, and unified resource manifests into `<project>/runs/<run-id>/runtime/`; relocate immutable base images, package caches, and module caches into versioned `~/.cache/thot/` with `thot cache` inspection/cleanup commands.
3. **Userspace-first execution**: Enable user-scoped libvirt paths and rootless containers. Do not add privilege escalation in the initial target; if a platform has a concrete unprivileged blocker, document and decide it separately before implementation.

### Phase 3: Standalone On-Demand Engine, Recovery, and Independent Tools
1. **Standalone engine executable & IPC**: Factor orchestration out of `thot-kvm-alpine` and `thotd` into an on-demand engine binary/process supporting stdio/Unix-socket/ephemeral-HTTP control, cooperative cancellation, and detached progress inspection—making `thotd` optional.
2. **Incremental recovery & manifest reconciliation**: Implement checkpoint resume for interrupted runs and conservative manifest-verified cleanup across VMs, containers, locks, and deliverables.
3. **Engine-independent tools & scheduling**: Ensure `validate`, `students`, `deliveries`, `inspect`, `reports`, `stats`, `archive`, and `clean` work directly on project directories without the engine. Keep one assessment process per professor account on a host initially; revisit within-assessment student scheduling limits after the concurrency policy is decided.

### Phase 4: Unified Project Layout, Test-Driven Deliverables, and Assessment Marks
1. **Hierarchical project layout**: Support `project.yaml`, `definition/`, `instances/<group>/`, `deliveries/`, and `runs/` alongside a compatibility loader for flat `configuration.thot.yaml` projects.
2. **Deliverable lifecycle as tests**: Model acquisition (host-brokered by default), optional transfer, and release/cleanup as ordered tests with deliverable-availability `requires`. Keep verified host copies per student until a configured release test or explicit run cleanup. Support preflight authorization for creating or reusing private credential-bearing templates.
3. **Unified 4-level assessment**: Introduce explicit `0..1` `Marks` with applicability conditions and unify sandbox and legacy evaluation engines (`Checks` → `Marks` → `Rubrics` → `Grades`).

### Phase 5: Additional Platforms and Web GUI
1. **New platforms**: Implement rootless `docker-container` and restricted `local` providers behind `SandboxProvider`, and enable multi-platform projects.
2. **Web GUI & on-demand VirtualBox**: Introduce the customizable Web GUI with an ephemeral local launcher (plus optional remote server backend) and adapt `thot-virtualbox-agent` to on-demand invocation.
