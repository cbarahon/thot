# Thot Requirements

## 1. Purpose and Scope

Thot is a modular, project-centred automated assessment system designed primarily to run on a professor's workstation. It enables instructors to define reusable assessment activities, configure group-specific student rosters and deliverable assignments, execute tests inside isolated sandbox environments, collect neutral observations and evidence, evaluate results through checks, marks, rubrics, and grades, and generate student and instructor reports.

This page says what Thot must do. Requirements that are not met yet are marked **planned for `v1.0.0`**; the [sprint plan](v1.0.0-sprint-plan.md) says when. Known limits are in [section 5](#5-constraints-and-known-limits). Features that are not planned are in [future ideas](future-ideas.md).

## 2. Global Requirements

### 2.1. Data Formats and Serialization

- **Human-oriented files in YAML**: User-facing project configuration, student expedients, processed test outputs, and evidence manifests use YAML. A student expedient summary is named `<student_id>.yaml` when that identifier is a safe filename component; internal runtime and evidence directories may use an encoded identifier. Evaluation `result` fields in the summary contain only numbers (checks are `0` or `1`); status, reasons, and evidence references remain in the runtime files of the student. Raw stdout/stderr are captured without validation or transformation into separate per-test result files, subject to configurable per-stream byte limits; exceeding a limit truncates the file and records truncation. Student expedient YAML has no file size cap. It refers to the output files by their path, relative to the run folder, and never contains the output itself. Optional filters may create processed views in their own files, while raw streams remain separate.
- **Human-readable rendering**: Content must be stored and displayed in clean, human-readable and human-editable form. For example, test outputs (`stdout`, `stderr`) are saved as ordinary text files that any editor opens, not as strings with escaped control characters such as `\n` or `\t` inside a YAML file.
- **Minimal boilerplate**: User-facing files must stay concise and focused on essential domain information, avoiding unnecessary technical metadata, boilerplate, or duplicated fields.
- **Machine serialization in JSON**: Internal data exchange and serialization between system components (such as engine-to-agent protocols, guest agent messages, and HTTP API payloads) must use JSON.

### 2.2. Canonical Data Structure and Naming

- **Canonical, execution-state-independent layout**: A project's directory layout must follow a canonical structure that remains stable and independent of transient runtime or engine execution state.
- **Self-contained project folder**: All project data resides in a single portable directory organized into four clear concerns:
  1. **Long-term definition**: Reusable assessment configuration (tests, checks, marks, rubrics, grades, external scripts) shared across groups and academic years.
  2. **Assessment instance**: Instance-specific student rosters, assignments, local originals and delivery source references.
  3. **Execution runs**: Immutable records of individual runs and their evaluation results.
  4. **Runtime artifacts**: Disposable execution environments, temporary files, and resource manifests.
- **Shallow directory hierarchy**: Submission trees may have arbitrary depth. For Thot-managed files, folder nesting must be kept as flat and direct as practical so users can locate configurations, deliverables, expedients, and evidence without navigating deep directory trees.
- **Informative, human-readable naming**: Identifiers, filenames, and folder names must be descriptive rather than opaque sequential numbers or cryptographic digests:
  - Name per-student expedients or student folders using the student's identifier (for example, `<student_id>.yaml` or `<student_id>/`).
  - Name time-specific execution folders using timestamps (for example, `run_<date>_<time>`).

### 2.3. User Interaction and Diagnostics

- **Multiple interfaces over a modular core**: The modular architecture must support multiple frontends (the CLI and the web interface planned for `v1.0.0`) without coupling core assessment logic to any specific UI.
- **Simple, unified entry point**: User interfaces must hide internal architectural complexity and expose independent underlying tools through a single, consistent interface (for example, a unified `thot` command providing access to validation, delivery, assignment, execution, reporting, and cleanup utilities).
- **Accessible help and examples**: Every user-facing command and tool must provide clear help text and practical usage examples tailored to non-technical users.
- **Actionable errors with log pointers**: User-facing error messages must explain what failed functionally and suggest concrete next steps, avoiding raw internal stack traces or low-level technical jargon. Detailed technical diagnostics belong in log files, and user-facing errors must always indicate the specific log path or inspection command to run for full details.
- **Infer, don't ask**: Do not require or ask the user information that can be inferred from the context or can have reasonable default values. This information should be informed as optional configurable parameters or implemented as optional parameters, never required parameters.
- **Keep authored records concise**: Student expedients and configuration files contain only information an instructor must author or inspect. Runtime progress, repeated attempt history, provenance, and detailed artifact metadata belong in engine-owned files.
- **Infer command context.** Find the enclosing project and select the explicit `--instance`, enclosing instance or sole candidate, including CSV-only directories. Report ambiguities with choices. Accept `--group` as another name of `--instance`, and instances written by hand.
- **Treat tests as observations**: A test records execution outcome, an OS-style exit code, captured output, diagnosis, and artifact paths. Evaluation belongs to checks, marks, rubrics, and grades. `exit_code` is null only when infrastructure prevented execution; in that case diagnosis explains the infrastructure failure.
- **Keep expedient evidence readable**: Persist only the latest attempt summary in the student expedient and keep the complete ordered attempt history in `<student-id>/<test-id>/test-id.log`. Store raw stdout and stderr in files, and any configured filtered output in another file; the expedient contains only their paths. Artifacts are relative path strings with extensions where known and are placed at the test directory root where practical.
- **Preserve authoring order**: Tests, checks, marks, rubrics, and grades appear in the same order as their project definitions. Each may provide an optional `name` and `description`, which are copied to the student expedient. Evaluation records identify the operation, result, and plain list of test IDs used.
- **Prepare instances automatically.** [ADR 0017](decisions/0017-automated-instance-preparation.md) requires one preparation workflow for roster-only, local, Drive and mixed inputs. Preserve every non-identity CSV header verbatim as a student property, including unused columns. Never require property declarations. Support JSONPath in test and evaluation data parameters against the same frozen student. Missing values affect dependent work only.
- **Keep matching reviewable.** Skip inventory when no deliveries are declared. Retain every inventoried file, leave unsafe matches unassigned and list missing roles. Preserve corrections, preview changes, detect manual edits and back up changed instances before atomic publication. Validation remains read-only. Preparation must never invoke student tests or approve a run.

## 3. Functional Requirements

### 3.1. Project Authoring, Structure, and Independent Tooling

- **Authoritative file-based project**: The project directory is the single source of truth, inspectable with ordinary tools (text editors, image viewers, document readers). Internal indexes, caches, or temporary databases must never become an alternative authority.
- **Separation of definition, instance, deliveries, and runs**:
  - **Assessment definition**: The reusable definition specifies tests, delivery workflows, sandbox environments, checks, marks, rubrics and grades. It references submissions exclusively by logical delivery ID.
  - **Assessment instances**: Student rosters with per-student properties, assignments, and expected deliverable locators.
  - **Deliveries** reside under `instances/<instance-id>/deliveries/`. Keep acquired working copies in run staging and record provenance and observations separately in run evidence.
  - **Assessment runs**: Historical records containing frozen definition and instance snapshots, deliverable identities/digests, student expedients, observations, evidence, grades, reports, and run-scoped runtime artifacts. Run context is for explanation/comparison; Thot does not promise rerun reproducibility. The professor owns run files and may edit them; manual edits during assessment are unsupported and may produce unpredictable results.
- **Independent project tools**: Project validation (`thot validate`), student and assignment management (`thot instance`), delivery inspection (`thot deliveries`), run inspection (`thot status`), reports and statistics (`thot report`), regrading (`thot run checks`) and cleanup (`thot cleanup`) must operate directly on project files without executing any test.
- **Pre-run validation**: Validate project structure, configuration syntax, roster/assignment consistency, test definitions, dependency graphs (rejecting cycles and forward references; `from_result` remains same-platform), parameter specifications/bindings, evaluation formulas, and host/platform readiness before execution—without requiring remote deliverables to be pre-downloaded.

### 3.2. Deliverable Lifecycle and Intake

- **Deliverable management as workflow operations**: Acquiring, validating, and releasing deliverables are modeled as tests within the dependency graph rather than as a separate permanent subsystem.
- **Supported sources**:
  - **Google Drive**: the professor authorizes read access, and Thot lists and downloads the files of a chosen folder.
  - **Local submissions** use instance-owned sources and source-relative file or directory paths of arbitrary depth. Identical filenames in different folders are valid. Follow [ADR 0015](decisions/0015-instance-deliveries.md).
- **Read-only protection for host `deliveries/`**: Files placed by the professor in the selected instance's `deliveries/` directory must be treated strictly as read-only by Thot so automated workflows never modify or accidentally delete original student submissions.
- **Acquisition placement and staging**: Acquisition workflow tests normally run in the sandbox, but delegate credentialed downloads to the host-side Thot local agent through the engine; bearer and refresh credentials stay in private host storage. The acquired file is placed in per-student host staging within the run. If the platform requires folder sharing, later sandbox tests receive a run-scoped share that is read-only from the guest. Otherwise, a transfer test stages it into the sandbox and verifies integrity. Staging and release must be run-scoped and must never modify or delete professor-managed originals in `deliveries/`.
- **Preflight risk authorization**: Before assessment execution begins, the engine resolves and validates the run plan as early as possible and before the process can become unattended. It detects risky operations from test and platform catalog metadata, explains them to the professor, and requires explicit authorization. The operations that need approval are Internet access for student programs, private networks and SSH credentials ([ADR 0013](decisions/0013-acquisition-boundary-and-risk-authorization.md)). The local platform, planned for `v1.0.0`, shows a warning on each use instead. Interactive `thot run` must explain all pending risks and accept approval or refusal in the launching terminal. Keep `thot authorize` available for separate decisions. Redirected input must never grant authorization. External tests do not require a warning merely for being external; professors are responsible for their safety. Preflight errors and missing authorization must be reported before assessment execution starts.
- **Discovery (`list`)** exposes locators, names, sizes and available metadata for manual or automatic assignment. Local browsing lists one directory at a time. Exact acquisition requires no recursive scan.
- **Availability state distinction**: Workflows must explicitly distinguish between *expected (not yet acquired)*, *available*, *missing student submission*, *acquisition failure* (network, authentication, or API fault), *invalid/corrupted deliverable*, and *released*.

### 3.3. On-Demand Execution, Sandboxing, and Platforms

- **On-demand engine lifecycle**: Frontends (the `thot` command and the planned web interface) launch the assessment engine only for operations that require orchestration (such as `thot run`). The engine persists state incrementally, cleans up disposable environments, and exits when done.
- **Long-running supervision and detachability**: Launchers must supervise the engine process, forward progress, support cooperative cancellation, prevent orphaned child processes, and allow long-running runs to detach while remaining inspectable and resumable independently of the terminal or GUI session.
- **Platform independence**: Execute tests inside disposable, isolated sandbox environments (`kvm-alpine` and `kvm-debian`; `container` and `kvm-custom` are planned for `v1.0.0`), or directly on the computer (`local`) when the tests do not run student programs, managed by platform providers and in-sandbox platform agents, keeping the core assessment model independent of virtualization internals.
- **Typed parameter binding and dependencies**: Support `$.student` JSONPath selectors, explicit `{literal: ...}` escapes, `requires` execution gates, and deferred `from_result` bindings against earlier observations in the same platform/student run. A test runs without a value that was not found; `requires` is the only way to make it depend on an earlier success. An assessment uses exactly one platform.

### 3.4. Tests, Observations, and Error Classification

- **Tests as neutral fact-gatherers**: Tests are the core operational unit of Thot. Each test executes inside an isolated environment against a student's submission and collects factual observations (for example, reporting partition sizes, filesystem types, formats, or file presence inside a submitted OVA) without judging whether those values are right or wrong. Interpreting observations and assigning scores is strictly the responsibility of checks and marks.
- **Internal operation catalogs**: Maintain trusted, Thot-owned catalogs for tests, checks, marks, rubrics, and grading operations. Test entries identify compatible platforms, platform-specific binaries/builds, and risk-relevant operations by platform/configuration. Document catalog updates when adding internal tests.
- **Supported test types**:
  - **Native tests**: Built-in tests shipped with Thot, packaged with typed parameter/output contracts and verified by SHA-256 checksums in `catalogue.json`.
  - **External (`extern`) tests**: Instructor-authored programs or scripts written in any language (such as Python, shell, or compiled binaries) and executed as standalone executables conforming to Thot's test CLI contract.
- **Standalone test CLI**: Internal and external programs must run independently with [declared short flags and named CLI arguments](reference/tests-reference.md#standalone-cli-contract). No Thot context is required. Stdin defaults to EOF. The agent must enforce process and output limits, preserve separate streams, validate artifacts and distinguish supervised failures from process exits. Internal programs must follow the [assigned exit codes](reference/tests-reference.md#exit-codes). The engine applies the same meaning to external programs: 101–119 report an infrastructure problem and any other code is a result. Reports must identify probable infrastructure errors without interpreting a submitted program’s status as an infrastructure signal.
- **Execution contract and artifact capture**: Tests typically accept a deliverable path or bound parameters and emit structured YAML observations to `stdout`. Regardless of implementation language, Thot captures `stdout`, `stderr`, `exit_code`, and any generated output files/artifacts, preserving them in the run's student expedient.
- **Three-way error and timeout distinction**:
  - **Platform (infrastructure) errors**: Conditions that prevent reliable test execution—such as exhausted sandbox memory/disk, unavailable network during preparation, missing guest dependencies, or hypervisor/agent failures. Platform errors invalidate affected test results and must be flagged for the professor to resolve before trusting marks.
  - **Test errors**: Errors occurring during normal test execution against student work—such as a missing expected file inside a submission, malformed input, or a non-zero exit code. Test errors do *not* invalidate the run; they are recorded as normal observations for checks and marks to evaluate.
  - **Timeouts**: Configured time limits that prevent hung or runaway processes from stalling an assessment. A test that reaches its own limit has a result: checks judge the output saved until then. A limit reached while starting a VM, transferring or downloading is a platform error and leaves results pending.

### 3.5. Assessment, Reporting, and Archival

- **Observation vs. evaluation separation**: Checks, marks, rubrics, and grades operate exclusively on previously collected observations and never execute tests themselves.
- **Output processing**: The student file shows the output of each test as text, up to 1 KiB by default (`stdout_max_bytes`, `stderr_max_bytes`). A test can declare `stdout_grep`, `stdout_jsonpath`, `stderr_grep` or `stderr_jsonpath` to show only the relevant part. The complete output is always kept in its own file.
- **Four-level assessment hierarchy**:
  1. **Checks (`0` or `1`)**: exit code, text pattern, JSON value, time limit, cut output, or the professor's opinion (`review`).
  2. **Marks (`0..1`)**: a formula with values from tests and student properties.
  3. **Rubrics**: checks and marks combined with `weighted_avg`, `weighted_sum` or `min`.
  4. **Grades**: weighted average of rubrics. There can be more than one. A missing submission leaves the grade pending.
- **Reporting**: CLI report commands produce terminal, JSON, YAML and CSV matrices/statistics, student and instructor PDFs, and Moodle CSV.

## 4. Quality Requirements

### 4.1. Resource Efficiency and Workstation Suitability

- **Conservative defaults**: Minimize CPU, RAM, disk, and background processes so Thot runs comfortably on a professor's workstation; generic platform disk defaults cover platform needs only and never add student delivery limits. Projects explicitly budget space for import/transform workflows; a VM has no network unless the assessment asks for it.
- **Lazy allocation and prompt disposal**: Provision VMs/containers only when required by eligible tests, destroy disposable sandboxes immediately after collecting observations, and bound resources conservatively. Only one assessment process is supported per professor account on a host; a second launch must identify the active assessment and explain how to inspect, cancel, or wait.
- **Project-local artifacts vs. shared caches**: Store project-specific VM definitions, writable disks, container storage, temporary files, and resource manifests inside the owning project (`runs/<run-id>/runtime/`). Store reusable immutable assets in a fingerprinted user-owned cache (`~/.cache/thot/`), keyed by artifact/version, source digest, platform/architecture, and relevant preparation/dependency configuration. Build then publish atomically, validate before reuse, lock per key, quarantine/rebuild corrupt entries, and lease entries for active runs. Do not automatically evict initially; explicit cleanup removes only unreferenced entries after stale leases are reconciled.

### 4.2. Userspace-First Operation and Security Isolation

- **Unprivileged operation**: Run every program under the professor's ordinary user account, with user-scoped libvirt and, when they exist, rootless containers.
- **No privileged escalation**: Run components as the professor or inside sandboxes; do not run the engine as root or broaden access to hypervisor/container sockets. If privileged operations become necessary, define them in a separate reviewed decision.
- **Credential and network isolation**: Keep Google Drive tokens in private storage of the professor's account (`0600`), outside projects, results and VMs. Allow Internet access from the VMs only with `platform.network.student_tests: internet`, the permission of the host and the approval of each run. The network of a VM imported from an OVA follows the rules of [`libvirt/import_ova`](reference/tests/libvirt-import_ova.md). Expose inputs read-only, verify SHA-256 digests of transfers, and limit the size of output and files.
- **Risk preflight and authorization**: The engine validates the resolved plan before assessment work begins and before a run may become unattended. Test and platform catalogs declare risk-relevant capabilities; the engine detects their use, explains the operation, and requires the professor's approval. Approval is per run, bound to its frozen plan, and recorded with the run. The resolved plan is assumed not to change during execution; manual edits can make results unpredictable.
- **Clean host invariant**: Clean up disposable environments after each run and verify manifest ownership before deletion. Acquired host copies remain until a configured release test or explicit run cleanup removes them.

### 4.3. Reliability, Failure Distinction, and Historical Integrity

- **Strict separation of errors**: Never conflate failed student assertions, missing student submissions and platform or acquisition errors. Missing submissions and infrastructure faults must never silently convert into zero grades.
- **Evaluation defaults**: Do not round by default; each mark, rubric, or grade module documents any rounding it performs. A result that needs a missing submission is pending. A check, mark, or grade that depends on an infrastructure-failed test remains `null`/pending, while run status reports the infrastructure error.
- **Incremental atomic persistence and recovery**: Persist progress atomically, record resource manifests, and support user-service supervision, reattachment, and reboot recovery. Reconcile resources before resuming; repeat interrupted tests from their beginning at a safe boundary. Thot internal test authors must implement idempotent operations; professors are responsible for idempotent external tests.
- **Run immutability and traceability**: Completed runs must retain frozen definition/instance snapshots, deliverable identities/digests, module versions, observations, and grades independently of later project edits. Permitted post-run review updates must be explicitly recorded rather than silently overwriting historical evidence.

## 5. Constraints and known limits

### 5.1. Computer

- **Linux on x86-64** with systemd, KVM and VSOCK (`/dev/kvm` and `/dev/vhost-vsock`), and the programs listed in [installation](../deploy/ON_DEMAND.md#requirements). OVA tests also need nested virtualization.
- **Local disk.** Projects on network folders or removable disks can be read but not run.
- **Debian for OVA files.** Alpine does not include the tools that inspect disks (`virt-filesystems`, `virt-inspector`), so these tests need `kvm-debian`.
- **BIOS only** for the VMs of Thot. A VM imported from an OVA can use UEFI.
- **Alpine** does not support preparation scripts or shared folders (`input_mode: share`).

### 5.2. Submissions

- **Size.** By default, 128 MiB and 10,000 files for each submission. They can be raised to 64 GiB and 100,000 files. Symbolic links are refused.
- **Folders** as submissions work only from a local source.
- **Google Drive.** Only ordinary files directly inside the chosen folder: no subfolders, Google Docs, shortcuts or shared drives. The permission covers every file that the account can read. While the Google client is in *Testing* mode, access expires after 7 days. Without a browser on the computer, an SSH tunnel is needed.

### 5.3. What has been tested

| Feature | Evidence | Missing for `v1.0.0` |
| --- | --- | --- |
| `kvm-alpine` and `bash/run` | Complete runs on a Debian 13 computer, with interruptions, cancellation, a full disk and `thot run retry` | Repeat on the final version |
| `kvm-debian` and OVA tests | Complete runs with test VMs and one real OVA | Recovery and isolation |
| HTTP and REST tests | Simulated services | Real services |
| Google Drive | Simulated server | Expired access, interrupted downloads, large files |
| `local` | Complete runs on a Debian 13 computer, with interruptions, cancellation and package installation | Repeat on the final version, and on another Debian derivative |
| VirtualBox, `container`, `kvm-custom`, web interface | Not built | Build and test |

The [sprint plan](v1.0.0-sprint-plan.md#sprint-17-qualification-and-release) describes the final tests. PDF reports use built-in fonts, so some characters of non-Latin alphabets are not shown.
