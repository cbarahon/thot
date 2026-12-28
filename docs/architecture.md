# Thot Architecture

This document describes Thot's target on-demand architecture. Migration is in progress; the [Migration Plan](migration-plan.md) records implementation gaps and current qualification status. The architecture keeps the project directory authoritative and treats execution environments as disposable resources.

## 1. Design principles

- **Project files are authoritative.** A project is portable and inspectable with ordinary tools. Indexes and caches may accelerate work but never become the source of truth.
- **Run only when requested.** CLI and GUI launch a short-lived engine for orchestration. Independent project operations read or update project files without starting an engine.
- **Separate durable data from runtime.** Reusable assessment definitions, assessment instances, deliveries, run records, and disposable runtime artifacts have distinct locations and lifecycles. Project definitions can be edited between runs. Run snapshots explain the configuration and context that produced results and support comparison while instructors refine assessments; they do not promise reproducibility.
- **Keep the host usable.** Provision environments only for eligible tests, bound resource use conservatively, and clean up promptly. Project-specific runtime state belongs under the run; immutable reusable assets may live in `~/.cache/thot/`.
- **Prefer unprivileged operation.** The frontend, launcher, engine, and providers run as the professor or inside sandboxes. Privileged escalation is outside the initial target; a future need requires a separate decision.
- **Separate facts from judgments.** Tests gather observations. Checks and marks evaluate observations; rubrics and grades aggregate evaluation results.
- **Make runs traceable.** Persist snapshots, input identities and digests, module versions, parameters, observations, evaluation, and explicit review changes.

## 2. Project and runtime boundaries

See the [proposed configuration architecture](configuration.md) for YAML file ownership, resolution order and the worked assessment.

The project shares `definition/` across groups and stores history in `runs/<run-id>/`. Each instance stores its resolved roster and assignments in `instances/<instance-id>/instance.yaml` and its read-only originals in `instances/<instance-id>/deliveries/`. Local assignments map logical delivery IDs to source-relative paths of arbitrary depth. Assessments use only the IDs. See [ADR 0015](decisions/0015-instance-deliveries.md).

Run files are read-only to ordinary consumers during assessment; the local agent temporarily opens its own files for updates and restores read-only access. Manual edits during execution are unsupported and can cause unpredictable results; Thot cannot prevent the owner from editing them. Run resources/manifests live under `runs/<run-id>/runtime/`; shared immutable assets use `~/.cache/thot/` with explicit cleanup and active-run protection. User-authored YAML may compose files with a top-level `include:` list of `{path: ...}` entries. Paths resolve relative to the including file, remain inside the project, and reject cycles; includes merge in listed depth-first order, then the including file, with recursive map merge and whole-value list/scalar replacement.

Acquisition, validation, and release are workflow tests. By default, an acquisition test in a sandbox delegates credentialed downloading to the host-side Thot local agent through the engine; credentials remain on the host. A platform with folder sharing exposes the acquired file in per-student staging through a read-only share. Otherwise, a transfer test stages it in the sandbox. A platform may explicitly enable credential transfer for specific guest-side acquisition tests, subject to preflight risk authorization. Originals in `instances/<instance-id>/deliveries/` are never altered. Run records distinguish expected, available, missing, failed acquisition, invalid, and released submissions. Release may remove staged copies after dependents finish.

```mermaid
flowchart LR
  DEF["definition/\nReusable tests and evaluation"] --> SNAP["Run snapshot"]
  CSV["students.csv + overrides"] --> PREP["Prepare instance"]
  PREP --> INST["instances/<instance-id>/instance.yaml"] --> SNAP
  SNAP --> EVAL
  INST --> DEL["instances/<instance-id>/deliveries/\nRead-only originals"] --> ACQ["Acquisition test"]
  SNAP --> RUN["runs/<run-id>/\nEvidence and results"]
  ACQ --> STAGE["Sandbox or transient staging"]
  STAGE --> TEST["Tests gather observations"]
  TEST --> EVAL["Checks → marks → rubrics → grades"]
  EVAL --> RUN
  TEST --> RELEASE["Release / cleanup test"]
  RELEASE --> STAGE
```

Project discovery starts at the nearest `project.yaml` unless a path is supplied. The standard definition is `definition/assessment.yaml` and assessment instances use `instances/<instance-id>/instance.yaml`. See the [schema and discovery contract](architecture-questions.md#closed-implementation-policies).

The prepared template in guest credential mode contains the raw token. Every student clone inherits it and the private template remains cached across runs until explicit cleanup. Each run must authorize creation or reuse. Ordinary provider assets stay in the shared cache. Host acquisition stage files belong to a run and student and remain until a configured release test or explicit run cleanup removes them.

## 3. Components

```mermaid
flowchart LR
  USER[Professor] --> UI["CLI / future Web GUI"]
  UI --> LAUNCH["Operation launcher"]
  LAUNCH --> ENGINE["Short-lived thot-engine"]
  UI --> TOOLS["Independent project tools"]
  TOOLS --> PROJECT["Authoritative project files"]
  ENGINE <--> PROJECT
  ENGINE <--> PROVIDER["Sandbox provider"]
  PROVIDER --> ENV["Disposable platform\nKVM Alpine / KVM Debian / planned container / restricted local"]
  ENV <--> AGENT["In-sandbox platform agent"]
  AGENT -->|"observations, bounded artifacts"| ENGINE
  ENGINE -->|"inputs, test requests"| AGENT
  CACHE["~/.cache/thot/\nImmutable shared assets"] --> PROVIDER
```

### Frontends and independent tools

The CLI (`apps/thot-cli/`) is the primary frontend; a Web GUI can use the same modular core. For assessment runs, the launcher starts the user-level `thot local agent` systemd service and waits until it confirms that the engine process has started. The engine is the run controller and supervisor; CLI/Web clients poll its REST API for status, progress, warnings, and errors, and can request cancellation. If risk authorization is required, the engine reports the warning and waits for UI approval before transitioning to `running`. If approval is not received before the configured timeout, the engine records an error and cancels the run. The launcher can then exit while the agent and engine continue.

Thot enables its user unit with `systemctl --user enable --now thot-local-agent.service` when work begins and disables the unit on terminal shutdown; it never enables or disables systemd lingering. With lingering enabled, systemd starts the user manager at boot and enabled user units are started. Configure `Restart=on-failure` with a default budget of five automatic restart attempts per recovery episode, configurable by the professor so crashes are retried but clean completion is not. After reboot, the agent checks for an existing engine before starting another. It can reconnect to that engine, identify its project/run, and continue normal supervision. If the engine is gone, it reconciles persisted state and resumes at a safe boundary, repeating an interrupted test from its beginning. Thot internal test authors must implement idempotent operations; professors are responsible for idempotent external `extern/*` tests. External tests do not trigger a warning solely because they are external; the professor is responsible for their safety. When the run completes, the engine reports completion to the agent and exits after durable acknowledgment; the agent disables its boot-time service activation and exits successfully. Configure systemd to restart the agent after failure, but not after a clean exit.

Only one assessment run is supported at a time per professor account on a host. A second launch reports the active run and project location and tells the professor how to inspect, cancel, or wait for it. Validation, student and assignment management, delivery inspection, run inspection, reports, statistics, archive, and cleanup should operate directly on project files without launching an assessment engine.

### Engine and agents

`thot-engine` loads and validates the project, compiles the dependency graph, schedules work, persists run progress atomically, collects observations and artifacts, evaluates results, and coordinates cleanup. It is not a permanent daemon in the primary deployment.

A platform provider manages lifecycle operations for a sandbox. The platform agent runs inside that disposable environment and executes configured preparation and test operations. Engine-agent communication uses an authenticated channel (currently VSOCK for supported guests); payloads and outputs are bounded and transferred with integrity checks. The host-side launcher/provider boundary is distinct from the in-sandbox agent. The target currently has no privileged escalation path: components run as the professor or inside sandboxes. If a concrete need arises, define the helper boundary in a new decision before implementation. For local component control, keep REST loopback-only and authenticate requests with a per-run random bearer token in a mode-`0600` file inside a mode-`0700` user runtime directory. The agent passes the token to the engine through a private inherited channel; same-user CLI/Web backends send it in an Authorization header. This relies on the professor account boundary, not per-process identity. A Web frontend should keep the token on its local backend and not expose it to browser code.

The engine resolves the selected profile kind against the installed provider registry and per-provider operation catalog before creating a run. Every frozen operation names the selected implementation, binary identity, ABI, and capability. Missing providers or operations fail before allocation; the registry does not choose a fallback platform. Preparation scripts are resolved from the declaring project layer or installed built-ins, hash-checked, and frozen with their bytes and origin in the plan. Recovery and cleanup select the provider from that verified plan. Sprint 4 adds host-side Drive intake, durable staging release, and an experimental per-student read-only virtiofs input path for KVM. Debian cold/warm guest and share isolation remain qualification gates; see the [case 2 migration record](on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md#case-2-history).

Sprint 5 widens the guest agent's native request ABI handling to operation IDs beyond Bash and accepts typed JSON parameters for ABI v1/v2 modules. Engine dispatch is still Bash-specific, and result-derived bindings are not compiled or resolved; those limits keep O09/O10 partial and prevent the OVA workflow from reaching a native module. See the [Sprint 5 record](on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md#case-2-history).

Sprint 6 adds buildable native import and disk-inspection executables with bounded OVA validation, ordered imported-disk ownership records, and read-only inventory/Linux/Windows inspection. These executables are not in the active catalog or release package yet, and no engine path dispatches them. O11/O12 therefore remain partial; no guest import or disk immutability qualification is claimed. See the [case 2 migration record](on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md#case-2-history).

Sprint 7 adds the libvirt module's cold-boot capture implementation and SDK-declared output manifest generation. The engine does not yet retrieve or durably store those files, and the module is still outside the active catalog/dispatch path. Evaluation also remains Bash-only without JSONPath checks or persistent instructor adjudication. O13/O14 remain partial; no boot or offline evidence-report qualification is claimed. See the [case 2 migration record](on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md#case-2-history).

Sprint 8 recovery now plans a replay of a committed `libvirt/import_ova` node when an unfinished node depends on it, because a resumed engine creates a fresh guest and the imported workspace is guest-local. Other committed observations remain reusable. This does not yet verify the imported disk identity before dependent bindings, reconstruct package state, or qualify crash recovery for import/probe/capture/release; Sprint 8 recovery remains partial. Distribution still contains only the existing Alpine and Bash modules, and OVA native dispatch is unavailable. See the [Sprint 8 record](on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md#case-2-history).

Current code includes `thot-cli`, `thot-engine`, `thot-delivery`, KVM platform code, `thotd`, and the VirtualBox agent. These are not all equivalent target components: notably, legacy daemon/VirtualBox paths retain their existing trust and deployment constraints. See [Migration Plan](migration-plan.md).

### Tests and modules

[ADR 0016](decisions/0016-standalone-test-cli.md) defines the approved standalone interface. Internal and external executables receive declared switches and `--parameter_name value` pairs. The engine retains attempt identity and resolves result bindings. The agent supervises processes, captures streams and validates artifacts. Stdin is reserved for input data. The [exit-code contract](reference/tests-reference.md#exit-codes) separates test failures, probable infrastructure problems and observed student process results. Existing SDK modules retain their original interface during migration.

Tests are fact-gatherers, not graders. Thot-owned internal catalogs cover tests, checks, marks, rubrics, and grading operations. Test entries record compatible platforms, platform-specific binaries/builds, and risk-relevant operations by platform/configuration; developers update the catalogs when adding internal tests. The planner catalog keeps one operation contract with implementation maps keyed by provider ID, then freezes the selected implementation. Native modules use typed contracts and SHA-256 verification; external `extern/*` programs follow the test CLI contract. Execution captures raw stdout and stderr separately, plus exit status and generated artifacts, in run evidence. Raw streams are not validated or transformed by default; configurable per-stream byte limits truncate oversized capture and record that truncation. Student expedient YAML has no file size cap. Optional configured filters/checks may parse or derive views from captured streams, while the originals remain separate files that the YAML only refers to. Infrastructure errors, test errors, and timeouts remain distinct.

## 4. Run workflow

**Approved preparation step.** Under [ADR 0017](decisions/0017-automated-instance-preparation.md), discover CSV-only instances before requiring generated YAML. The CLI and engine share one candidate builder. Validation previews it without writing. Explicit preparation or a fresh launch may publish it atomically after checking for conflicting edits. Inventory is conditional on declared deliveries. Acquisition remains a workflow operation. Preparation neither contacts student endpoints nor grants run approval.

Freeze every imported property with the selected student in the execution snapshot. Compile [student selectors](configuration.md#csv-and-student-jsonpath) for both test and evaluation data parameters. Dispatch only resolved arguments. Regrading reads the current roster and committed observations after compatibility checks, and saves that roster with the new evaluation. Recovery and reporting never read the instance.

1. The user starts `thot run`; the launcher starts the user-level local agent, waits for engine-start confirmation, then polls engine status. During validation the engine may request risk authorization. The CLI presents all warnings in the launching terminal and submits the professor's explicit yes/no decision through the same handler as `thot authorize`; redirected input prints the standalone command fallback. The engine accepts one decision for the frozen run, plan digest and risk list. Only approval permits execution.
2. The engine validates project configuration, assignments, dependency graph, bindings, evaluation formulas, and host readiness. Remote submissions need not already be downloaded.
3. The engine creates a run with frozen definition and instance snapshots and records input identities as they become available.
4. If any test needs a platform, the provider prepares its baseline before the first student, then creates a disposable environment for each student. The agent receives only selected inputs and required test payloads.
5. Tests run according to dependency gates. The engine persists observations and bounded artifacts incrementally; it resolves deferred bindings only from earlier observations in the same student/platform run.
6. Checks and marks evaluate observations; rubrics and grades aggregate them. No rounding is applied by default; any mark, rubric, or grade module that rounds documents its own rule. Missing-submission policy is project-specific. If a result depends on an infrastructure-failed test, it remains null/pending. The run still completes, and its status lists the students who need attention. Review edits, when supported, are recorded explicitly.
7. The provider destroys disposable environments and any configured release test removes its acquired host copy after consumers finish. The run remains inspectable after the engine exits; interrupted runs can be reconciled or resumed from persisted state.

```mermaid
sequenceDiagram
  actor Professor
  participant UI as CLI / GUI
  participant LA as Local agent
  participant E as Engine
  participant P as Provider
  participant A as Sandbox agent
  participant R as Run files
  Professor->>UI: Start run
  UI->>LA: Enable/start user service with run request
  LA->>E: Start engine
  E-->>UI: Engine-start confirmation and status endpoint
  E->>R: Validate and create frozen run
  loop Until running or terminal error
    UI->>E: Poll status
    E-->>UI: Validation status / warning / error
    opt Risk authorization requested
      UI-->>Professor: Show risks and ask for approval in the launching terminal
      Professor->>UI: Approve or decline
      UI->>E: Submit decision for run, digest and risks
      break Refusal or authorization timeout
        E-->>UI: Cancelled on refusal or failed on timeout
      end
    end
  end
  E->>P: Prepare eligible platform
  P-->>E: Platform ready
  E->>A: Send selected inputs and test request
  loop Dependency-ready tests
    A-->>E: Progress, observation, artifacts
    E->>R: Persist atomically
  end
  E->>R: Evaluate checks, marks, rubrics, grades
  E->>P: Destroy platform and complete configured releases
  E-->>LA: Completion notification
  E-->>UI: Terminal status
```

### Dependency and parameter binding

For `thot.dev/v4`, compilation checks operation names, parameter specifications, JSONPath/regex syntax, and references to earlier tests. The current assessment contract allows exactly one platform, so cross-platform file sharing and result bindings are outside the supported release scope. Before execution, literals and `$.student` selectors are resolved; after `requires` gates pass, `from_result` uses earlier observations on that platform.

## 5. Assessment and reporting

Evaluation is a separate phase over stored observations:

1. **Checks (`0` or `1`)** evaluate predicates, including decoded output, JSONPath, regex, instructor review, aggregates, and CSV imports.
2. **Marks (`0..1`)** assign partial numerical values and may use formulas. Applicability conditions and rounding are deferred and rejected by the current planner.
3. **Rubrics** aggregate concepts and criteria using configured aggregation and scaling. Applicability conditions and rounding are deferred.
4. **Grades** aggregate rubrics into grades, applying configured not-delivered policies. Multiple learning outcomes, applicability conditions and rounding are deferred.

Assessment YAML currently accepts only the terminal format and instructor view. CLI report commands separately produce terminal, CSV, YAML and JSON matrices and statistics, student and instructor PDFs, and Moodle CSV. Student and export projections in assessment YAML, HTML output, and configurable format-to-view rendering are not implemented. The signed full-evidence instructor ZIP archive remains available through its report command.

The `thot-reporting` crate implements the `thot report` commands and can also
be built as a standalone tool. It reads `runs/<run-id>/status.yaml`, the frozen
plans, and the per-student expedients and runtime records directly. It shares
the persisted ID and digest definitions in `thot-core` with the writer.
Reports use saved scores and resolve student PDF evidence from the committed
attempts only. They neither start the engine nor load the live assessment.
The migrated commands produce terminal, CSV, YAML, and JSON matrices and
statistics, student and instructor PDFs, and Moodle CSV. See the [report
commands](../README.md#reports).

## 6. Reliability, security, and deployment

Run persistence is incremental and atomic on supported local filesystems. The local agent keeps the plan and the student records in memory while a run is open, and each step writes only the files of the test that changed, so the time to save a result does not depend on the size of the class. The runtime record of the student is written first. When a run is reopened, the agent reads and verifies every saved file, writes again the student files that an interruption left incomplete, and counts the results. The plan contains no program or script: it refers to verified copies in `files/`. Assessment, automatic recovery and cleanup require supported local storage. Preflight rejects known network or removable mounts and unknown storage types. Keep active run state outside synchronized folders. Each run records frozen definition/instance snapshots, inputs/digests, context, module versions, observations, and grades to explain results and compare instructor changes, not to guarantee reproducibility. A run stores the immutable execution plan in `snapshots/effective-plan.yaml` and independently published assessment rules and results in evaluation revisions. Each phase has its own SHA-256 digest: the execution digest covers platform, inputs, selected operations, workflow nodes, and runtime settings; the evaluation digest covers assessment definitions and their compiled rules. `thot run checks` applies current assessment rules to saved evidence. It compiles the current workflow against operation contracts frozen in the run, refuses changes that make the saved results invalid ([rules](configuration.md#regrade-a-saved-run)), and publishes a complete evaluation revision with the students it used and the changes it accepted, without changing the execution plan or digest. Provider binaries, test executables and built-in preparation assets are not needed because the command does not dispatch tests. The project definition, selected instance and roster, effective settings sources, and any local delivery directories used to validate current assignments must remain available. Existing instructor review decisions are retained, and changed definitions of reviewed checks are rejected. The command does not rerun tests or create another run. Run information is read-only to ordinary consumers during assessment; the local agent temporarily opens its own files for updates and restores read-only access. Manual edits are unsupported and may produce unpredictable results, though the professor owns the files and Thot cannot prevent edits. Resource manifests identify ownership; recovery reconciles conservatively and only removes verified resources.

Platform disk capacity is configured independently from student delivery limits. Generic platform defaults account only for the selected provider's baseline and tools; a project that imports large deliveries must explicitly size its writable platform disk and intake limit for that workflow. Provider preflight checks actual available storage and does not infer extra requirements from the maximum delivery size.

Guest networking is explicitly configured per phase. Existing on-demand assessments keep their current `allow` behavior. `platform.network.student_tests: internet` requests unprivileged QEMU userspace networking for the outer KVM guest and requires host permission plus per-run risk approval. The guest can reach destinations available through the host, including private and VPN routes. No inbound port forwarding is configured. Built-in HTTP and REST clients retain public-address validation. `allow` continues to use a verified isolated lab for network operations, and `deny` leaves the outer guest disconnected. OVA adapter mapping follows its separate manifest and provider policy. Use read-only inputs where possible, bounded outputs, and digest-verified transfers. External credentials stay host-side by default; the explicit opt-in guest mode transfers the professor-acquired raw token and requires per-run preflight authorization. The run plan is frozen after approval; manual edits to run data during execution are unsupported. Rootful container sockets or unrestricted system libvirt are privileged access, but privileged escalation is not in the current target design. Legacy `thotd` and VirtualBox endpoints require a trusted local or administrative boundary.

Run context records the configuration and environment used to produce results so instructors can compare assessment changes; it is not a reproducibility guarantee. The professor owns project/run files, so Thot can discourage manual run-folder edits during execution but cannot prevent them.
