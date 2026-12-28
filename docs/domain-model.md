# Thot Domain Model

This document defines the target concepts Thot works with and their relationships. Requirements and architecture are authoritative for system behavior; this page focuses on domain vocabulary and invariants.

## 1. Project Data Model

Thot is **project-centred and file-based**. A **Project** is a self-contained directory containing the complete specification, assessment instances, active deliveries, and historical runs. The data model separates four elements so assessments can be reused across cohorts and years while Thot treats completed run records as historical records. The professor owns these files and can edit them manually; edits during execution are unsupported and may produce unpredictable results.

```mermaid
erDiagram
    PROJECT ||--|| ASSESSMENT_DEFINITION : contains
    PROJECT ||--|{ ASSESSMENT_INSTANCE : configures
    PROJECT ||--o{ DELIVERABLE : stages
    PROJECT ||--o{ ASSESSMENT_RUN : records

    ASSESSMENT_INSTANCE ||--|{ STUDENT : includes
    ASSESSMENT_INSTANCE ||--|{ ASSIGNMENT : maps
    STUDENT ||--o| ASSIGNMENT : receives
    ASSIGNMENT }o--o{ DELIVERABLE : references

    ASSESSMENT_RUN ||--|| DEFINITION_SNAPSHOT : freezes
    ASSESSMENT_RUN ||--|| INSTANCE_SNAPSHOT : freezes
    ASSESSMENT_RUN ||--|{ STUDENT_EXPEDIENT : produces
    ASSESSMENT_RUN ||--o{ RUNTIME_RESOURCE_MANIFEST : tracks
    STUDENT_EXPEDIENT ||--o{ TEST_OBSERVATION : records
    STUDENT_EXPEDIENT ||--o{ EVIDENCE_ARTIFACT : attaches
    STUDENT_EXPEDIENT ||--o{ CHECK_RESULT : evaluates
    STUDENT_EXPEDIENT ||--o{ MARK_RESULT : computes
    STUDENT_EXPEDIENT ||--o{ RUBRIC_RESULT : aggregates
    STUDENT_EXPEDIENT ||--o{ GRADE_RESULT : summarizes
```
User-authored configuration is YAML. A configuration may use an `include` property to compose smaller YAML files into one logical definition. The included files are part of the project and must be captured in the run snapshot. Use a top-level list of `include` entries with a `path` field (for example `include: [{path: common.yaml}]`). Resolve paths relative to each declaring file, confine them to the project root, recurse depth-first, and reject cycles. Merge in listed order, then the including file; recursively merge maps and replace lists/scalars. Duplicate keys in a YAML mapping are invalid.

### 1.1. Core Elements

| Concept | Target On-Demand Structure | Key Responsibilities & Invariants |
| --- | --- | --- |
| **Project** | Project metadata plus `definition/`, `instances/`, and `runs/` | Authoritative source of truth and primary boundary for backup, portability, and cleanup. |
| **Assessment Definition** | `definition/` | Reusable specification of what is assessed and how, independent of specific students. It contains `assessment.yaml` and any included configuration or external test programs. |
| **Assessment Instance** | `instances/<instance-id>/` | One use of a definition with a roster, student properties, optional sources and assignments. A cohort may have several instances |
| **Deliveries** | `instances/<instance-id>/deliveries/` | Professor-provided originals are read-only. Acquired copies are staged under run-scoped transient storage or in the sandbox; cleanup never removes originals. |
| **Assessment Run** | `runs/<run-id>/` | Historical record with a frozen execution plan and independently revisioned evaluation rules and results, each phase identified by its own SHA-256 digest, plus definition/instance snapshots, input identities, expedients, observations, reports, and runtime manifests. `thot run checks` applies current assessment rules in a terminal run when the saved results are still valid for the current project ([rules](configuration.md#regrade-a-saved-run)); it reuses saved observations and evidence. Paths in its files are relative, so a finished run can be read and regraded after its project is moved or copied. Provider binaries and test executables are not needed for reevaluation. `thot run retry` completes a terminal run: it replaces the saved plan with the one of the current project, executes only what has no result, and records the retry in `retries.yaml` ([rules](configuration.md#complete-a-saved-run)). A run never depends on another run. |
| **Student Expedient** | `runs/<run-id>/<safe-student-id>.yaml` plus `<safe-student-id>/<safe-test-id>/` evidence directories | Ordered professor-facing summary of student information, deliveries, latest test observations, checks, marks, rubrics, and grades. It excludes scheduler/runtime state, prerequisites, availability, per-test evaluation, and detailed attempt history. Raw streams and engine runtime state remain in separate files. |

### 1.2. Runtime Artifacts and Shared Assets

The domain model explicitly distinguishes **project-specific runtime artifacts** from **shared reusable assets** and **ephemeral OS runtime state**:

- **Project-Specific Runtime Artifacts (`runs/<run-id>/runtime/`)**: Disposable VM definitions (`vm.xml`), writable disks/overlays (`disk.qcow2`), container writable layers/volumes, temporary execution files, and **resource manifests** (`manifests/`). Every artifact identifies its owning project, run, provider, and underlying infrastructure ID (e.g., libvirt domain UUID or container ID).
- **Shared Platform Assets (`~/.cache/thot/`)**: User-owned immutable base OS images, container images, package caches, and native module caches. Fingerprint entries using artifact/version, source digest, platform/architecture, and relevant preparation/dependency configuration. Validate before reuse, build/publish atomically, lock by key, quarantine corruption, and lease for active runs. Initial cleanup is explicit with no automatic eviction; reconcile stale leases and never delete active references.
- **Ephemeral OS Runtime State (`$XDG_RUNTIME_DIR`)**: Transient Unix sockets, locks, and temporary process metadata removed when the operation ends.

### 1.3. Roster, Assignment, and Delivery Concepts

- **Student**: Identified by a stable `student_id`, with name, email, and optional properties. External roster identifiers may be retained as source metadata. If an identifier is used in a filename, it must be encoded safely and reversibly; raw identifiers must not permit path traversal or invalid filenames.
- **Assignment** maps a student or shared group to resources keyed by logical delivery ID. Only the instance binds each ID to a source and locator. Local paths may have arbitrary depth under that source. See [ADR 0015](decisions/0015-instance-deliveries.md).
- **Delivery Identity & Provenance**: Records instance ID, student/assignment ID, logical delivery ID, source and source locator (`file:<relative-path>`, `gdrive:<id>`), filename, byte size, timestamps, and SHA-256 content digest. The professor remains responsible for preserving original source submissions if future re-execution is required. Run context supports explaining/comparing outcomes, not guaranteeing reproducibility.
- **Platform Disk Capacity**: The selected platform's writable disk is an infrastructure resource configured independently from delivery size. Generic defaults cover provider requirements only; project authors explicitly budget extra workspace for workflows that import or transform large student files.

## 2. Execution and Sandbox Concepts

### 2.1. Platforms, Providers, Agents, and Helpers

- **Sandbox Platform (`sandbox_platforms[]`)**: Declares an isolated execution target (`kvm-alpine`, `kvm-debian`, planned `docker-container` and `local` exception) with capabilities, resource limits, preparation steps, and tests. Sandbox networking is enabled by default; OVA import tests apply networking instructions from the OVA manifest. Professors may restrict access by project or phase.
- **Platform Provider**: Host-side component managing environment lifecycle (baseline validation/preparation, disposable clone creation, input/output wiring, agent channel setup, result collection, and destruction).
- **Provider configuration**: Frozen shared image, limits, deadlines, network, agent, input mode, and preparation settings paired with provider-specific configuration. The selected provider kind comes from the installed profile. Owned-resource records include project, platform, provider, run, student, and optional share identity so recovery can reconcile exact resources.
- **Provider-qualified catalog**: A stable operation contract maps provider IDs to implementation, ABI, capability, and binary identity. Planning resolves one compatible implementation into the run plan; an absent or incompatible mapping rejects the plan before guest allocation.
- **Platform Agent**: Process running *inside* the sandbox (`thot-alpine-agent`) with privileges limited to that sandbox, executing test programs with minimal privileges and returning observations/artifacts over VSOCK (or opt-in virtiofs).
- **Privilege boundary**: Current target components run as the professor or inside sandboxes; privileged escalation is not planned. If a concrete need arises, define it in a separate decision before implementation. Legacy host agents are implementation-specific.

### 2.2. Tests, Acquisition/Release Operations, and Observations

- **Test (`tests[]`)**: Executable program (native module in `catalogue.json`, instructor `extern/*` script/binary, or shell/Python executable) that collects factual observations without deciding academic correctness.
- **Executable contract** — The [standalone interface](reference/tests-reference.md#standalone-cli-contract) separates a test process from the attempt managed by Thot. A runner can observe a child exit independently of its own exit. Internal test status codes are mandatory and external status codes advisory. See the [operation table](reference/tests-reference.md) for packaged provider support.
- **Boot capture artifacts** — Current SDK modules generate an output manifest. Under [ADR 0016](decisions/0016-standalone-test-cli.md), the agent validates and hashes declared files in the supplied output directory. The engine verifies evidence before publishing attempt-specific paths.
- **Acquisition & Release Tests**: In the target on-demand architecture, acquisition, validation, and release are workflow operations represented in the dependency graph. Acquisition tests normally run in the sandbox but delegate credentialed downloads to the host-side Thot local agent through the engine. Acquired working copies use run-scoped transient storage, never the originals in the instance’s `deliveries/`; a platform that needs folder sharing receives a run-scoped share that is read-only from the guest; otherwise an explicit transfer test stages the file in the guest. Availability belongs to the run, student and assigned delivery. Record retries separately. Acquired host copies remain until a configured release test or explicit run cleanup. Sandbox-side credential use is an opt-in capability requiring per-run approval for a private cached template whose clones inherit the raw token.
- **Risk Preflight**: Before assessment execution, the engine validates the resolved run plan and uses test/platform catalog metadata to detect risky operations. The professor must authorize these operations interactively or pre-authorize them through a launch option before the run becomes unattended. Initially, local-platform execution and sandbox-side credential use/transfer require authorization.
- **Observation**: Neutral test output consisting of `exit_code`, bounded `stdout`, bounded `stderr`, timing, diagnostics, and generated artifacts (screenshots, diagrams, structured data, documents).

### 2.3. Requirements, Filters, and Parameter Bindings

- **Test Requirements (`requires`)**: Prerequisites referencing earlier test IDs, `{test: ID, JSONPath: expr}` predicates, or verified availability of a logical delivery for this run and student. Execution requirements determine *whether a test can run*; assessment checks determine *whether a criterion passed*—they must not be conflated.

- **On-demand student context** ([ADR 0017](decisions/0017-automated-instance-preparation.md)). A student has identity fields, an open property map and separate delivery assignments. Every additional roster column contributes its exact header as a key. Tests and evaluation select values from the same frozen record with [student JSONPath](configuration.md#csv-and-student-jsonpath). A missing property is distinct from a missing file.

- **Parameter Specification & Binding (`thot.dev/v4`)**:
  - `ParameterSpec`: `kind` (`any`, `text`, `url`, `account`, `file`, `directory`, `query`, `integer`, `boolean`), `cardinality` (`one`/`many`), `required`, `default`, `max_bytes`.
  - **Student Selectors (`$.student...`)**: JSONPath resolved against joined student/assignment context (escaped via `{literal: ...}`; `query` parameters stay literal). Zero matches omit the parameter; scalar multi-matches hold the test pending.
  - **Deferred Result Binding (`from_result`)**: Binds value parameters from `stdout`, `stderr`, or `exit_code` of an earlier same-platform test via `jsonpath` or `regex` (`group`). If no value is found, the test runs without that parameter. Shared folders are the only current cross-platform file-sharing mechanism; record provenance for shared files.

## 3. Assessment Hierarchy

Thot organizes evaluation into four distinct levels, all operating on already-collected observations:

```mermaid
flowchart TD
    T1[Test 1 Observations]
    T2[Test 2 Observations]
    T3[Test 3 Observations]

    C1["Check 1 (0 or 1)"]
    C2["Check 2 (0 or 1)"]
    M1["Mark 1 (0..1)"]
    M2["Mark 2 (0..1)"]

    R1["Rubric: Concept A"]
    R2["Rubric: Concept B"]
    R3["Rubric: Concept C"]

    G1["Grade: Learning Outcome 1"]
    G2["Grade: Learning Outcome 2"]
    FINAL[Final Project Grade]

    T1 --> C1
    T1 --> M1
    T2 --> C2
    T2 --> M2
    T3 --> M2

    C1 --> R1
    M1 --> R1
    C2 --> R2
    M2 --> R2

    R1 --> G1
    R2 --> G1
    R2 --> G2
    R3 --> G2

    G1 --> FINAL
    G2 --> FINAL
```

| Level | Target semantics |
| --- | --- |
| **Check** | Evaluates a Boolean condition (`1` pass, `0` fail) over observations, with optional applicability conditions. |
| **Mark** | Produces a numerical value in `0..1`, allowing partial credit, with applicability conditions so missing or irrelevant work need not become zero. |
| **Rubric** | Aggregates checks and marks for a conceptual criterion using a configured calculation and scale. |
| **Grade** | Aggregates rubrics into a final grade or independent learning outcomes, applying explicit policies for missing submissions and unresolved results. |

## 4. Execution and Availability State Taxonomy

- **Run / Expedient States**: `pending` (`queued`), `running`, `completed`, `failed` (`failure_kind`: `missing_input`, `binding_error`, `infrastructure_failure`), `interrupted`, `cancelled`.
- **Test States**: `passed` / `completed`, `failed`, `skipped` (with recorded reason), `not_delivered`, `timed_out`, `error`, `cancelled`, `infrastructure_pending`.
- **Deliverable Availability States**: `expected_not_acquired`, `available`, `missing_submission`, `acquisition_failed`, `released`, `cleanup_failed`.

> **Core Invariant**: An unsatisfied prerequisite due to a missing student submission is distinct from an infrastructure or acquisition failure, and neither may automatically produce a `0` mark. A prerequisite not met because of the student's own work, such as a program that does not compile, does: the checks of the blocked test are not met.
# Student expedient and runtime evidence

The instructor-facing `<student-id>.yaml` is a compact, stable summary in this order: student information; deliveries; tests; checks; marks; rubrics; grades. It does not duplicate project prerequisites, workflow node scheduling state, delivery availability state, attempt numbering, or evaluation data on tests. Acquisition tests are the source of truth for whether a delivery source was available; their exit code is zero on successful acquisition and nonzero on an unavailable or failed source, with the reason in stderr or diagnosis.

Each test summary contains its ID, optional name and description, latest outcome, short diagnosis, exit code, and the paths of its stdout, stderr and artifacts, relative to the run folder. YAML files never contain the output itself. If the test has a filter, `stdout_filtered` names a copy with only the selected part. Raw bytes, up to the configured limit, are retained at `<student-id>/<test-id>/stdout` and `stderr`; ordered attempt details are appended to `<student-id>/<test-id>/<test-id>.log`. `exit_code: null` is reserved for an infrastructure failure that prevented the test from executing, and must have a matching diagnosis. An executed process always has an integer exit status, including timeout/termination mappings.

Runtime-only progress and availability, if required for replay or recovery, are stored in engine-owned files beneath the run and student directory, not in the professor-facing expedient. Artifact paths are relative to the run folder and use the extension from the declared output filename when known. They are direct children of the test directory, named with their role and attempt number so retries preserve earlier artifacts. Artifact summary entries contain no metadata beyond the path.

Checks, marks, rubrics, and grades are serialized in project-definition order. Each record states the operation, result, and plain test-ID list used; optional names and descriptions are carried through from the project. Tests collect facts; evaluation is only represented in the corresponding evaluation sections.

# Delivery intake and assignment inference

`sources.yaml` is the project catalogue of delivery origins, such as a Google Drive folder or local directory. Its optional `extensions` filter controls automatic matching. Under [automated preparation](configuration.md#automated-instance-preparation), `thot instance prepare` imports the roster independently of file submission. When deliveries are expected, it reuses `thot deliveries guess` logic and matches inventoried filenames to the roster in `students.csv` and resolves their logical delivery roles. The generated instance retains every inventoried file, including filtered, unclassified, ambiguous, and competing files. An empty `student_id` marks a file for review and produces no student assignment in the execution plan. The command lists those files with reasons and identifies students without any assignment. It backs up the old instance before replacement.
