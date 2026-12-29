# Thot Domain Model

This page defines the concepts of Thot and their names. How the system works is in the [architecture](architecture.md), and the properties of each file in the [configuration](configuration.md).

## 1. Project Data Model

Thot is **project-centred and file-based**. A **Project** is a self-contained directory containing the complete specification, assessment instances, active deliveries, and historical runs. The data model separates four elements so assessments can be reused across cohorts and years while Thot treats completed run records as historical records. The professor owns these files and can edit them manually; edits during execution are unsupported and may produce unpredictable results.

```mermaid
erDiagram
    PROJECT ||--|| ASSESSMENT_DEFINITION : contains
    PROJECT ||--|{ ASSESSMENT_INSTANCE : configures
    ASSESSMENT_INSTANCE ||--o{ DELIVERABLE : stores
    PROJECT ||--o{ ASSESSMENT_RUN : records

    ASSESSMENT_INSTANCE ||--|{ STUDENT : includes
    ASSESSMENT_INSTANCE ||--|{ ASSIGNMENT : maps
    STUDENT ||--o{ ASSIGNMENT : receives
    ASSIGNMENT }o--|| DELIVERABLE : references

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

| Concept | Files | Key Responsibilities & Invariants |
| --- | --- | --- |
| **Project** | Project metadata plus `definition/`, `instances/`, and `runs/` | Authoritative source of truth and primary boundary for backup, portability, and cleanup. |
| **Assessment Definition** | `definition/` | Reusable specification of what is assessed and how, independent of specific students. It contains `assessment.yaml` and any included configuration or external test programs. |
| **Assessment Instance** | `instances/<instance-id>/` | One use of a definition with a roster, student properties, optional sources and assignments. A cohort may have several instances |
| **Deliveries** | `instances/<instance-id>/deliveries/` | Professor-provided originals are read-only. Copies are kept in private storage of the run and in the VM; cleanup never removes originals. |
| **Assessment Run** | `runs/<run-id>/` | Historical record with a frozen execution plan and independently revisioned evaluation rules and results, each phase identified by its own SHA-256 digest, plus definition/instance snapshots, input identities, expedients, observations, reports, and runtime manifests. `thot run checks` applies current assessment rules in a terminal run when the saved results are still valid for the current project ([rules](configuration.md#regrade-a-saved-run)); it reuses saved observations and evidence. Paths in its files are relative, so a finished run can be read and regraded after its project is moved or copied. Provider binaries and test executables are not needed for reevaluation. `thot run retry` completes a terminal run: it replaces the saved plan with the one of the current project, executes only what has no result, and records the retry in `retries.yaml` ([rules](configuration.md#complete-a-saved-run)). A run never depends on another run. |
| **Student Expedient** | `runs/<run-id>/<safe-student-id>.yaml` plus `<safe-student-id>/<safe-test-id>/` evidence directories | Ordered professor-facing summary of student information, deliveries, latest test observations, checks, marks, rubrics, and grades. It excludes scheduler/runtime state, prerequisites, availability, per-test evaluation, and detailed attempt history. Raw streams and engine runtime state remain in separate files. |

### 1.2. Runtime Artifacts and Shared Assets

The domain model explicitly distinguishes **project-specific runtime artifacts** from **shared reusable assets** and **ephemeral OS runtime state**:

- **Project-Specific Runtime Artifacts (`runs/<run-id>/runtime/`)**: Disposable VM definitions (`vm.xml`), writable disks/overlays (`disk.qcow2`), temporary execution files, and **resource manifests** (`manifests/`). Every artifact identifies its owning project, run, provider, and underlying infrastructure ID (the UUID of the libvirt domain).
- **Shared Platform Assets (`~/.cache/thot/`)**: User-owned immutable base system images and prepared systems. Fingerprint entries using artifact/version, source digest, platform/architecture, and relevant preparation/dependency configuration. Validate before reuse, build/publish atomically, lock by key, quarantine corruption, and lease for active runs. Initial cleanup is explicit with no automatic eviction; reconcile stale leases and never delete active references.
- **Ephemeral OS Runtime State (`$XDG_RUNTIME_DIR`)**: Transient Unix sockets, locks, and temporary process metadata removed when the operation ends.

### 1.3. Roster, Assignment, and Delivery Concepts

- **Student**: Identified by a stable `student_id`, with name, email, and optional properties. External roster identifiers may be retained as source metadata. If an identifier is used in a filename, it must be encoded safely and reversibly; raw identifiers must not permit path traversal or invalid filenames.
- **Assignment** maps a student to resources keyed by logical delivery ID. Only the instance binds each ID to a source and locator. Local paths may have arbitrary depth under that source. See [ADR 0015](decisions/0015-instance-deliveries.md).
- **Delivery Identity & Provenance**: Records instance ID, student/assignment ID, logical delivery ID, source and source locator (`file:<relative-path>`, `gdrive:<id>`), filename, byte size, timestamps, and SHA-256 content digest. The professor remains responsible for preserving original source submissions if future re-execution is required. Run context supports explaining/comparing outcomes, not guaranteeing reproducibility.
- **Platform Disk Capacity**: The selected platform's writable disk is an infrastructure resource configured independently from delivery size. Generic defaults cover provider requirements only; project authors explicitly budget extra workspace for workflows that import or transform large student files.

## 2. Execution and Sandbox Concepts

### 2.1. Platforms, Providers, Agents, and Helpers

- **Sandbox Platform (`platforms[]`)**: Declares an isolated execution target (`kvm-alpine` or `kvm-debian`; `container` and `kvm-custom` are planned for `v1.0.0`), or `local`, which runs the tests on the computer without isolation, with resource limits, preparation steps, and tests. An assessment has exactly one. Its VMs have no network unless a test needs it and the assessment allows it.
- **Platform Provider**: Host-side component managing environment lifecycle (baseline validation/preparation, disposable clone creation, input/output wiring, agent channel setup, result collection, and destruction).
- **Provider configuration**: Frozen shared image, limits, deadlines, network, agent, input mode, and preparation settings paired with provider-specific configuration. The selected provider kind comes from the installed profile. Owned-resource records include project, platform, provider, run, student, and optional share identity so recovery can reconcile exact resources.
- **Provider-qualified catalog**: A stable operation contract maps provider IDs to implementation, ABI, capability, and binary identity. Planning resolves one compatible implementation into the run plan; an absent or incompatible mapping rejects the plan before guest allocation.
- **Platform Agent**: Process running *inside* the sandbox (`thot-alpine-agent` or `thot-debian-agent`) with privileges limited to that sandbox, executing test programs with minimal privileges and returning observations/artifacts over VSOCK.
- **Privilege boundary**: Every component runs as the professor or inside a sandbox, never as root.

### 2.2. Tests, Acquisition/Release Operations, and Observations

- **Test (`tests[]`)**: Executable program (an internal test of Thot, or an `extern/*` program written by the professor in any language) that collects factual observations without deciding academic correctness.
- **Executable contract** — The [standalone interface](reference/tests-reference.md#standalone-cli-contract) separates a test process from the attempt managed by Thot. A runner can observe a child exit independently of its own exit. Internal test status codes are mandatory and external status codes advisory. See the [operation table](reference/tests-reference.md) for packaged provider support.
- **Artifacts** — Files produced by a test, such as screenshots. The agent validates and hashes declared files in the supplied output directory. The engine verifies evidence before publishing attempt-specific paths.
- **Acquisition & Release Tests**: Collecting a submission, copying it to the VM and releasing it are steps of the workflow (`delivery/acquire`, `delivery/transfer`, `delivery/release`). The local agent downloads the file, so credentials stay on the computer. Copies use private storage of the run, never the originals in the instance's `deliveries/`. Whether a submission is available is recorded for each run, student and delivery. Copies on the computer remain until a release test or `thot cleanup`.
- **Risk Preflight**: Before the tests start, the engine finds the risky operations of the plan, and the professor approves or refuses that run. The risks are Internet access for student programs, private networks and SSH credentials. See [ADR 0013](decisions/0013-acquisition-boundary-and-risk-authorization.md).
- **Observation**: Neutral test output consisting of `exit_code`, bounded `stdout`, bounded `stderr`, timing, diagnostics, and generated artifacts (screenshots, diagrams, structured data, documents).

### 2.3. Requirements, Filters, and Parameter Bindings

- **Test Requirements (`requires`)**: Prerequisites referencing earlier test IDs or verified availability of a logical delivery for this run and student. Execution requirements determine *whether a test can run*; assessment checks determine *whether a criterion passed*—they must not be conflated.

- **Student context** ([ADR 0017](decisions/0017-automated-instance-preparation.md)). A student has identity fields, an open property map and separate delivery assignments. Every additional roster column contributes its exact header as a key. Tests and evaluation select values from the same frozen record with [student JSONPath](configuration.md#csv-and-student-jsonpath). A missing property is distinct from a missing file.

- **Parameter Specification & Binding**:
  - **Specification**: each parameter has a `kind` (such as `text`, `integer`, `boolean`, `file` or `directory`), a `cardinality` (`one`/`many`), and optionally `required`, `default` and `max_bytes`.
  - **Student Selectors (`$.student...`)**: read one property of the student, for example `$.student.properties.web_ip`. Use `{literal: ...}` to pass text that looks like a selector.
  - **Result Binding (`from_result`)**: takes a value from the `stdout`, `stderr`, or `exit_code` of an earlier test via `jsonpath` or `regex` (`group`). If no value is found, the test runs without that parameter.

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

    G1["Grade 1"]
    G2["Grade 2"]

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

```

| Level | Meaning |
| --- | --- |
| **Check** | Evaluates a Boolean condition (`1` pass, `0` fail) over observations, or the professor's opinion. |
| **Mark** | Produces a numerical value in `0..1`, allowing partial credit, for example how close a measured value is to the expected one. |
| **Rubric** | Aggregates checks and marks for a conceptual criterion using a configured calculation and scale. |
| **Grade** | Aggregates rubrics into a grade. An assessment can have several. It is pending while something that it needs is pending. |

## 4. States

| Of | Values |
| --- | --- |
| Run | `starting`, `validating`, `awaiting_authorization`, `running`, `completed`, `failed`, `cancelled`. See [their meaning](architecture.md#4-a-run-step-by-step) |
| Attempt of a test, with a result | `completed` (with any exit code), `test_error`, `timed_out` because of its own time limit, `missing` or `not_delivered` (no submission) |
| Attempt of a test, not run | `blocked`: a required test did not pass; `skipped` |
| Attempt of a test, without a result | Any other value, such as a lost VM or a cancellation. `thot run retry` repeats it |
| Check, mark, rubric or grade | `resolved`, `pending` or `missing_submission` |

> **Core Invariant**: An unsatisfied prerequisite due to a missing student submission is distinct from an infrastructure or acquisition failure, and neither may automatically produce a `0` mark. A prerequisite not met because of the student's own work, such as a program that does not compile, does: the checks of the blocked test are not met.
## 5. Student file and evidence

The instructor-facing `<student-id>.yaml` is a compact, stable summary in this order: student information; deliveries; tests; checks; marks; rubrics; grades. It does not duplicate project prerequisites, workflow node scheduling state, delivery availability state, attempt numbering, or evaluation data on tests. Acquisition tests are the source of truth for whether a delivery source was available; their exit code is zero on successful acquisition and nonzero on an unavailable or failed source, with the reason in stderr or diagnosis.

Each test summary contains its ID, optional name and description, latest outcome, short diagnosis, exit code, and the paths of its stdout, stderr and artifacts, relative to the run folder. YAML files never contain the output itself. If the test has a filter, `stdout_filtered` names a copy with only the selected part. Raw bytes, up to the configured limit, are retained at `<student-id>/<test-id>/stdout` and `stderr`; ordered attempt details are appended to `<student-id>/<test-id>/<test-id>.log`. `exit_code: null` is reserved for an infrastructure failure that prevented the test from executing, and must have a matching diagnosis. An executed process always has an integer exit status, including timeout/termination mappings.

Runtime-only progress and availability, if required for replay or recovery, are stored in engine-owned files beneath the run and student directory, not in the professor-facing expedient. Artifact paths are relative to the run folder and use the extension from the declared output filename when known. They are direct children of the test directory, named with their role and attempt number so retries preserve earlier artifacts. Artifact summary entries contain no metadata beyond the path.

Checks, marks, rubrics, and grades are serialized in project-definition order. Each record states the operation, result, and plain test-ID list used; optional names and descriptions are carried through from the project. Tests collect facts; evaluation is only represented in the corresponding evaluation sections.

## 6. Collecting submissions and assigning them

`sources.yaml` is the project catalogue of delivery origins, such as a Google Drive folder or local directory. Its optional `extensions` filter controls automatic matching. Under [automated preparation](configuration.md#automated-instance-preparation), `thot instance prepare` imports the roster independently of file submission. When deliveries are expected, it reuses `thot deliveries guess` logic and matches inventoried filenames to the roster in `students.csv` and resolves their logical delivery roles. The generated instance retains every inventoried file, including filtered, unclassified, ambiguous, and competing files. An empty `student_id` marks a file for review and produces no student assignment in the execution plan. The command lists those files with reasons and identifies students without any assignment. It backs up the old instance before replacement.
