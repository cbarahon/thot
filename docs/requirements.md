# Thot Requirements

## 1. Purpose and Scope

Thot is a modular, project-centred automated assessment system designed primarily to run on a professor's workstation. It enables instructors to define reusable assessment activities, configure group-specific student rosters and deliverable assignments, execute tests inside isolated sandbox environments, collect neutral observations and evidence, evaluate results through checks, marks, rubrics, and grades, and generate student and instructor reports.

Thot is migrating from its current split execution model—a local KVM runner (`thot run`) plus a daemon/VirtualBox service (`thotd` and `thot-virtualbox-agent`)—toward a unified **on-demand execution architecture** in which the user-level `thot local agent` service starts only when work is needed and supervises short-lived assessment engine processes. Detached runs may survive logout and, when the professor enables systemd lingering, reboot. Thot never changes lingering.

## 2. Global Requirements

### 2.1. Data Formats and Serialization

- **Human-oriented files in YAML**: User-facing project configuration, student expedients, processed test outputs, and evidence manifests use YAML. Raw stdout/stderr are captured without validation or transformation into separate per-test result files, subject to configurable per-stream byte limits; exceeding a limit truncates the file and records truncation. Student expedient YAML has no file size cap. Optional filters may create processed views, while raw streams remain separate.
- **Human-readable rendering**: Content must be stored and displayed in clean, human-readable and human-editable form. For example, multiline test outputs (`stdout`, `stderr`) should be rendered as readable multiline text rather than raw strings containing escaped control characters such as `\n` or `\t`.
- **Minimal boilerplate**: User-facing files must stay concise and focused on essential domain information, avoiding unnecessary technical metadata, boilerplate, or duplicated fields.
- **Machine serialization in JSON**: Internal data exchange and serialization between system components (such as engine-to-agent protocols, native test module ABI messages, and HTTP API payloads) must use JSON.

### 2.2. Canonical Data Structure and Naming

- **Canonical, execution-state-independent layout**: A project's directory layout must follow a canonical structure that remains stable and independent of transient runtime or engine execution state.
- **Self-contained project folder**: All project data resides in a single portable directory organized into four clear concerns:
  1. **Long-term definition**: Reusable assessment configuration (tests, checks, marks, rubrics, grades, external scripts) shared across groups and academic years.
  2. **Course/group instance**: Group-specific student rosters, assignments, local originals and delivery source references.
  3. **Execution runs**: Immutable records of individual runs and their evaluation results.
  4. **Runtime artifacts**: Disposable execution environments, temporary files, and resource manifests.
- **Shallow directory hierarchy**: Submission trees may have arbitrary depth. For Thot-managed files, folder nesting must be kept as flat and direct as practical so users can locate configurations, deliverables, expedients, and evidence without navigating deep directory trees.
- **Informative, human-readable naming**: Identifiers, filenames, and folder names must be descriptive rather than opaque sequential numbers or cryptographic digests:
  - Name per-student expedients or student folders using the student's identifier (for example, `<student_id>.yaml` or `<student_id>/`).
  - Name time-specific execution folders using timestamps (for example, `run_<date>_<time>`).

### 2.3. User Interaction and Diagnostics

- **Multiple interfaces over a modular core**: The modular architecture must support multiple frontends (such as the CLI and a future Web GUI) without coupling core assessment logic to any specific UI.
- **Simple, unified entry point**: User interfaces must hide internal architectural complexity and expose independent underlying tools through a single, consistent interface (for example, a unified `thot` command providing access to validation, delivery, assignment, execution, reporting, and cleanup utilities).
- **Accessible help and examples**: Every user-facing command and tool must provide clear help text and practical usage examples tailored to non-technical users.
- **Actionable errors with log pointers**: User-facing error messages must explain what failed functionally and suggest concrete next steps, avoiding raw internal stack traces or low-level technical jargon. Detailed technical diagnostics belong in log files, and user-facing errors must always indicate the specific log path or inspection command to run for full details.

## 3. Functional Requirements

### 3.1. Project Authoring, Structure, and Independent Tooling

- **Authoritative file-based project**: The project directory is the single source of truth, inspectable with ordinary tools (text editors, image viewers, document readers). Internal indexes, caches, or temporary databases must never become an alternative authority.
- **Separation of definition, instance, deliveries, and runs**:
  - **Assessment definition**: The reusable definition specifies tests, delivery workflows, sandbox environments, checks, marks, rubrics and grades. It references submissions exclusively by logical delivery ID.
  - **Assessment instances**: Group-specific student rosters, assignments, and expected deliverable locators.
  - **Deliveries** reside under `instances/<group-id>/deliveries/`. Keep acquired working copies in run staging and record provenance and observations separately in run evidence.
  - **Assessment runs**: Historical records containing frozen definition and instance snapshots, deliverable identities/digests, student expedients, observations, evidence, grades, reports, and run-scoped runtime artifacts. Run context is for explanation/comparison; Thot does not promise rerun reproducibility. The professor owns run files and may edit them; manual edits during assessment are unsupported and may produce unpredictable results.
- **Independent project tools**: Project validation (`validate`), student and assignment management (`students`, `assignments`), delivery inspection (`deliveries`), run inspection (`inspect`), report generation (`reports`), statistical analysis (`stats`), and archiving/cleanup (`archive`, `clean`) must operate directly on project files without launching the assessment engine.
- **Pre-run validation**: Validate project structure, configuration syntax, roster/assignment consistency, test definitions, dependency graphs (rejecting cycles and forward references; `from_result` remains same-platform), parameter specifications/bindings, evaluation formulas, and host/platform readiness before execution—without requiring remote deliverables to be pre-downloaded.

### 3.2. Deliverable Lifecycle and Intake

- **Deliverable management as workflow operations**: Acquiring, validating, and releasing deliverables are modeled as tests within the dependency graph rather than as a separate permanent subsystem.
- **Supported acquisition sources**: specific tests will be available to support acquiring student submissions from diverse sources, including:
  - **Google Drive**: thot is an authenticated OAuth application allowing the professor grants read access to inspect and download files from a chosen Drive folder.
  - **Remote file transfers**: Retrieving submissions over `scp` or `ftp`.
  - **Web downloads**: Fetching deliverables via HTTP/HTTPS.
  - **Archive extraction**: Unpacking compressed submissions such as `.zip` archives.
  - **Local submissions** use instance-owned sources and source-relative file or directory paths of arbitrary depth. Identical filenames in different folders are valid. Follow [ADR 0015](decisions/0015-instance-deliveries.md).
- **Read-only protection for host `deliveries/`**: Files placed by the professor in the selected instance's `deliveries/` directory must be treated strictly as read-only by Thot so automated workflows never modify or accidentally delete original student submissions.
- **Acquisition placement and staging**: Acquisition workflow tests normally run in the sandbox, but delegate credentialed downloads to the host-side Thot local agent through the engine; bearer and refresh credentials stay in private host storage. The acquired file is placed in per-student host staging within the run. If the platform requires folder sharing, later sandbox tests receive a run-scoped share that is read-only from the guest. Otherwise, a transfer test stages it into the sandbox and verifies integrity. Staging and release must be run-scoped and must never modify or delete professor-managed originals in `deliveries/`.
- **Optional sandbox-side credential use**: A platform may explicitly enable transfer/use of credentials inside its guest, and specific acquisition tests may use them. This is a higher-trust option: guest-root access, a guest-kernel compromise, an unsafe agent/test interface, or guest network egress could expose credentials to guest code. Thot's agent being trusted code does not alone isolate its credentials from other guest code. Enabling this capability requires explicit professor authorization during preflight. The opt-in mode transfers the professor-acquired raw token into the guest; the token is retained in the private prepared template until explicit cache cleanup and inherited by every student clone. Guest compromise may expose it.
- **Preflight risk authorization**: Before assessment execution begins, the engine resolves and validates the run plan as early as possible and before the process can become unattended. It detects risky operations from test and platform catalog metadata, explains them to the professor, and requires explicit authorization or explicit launch-command pre-authorization. The currently identified operations are running the local platform and sandbox-side credential use/transfer. External tests do not require a warning merely for being external; professors are responsible for their safety. Preflight errors and missing authorization must be reported before assessment execution starts.
- **Discovery (`list`)** exposes locators, names, sizes and available metadata for manual or automatic assignment. Local browsing lists one directory at a time. Exact acquisition requires no recursive scan.
- **Availability state distinction**: Workflows must explicitly distinguish between *expected (not yet acquired)*, *available*, *missing student submission*, *acquisition failure* (network, authentication, or API fault), *invalid/corrupted deliverable*, and *released*.

### 3.3. On-Demand Execution, Sandboxing, and Platforms

- **On-demand engine lifecycle**: Frontends (`thot` CLI and future Web GUI) launch the assessment engine only for operations that require orchestration (such as `thot run`). The engine persists state incrementally, cleans up disposable environments, and exits when done.
- **Long-running supervision and detachability**: Launchers must supervise the engine process, forward progress, support cooperative cancellation, prevent orphaned child processes, and allow long-running runs to detach while remaining inspectable and resumable independently of the terminal or GUI session.
- **Platform independence**: Execute tests inside disposable, isolated sandbox environments (`kvm-alpine`, `kvm-debian`, planned `docker-container`, and restricted `local` execution) managed by platform providers and in-sandbox platform agents, keeping the core assessment model independent of virtualization internals.
- **Typed parameter binding and dependencies**: Support `thot.dev/v4` `$.student` JSONPath selectors, explicit `{literal: ...}` escapes, `requires` execution gates, and deferred `from_result` bindings (`on_missing: skip`) against earlier observations in the same platform/student run. `from_result` remains same-platform; shared folders are the only current cross-platform file-sharing mechanism, with provenance recorded for shared inputs.

### 3.4. Tests, Observations, and Error Classification

- **Tests as neutral fact-gatherers**: Tests are the core operational unit of Thot. Each test executes inside an isolated environment against a student's submission and collects factual observations (for example, reporting partition sizes, filesystem types, formats, or file presence inside a submitted OVA) without judging whether those values are right or wrong. Interpreting observations and assigning scores is strictly the responsibility of checks and marks.
- **Internal operation catalogs**: Maintain trusted, Thot-owned catalogs for tests, checks, marks, rubrics, and grading operations. Test entries identify compatible platforms, platform-specific binaries/builds, and risk-relevant operations by platform/configuration. Document catalog updates when adding internal tests.
- **Supported test types**:
  - **Native tests**: Built-in tests shipped with Thot, packaged with typed parameter/output contracts and verified by SHA-256 checksums in `catalogue.json`.
  - **External (`extern`) tests**: Instructor-authored programs or scripts written in any language (such as Python, shell, or compiled binaries) and executed as standalone executables conforming to Thot's test CLI contract.
- **Execution contract and artifact capture**: Tests typically accept a deliverable path or bound parameters and emit structured YAML observations to `stdout`. Regardless of implementation language, Thot captures `stdout`, `stderr`, `exit_code`, and any generated output files/artifacts, preserving them in the run's student expedient.
- **Three-way error and timeout distinction**:
  - **Platform (infrastructure) errors**: Conditions that prevent reliable test execution—such as exhausted sandbox memory/disk, unavailable network during preparation, missing guest dependencies, or hypervisor/agent failures. Platform errors invalidate affected test results and must be flagged for the professor to resolve before trusting marks.
  - **Test errors**: Errors occurring during normal test execution against student work—such as a missing expected file inside a submission, malformed input, or a non-zero exit code. Test errors do *not* invalidate the run; they are recorded as normal observations for checks and marks to evaluate.
  - **Timeouts**: Configured time limits that prevent hung or runaway processes from stalling an assessment. A timeout may indicate an infrastructure bottleneck or student code that fails to finish in time; Thot records timeouts explicitly so checks, marks, or instructor review can classify them appropriately.

### 3.5. Assessment, Reporting, and Archival

- **Observation vs. evaluation separation**: Checks, marks, rubrics, and grades operate exclusively on previously collected observations and never execute tests themselves.
- **Output processing**: Apply the current `filter_jsonpath` then `filter_grep` behavior to all test operations, applying `filter_grep` to text and `filter_jsonpath` to structured output, supporting current string/list/labeled-map configuration and YAML processed views while preserving original bounded streams.
- **Four-level assessment hierarchy**:
  1. **Checks (`0` or `1`)**: Boolean predicates (`decode: stdout`, JSONPath, regex, `review: instructor`, aggregates, CSV import) with applicability conditions.
  2. **Marks (`0..1`)**: Partial numerical evaluations and formulas with applicability conditions.
  3. **Rubrics**: Concept/criterion aggregations (`weighted_sum`, `avg`, `max`, `min`, `median`, `p1`–`p99`, `sum`, `weighted_avg`, `import/csv`) with configurable scaling.
  4. **Grades**: Higher-level aggregations across rubrics (a single final grade or multiple learning outcomes / *Resultados de Aprendizaje*), plus configurable `not_delivered_mark` policies.
- **Multi-format reporting and projections**: Produce terminal tables, JSON, YAML, CSV, HTML, and PDFs (student progress reports, professor matrices, Moodle CSV), supporting current `instructor`, redacted `student`, and `export` projections and the current signed full-evidence instructor ZIP archive format.

## 4. Quality Requirements

### 4.1. Resource Efficiency and Workstation Suitability

- **Conservative defaults**: Minimize CPU, RAM, disk, and background processes so Thot runs comfortably on a professor's workstation; generic platform disk defaults cover platform needs only and never add student delivery limits. Projects explicitly budget space for import/transform workflows; sandbox networking is enabled by default, with any configured bandwidth/resource limits honored.
- **Lazy allocation and prompt disposal**: Provision VMs/containers only when required by eligible tests, destroy disposable sandboxes immediately after collecting observations, and bound resources conservatively. Only one assessment process is supported per professor account on a host; a second launch must identify the active assessment and explain how to inspect, cancel, or wait.
- **Project-local artifacts vs. shared caches**: Store project-specific VM definitions, writable disks, container storage, temporary files, and resource manifests inside the owning project (`runs/<run-id>/runtime/`). Store reusable immutable assets in a fingerprinted user-owned cache (`~/.cache/thot/`), keyed by artifact/version, source digest, platform/architecture, and relevant preparation/dependency configuration. Build then publish atomically, validate before reuse, lock per key, quarantine/rebuild corrupt entries, and lease entries for active runs. Do not automatically evict initially; explicit cleanup removes only unreferenced entries after stale leases are reconciled.

### 4.2. Userspace-First Operation and Security Isolation

- **Unprivileged userspace operation**: Run the CLI, GUI backend, engine, independent tools, and providers under the professor's ordinary user account whenever possible (user-scoped libvirt, rootless Podman/Docker).
- **No privileged escalation in the initial target**: Run components as the professor or inside sandboxes; do not run the engine as root or broaden access to hypervisor/container sockets. If privileged operations become necessary, define them in a separate reviewed decision.
- **Credential and network isolation**: Keep external delivery credentials (such as Google Drive OAuth tokens) in private host-side storage (`0600`) outside projects and results by default. Sandbox-side credential use is allowed only through an explicitly configured platform capability and professor authorization at preflight. Enable networking in sandbox platforms by default. OVA import tests interpret the OVA network manifest using the standard import policy in [Architecture questions](architecture-questions.md); unsupported configurations fall back with a warning and recorded deviation, but unmapped labels use the configured permitted default or remain disconnected. Professors may restrict network access for a project or phase, with the restriction visible in the resolved run plan. Expose inputs read-only, verify SHA-256 transfer digests, bound stream/artifact sizes, and keep `thotd`/`thot-virtualbox-agent` endpoints behind a trusted local or administrative boundary.
- **Risk preflight and authorization**: The engine validates the resolved plan before assessment work begins and before a run may become unattended. Test and platform catalogs declare risk-relevant capabilities; the engine detects their use, explains the operation, and requires professor authorization or explicit launch-command pre-authorization. At minimum, local-platform execution and sandbox-side credential use/transfer require authorization. Authorization is per run, bound to its frozen plan, and recorded with the run. The resolved plan is assumed not to change during execution; manual edits can make results unpredictable.
- **Clean host invariant**: Clean up disposable environments after each run and verify manifest ownership before deletion. Acquired host copies remain until a configured release test or explicit run cleanup removes them.

### 4.3. Reliability, Failure Distinction, and Historical Integrity

- **Strict separation of errors**: Never conflate failed student assertions, missing student submissions (e.g., `not_delivered`, `import_ova` exit code `2`), inapplicable criteria, and platform/acquisition errors (`infrastructure_failure`, `infrastructure_pending`, `ModuleError::Infrastructure`). Missing submissions and infrastructure faults must never silently convert into zero grades.
- **Evaluation defaults**: Do not round by default; each mark, rubric, or grade module documents any rounding it performs. Missing-submission policy is project-specific and expressed through tests/prerequisites/evaluation. A check, mark, or grade that depends on an infrastructure-failed test remains `null`/pending, while run status reports the infrastructure error. Modules document their own formula and applicability semantics.
- **Incremental atomic persistence and recovery**: Persist progress atomically, record resource manifests, and support user-service supervision, reattachment, and reboot recovery. Reconcile resources before resuming; repeat interrupted tests from their beginning at a safe boundary. Thot internal test authors must implement idempotent operations; professors are responsible for idempotent external tests.
- **Run immutability and traceability**: Completed runs must retain frozen definition/instance snapshots, deliverable identities/digests, module versions, observations, and grades independently of later project edits. Permitted post-run review updates must be explicitly recorded rather than silently overwriting historical evidence.

## 5. Constraints and Known Boundaries

### 5.1. Host and Platform Constraints

- **KVM host dependencies**: Requires an x86-64 Linux host with `/dev/kvm`, hardware virtualization, `libvirt`, QEMU, OVMF, `libguestfs-tools`, and `cloud-image-utils` (nested KVM is required for OVA/VM-in-VM screening).
- **Alpine vs. Debian tooling**: Stable Alpine lacks `virt-filesystems` and `virt-inspector`, making `kvm-debian` (`debian-libvirt`) the required provider for libguestfs OVA/multiboot screening; `kvm-alpine` persists `no-kvmapf` in its guest kernel to prevent nested-KVM vCPU stalls, whereas `kvm-debian` does not.
- **VirtualBox legacy constraints**: Requires SSH access to a host running an exact pinned VirtualBox version with a dedicated `VBOX_USER_HOME` and `concurrency: 1` when sharing loopback forwarded ports; `extern/*` tests on the legacy daemon path execute un-sandboxed as `thotd`.

### 5.2. Delivery, Archive, and Runtime Constraints

- **Size and count defaults**: Delivery intake defaults to `128 MiB` and `10,000` files (raising up to `64 GiB` and `100,000` files), rejecting symlinks. Legacy `.thot` archive extraction defaults to `100 MiB` compressed, `500 MiB` expanded, and `2,000` entries.
- **Google Drive OAuth constraints**: Uses installed-app OAuth with `drive.readonly` (broad read access across all files visible to the consenting account), localhost loopback callback (requiring an SSH tunnel or manual token transfer on headless hosts), and 7-day refresh-token expiry in External Testing mode. Nested folders, native Google Docs/Sheets/Slides, shortcuts, retry/backoff, resumable downloads, and device-code flow are not yet supported.
- **Sprint 4 Drive intake**: The v1 CLI and engine now have direct-child paginated listing, opaque-ID assignment checks, bounded temporary downloads, SHA-256 receipts, and no-overwrite publication. OAuth client credentials come from `THOT_GDRIVE_CLIENT_ID` and `THOT_GDRIVE_CLIENT_SECRET`; the refresh-token cache is private under the user's Thot config directory. Mocked pagination, live OAuth, interrupted large transfer, and real OVA acquisition remain open qualification gates.
- **Sprint 4 input sharing and release**: The KVM provider now provisions a private per-student virtiofs export, publishes only the verified staging inode, requests a read-only guest mount, and checks its digest acknowledgment. The final workflow release closes/detaches the guest before unlinking just that staged copy and records release intent/results. Debian guest write-denial, sibling isolation, real large-file publication, and crash recovery during detach/release remain unqualified. Sharing remains disabled unless the system operator enables `host.allow_sharing` and the selected provider supports it.
- **Sprint 5 native ABI increment**: The guest agent accepts generic native operation IDs and ABI v1/v2 requests with typed JSON parameters; Bash remains the only operation using the separate raw-stream capture path. Engine-side multi-package offer/dispatch and deferred `from_result` binding resolution are not implemented, so OVA native probes remain blocked. See the [case 2 Sprint 5 record](on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md#case-2-history).
- **Sprint 6 native modules**: Build targets now contain the legacy-derived libvirt OVA importer and read-only disk inventory/Linux/Windows probes; inventory stdout is JSON and imported disk ownership records retain order and IDs. They are not active catalog entries or shipped modules, and cannot be reached from the on-demand engine until Sprint 5 dispatch/binding work lands. Guest import, network policy, cleanup recovery, and before/after base-disk verification remain unqualified. See the [case 2 Sprint 6 record](on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md#case-2-history).
- **Sprint 7 capture increment**: The native libvirt module implements independent cold-start captures, bounded diagnostic frames, OCR/menu facts, and output-manifest declarations. The engine still ignores output manifests, so frame files are not committed artifacts; native dispatch and JSONPath/review evaluation are also pending. No boot-capture guest trial is claimed. See the [case 2 Sprint 7 record](on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md#case-2-history).
- **Sprint 8 recovery increment**: Frozen-plan recovery now identifies when a committed OVA import must be replayed to reconstruct the guest workspace for unfinished dependent nodes. It retains committed observations and uses only retained digest-verified input; it does not yet verify reconstructed disk identity, exercise crash points across import/capture/artifact/release, or recover guest-local resources after host reboot. O15 remains partial. The OVA binaries are still absent from the release allowlist and catalog; O16 qualification remains open. See the [case 2 Sprint 8 record](on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md#case-2-history).
- **Experimental virtiofs**: Disabled by default; requires `virtiofsd` and shared `memfd` memory, and checks guest output sizes post-write (`64 MiB` / `1,024` inodes default; up to `2 GiB` / `100,000` inodes), requiring OS filesystem quotas for strict in-run disk bounds.
- **Configuration overrides**: The numeric limits above are default values that can be overridden per project in configuration, subject to hard platform safety caps where enforced.

### 5.3. Current Implementation and Qualification Status

- **OVA screening migration Sprint 2**: Core configuration now admits the Debian profile shape, explicit provider allowlists, read-only sharing permission, bounded preparation scripts, and provider-specific operation implementations. Planning resolves and freezes scripts and selected implementations; lifecycle dispatch uses the provider registry and fails closed for unqualified providers. These changes do not qualify a Debian guest lifecycle. See the [Sprint 2 record](on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md#case-2-history) for code checks and remaining runtime gates.

- **Architectural migration gaps**: Migration to the full on-demand architecture (YAML-first rendered outputs, instance-owned local originals, acquisition/release modeled as tests, `SandboxProvider` registration, project-local runtime storage, `~/.cache/thot/` caches, user-space execution, `0..1` Marks, and Web GUI) is in progress; see the [Migration Plan](on-demand-architecture-migration/migration-plan.md) for the first use case.
- **Single-platform validation**: Current local validation enforces one `sandbox_platforms` entry per project and rejects cross-platform `requires`/`from_result`; target cross-platform files may be shared through explicitly configured folders, but result bindings remain same-platform.
- **Qualification boundaries**:
  - Release 0.1.58 qualified `kvm-alpine` OVA lifecycle (`import_ova`, `start_vm`, `stop_vm`, `destroy_vm`) on two students with an `8.49 GB` local OVA on Debian 13 (host free memory fell below `2 GiB`; guest OS boot was unverified; Drive tokens had expired).
  - Debian Sprint 2/3/4/6 checks qualified cloud-init preparation, nested BIOS libvirt smoke, synthetic VDI/ext4 `ova/inspect_disks` (`10/10`), and synthetic OCR smoke. Full end-to-end multiboot qualification (real dual/triple-boot OVA, live Google Drive transfer, Btrfs/NTFS/registry inspection, virtiofs, cancellation/recovery, and `kvm-alpine` full regression) remains pending.
  - `review: instructor` checks currently remain pending in automatic marks until persistent review record storage is implemented.
  - PDF reports have built-in font Unicode glyph coverage limits, and `make lint` retains pre-existing Clippy warnings in legacy workspace code.
