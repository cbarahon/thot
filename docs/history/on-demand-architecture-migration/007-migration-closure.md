# 007 · On-demand migration closure review

**2026-12-23 · Branch snapshot `72f55cd` · Proposed for review**

**Recommendation — keep migration closure open.** Preserve the qualified Bash baseline. Address four issues before widening release claims. A valid directory workflow cannot start, roster data can select policy parameters, an application-specific column can invalidate a cohort, and reassessment can leave results from different rule versions on disk. C01–C03 and C04 have since been implemented; C04 still needs the release qualification noted below.

This document records the review findings, implementation status and outstanding release evidence. The [decision register](#decision-register) has one editable row per proposal; implementation does not itself record a decision to approve or close the proposal. Record implementation and evidence separately.

## Basis and limits

I used the [architecture](../../architecture.md), [requirements](../../requirements.md), [domain model](../../domain-model.md), [configuration contract](../../configuration.md), [ADRs](../../decisions/README.md) and plans 001–006. I treated explicit later decisions as controlling during migration. Where sources disagree, the recommendation below identifies which behavior to preserve. A target feature can remain deferred if the release clearly states the limitation.

I traced selected paths in the active [Cargo workspace](../../../Cargo.toml), operation contracts, CLI, planner, execution, persistence, recovery, reporting and packaging. Paths and line numbers below are repository-relative at the reviewed revision. Findings from source inspection describe reachable behavior or risks. Proposed acceptance tests are future work. This is a risk-based review, with limited coverage of individual measurement algorithms, provider image builders and installer scripts. Historical sources under `retired/` are excluded from product findings.

**Local validation** — `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=2 make test` returned 320 passed, 0 failed and 5 ignored across targets. Four ignored executions are two namespace tests built for both agents. The fifth needs a configured Debian KVM host. Cargo warns about both agent targets sharing one main file. Counts include repeated target tests. No live Drive, network service, VM, release upgrade or fault-injection trial was performed for this review.

## Release blockers

### C01 · Make directory delivery work end to end

**Expected use** — An instructor declares a delivery role as a directory, points a local source at a student’s directory, and uses an operation that accepts directory input. Thot should copy that directory into the guest, let the operation read it, and clean up its temporary guest copy. The configuration guide and Sprint 4 evidence describe this use.

**Current behavior** — There are two separate gates, and they disagree:

1. The planner accepts a workflow node with a directory parameter. A test in `crates/thot-engine/src/planning/tests.rs:922–986` checks that the compiled node refers to a directory delivery.
2. Before execution, `require_dispatchable_interfaces` in `crates/thot-engine/src/planning/mod.rs:623–641` rejects the plan whenever its delivery catalogue contains any directory role. `crates/thot-engine/src/execution.rs:73` calls this check. So the instructor can validate and compile the project, but `thot run` stops before it allocates a guest. The same check is used while rebuilding provider configuration during recovery, so it blocks resuming that plan too.

The second gate checks the catalogue as a whole. It does not check whether a workflow node actually uses the directory. A project can therefore be rejected just for declaring an unused directory role.

**What exists so far** — Code for acquiring a local directory and binding it to an operation exists in `crates/thot-engine/src/sandbox_repository/on_demand.rs:974` and `crates/thot-engine/src/execution.rs:519,1544`. Sprint 4’s agent simulation starts with a directory already staged in the guest. That test proves the operation can use staged directory input. It does not pass through the production preflight that currently rejects the plan. These pieces have not yet demonstrated one complete project run.

**Implemented** — Planner validation already rejects directory assignments from Google Drive, directory bindings in shared input mode, and bindings whose operation parameter is not a directory. The frozen-plan preflight now applies the same checks to directory bindings actually used by workflow nodes, including local source identity. It no longer rejects a plan just because its delivery catalogue contains an unused directory role. Startup and provider configuration reconstruction during recovery both run this preflight before guest allocation.

**Evidence and remaining qualification** — The directory planner test now passes the compiled plan through production preflight and covers shared-mode and Google Drive source rejection plus acceptance of an unused directory role. Existing local archive, transfer protocol and isolated agent simulation evidence is recorded in [Sprint 4 evidence](sprint-4-external-evidence.md); it covers bounded archives, link rejection, verified extraction and an executable reading staged directory contents. Real KVM guest qualification, including interrupt/resume and cleanup after transfer, remains a release qualification task in C14. The documented support boundary remains local directories in transfer mode; Drive directory acquisition and artifact-to-input bindings remain unsupported.

### C02 · Allow selectors in assessment parameters

**Intended behavior** — In tests, checks and other assessment configuration, a professor may write a selector expression wherever a parameter value is accepted. A selector may read a frozen student property or a result from an earlier test, which lets the professor chain tests. The selector expression belongs to the assessment. Its selected result is a value. When Thot passes that result to a test executable, it is text, just like a literal CLI argument. Thot does not need to infer or declare the selected value's semantic type. The test parses the text as an integer, URL, regex, JSONPath or other value required by its operation.

**Implemented** — Standalone parameter planning no longer restricts student-property selectors by parameter name or declared semantic type. A `from_result` binding accepts one JSONPath or regex selector, and no longer requires selector values to match the operation parameter's declared semantic type. Result JSONPath can select one or several values; regex supports a whole match or a selected capture group. At runtime, student and prior-result selections become text before the operation receives its parameters. Repeated parameters preserve match order, while singular parameters reject multiple matches. Selector expressions are compiled and validated, including regex syntax and capture-group bounds.

For example, an earlier test can emit `{"host":"api.example.test"}`. A later test should be able to select `$.host` and pass `api.example.test` as a CLI value. Likewise, an assessment can select a student's `api_host` property and pass it to `base_url` or `allowed_hosts`. The HTTP operation remains responsible for parsing the URL and checking its host rules. Network policy and sandbox limits still apply. The selected text does not grant network access by itself.

**Assessment** — This model supports chaining and future professor-defined combinations without a list of parameter names. It also matches the standalone interface in [ADR 0016](../../decisions/0016-standalone-test-cli.md), where the agent passes named values to an executable. The operation contract still matters for CLI shape, repeated versus singular arguments, maximum bytes and required parameters. It need not declare which parameters may use selectors or the semantic type of selector output. A test that expects an integer parses and validates the text itself, then reports malformed input as an operation/input failure. Thot continues to validate the selector expression and resolve it only from the appropriate frozen student or prior committed result. Student-provided text is not spliced into or evaluated as assessment-authored selector syntax.

**Evidence and boundary** — Engine tests cover selector bindings into parameters named `regex`, `jsonpath` and `args`; text preservation for student properties and prior-result values; leading zeros; ordered repeated results; rejection of ambiguous singular results; regex captures; and missing-result policy. The operation contract still supplies CLI cardinality, requiredness and byte limits. The executable parses its received text. Evaluation check operands retain their separate grading semantics. Sandbox, process, network and host authorization stay independent of selectors.

### C03 · Treat activity fields as professor-defined student properties

**Definition** — Thot has a small set of reserved student fields for identity, such as student ID, name and email. Beyond those, property names and values belong to the professor's assessment or activity. Names such as `handtime_url`, `base_url`, `api_ip` and `expected_status` have no built-in meaning to Thot. They are ordinary custom properties. The assessment may select one and pass it to an operation. That operation can validate the received value for its own purpose, as described in C02.

**Implemented** — Roster compilation now preserves every custom property string exactly. It does not parse URLs or remove trailing slashes based on property names. Student-property selectors use the generic simple-name and bracket-key rules. `thot instance check` readiness reports only missing selected properties; it does not validate URL syntax or infer write destinations. Runtime binding passes custom values unchanged and applies optionality, requiredness and byte limits from the operation contract without `base_url` special cases. HTTP test binaries remain responsible for parsing their own URL parameters. Selector syntax, operation byte limits and sandbox network policy remain active.

**Evidence** — The HandTime planner test now compiles and freezes a trailing-slash URL property, a malformed unused `base_url` value and a custom property containing spaces without changing them. Execution tests verify malformed URL-like text and surrounding spaces pass through unchanged, while an absent optional property is omitted. Existing operation tests exercise HTTP parsing and network policy. A live student workflow that demonstrates one malformed selected URL failing only its dependent test remains part of C14 qualification.

### C04 · Publish reassessment consistently

**What reassessment does** — After a run is finished, `thot run checks` can apply the current assessment checks, marks and grades to the evidence already saved in that run. It does not execute tests again. This is useful when a professor corrects an evaluation rule and wants to update grades from the same observations.

**Original write order** — The command compiled candidate rules, replaced `snapshots/evaluation-plan.yaml`, then calculated and wrote each student's result separately. A failure during this sequence could leave mixed evaluation versions.

If the process stops after the plan is replaced but before all student results are replaced, the run directory can contain the new rules with old results for some students and new results for others. A later report may therefore present data from different reassessment attempts. The command could also fail while calculating or writing a later student's result, leaving earlier writes in place. The code checks digests and review compatibility, but those checks do not make the group of writes atomic. This is a failure-window identified by tracing the write order. No interruption was reproduced during this review.

**Implemented** — Reassessment now computes the complete candidate result set before writing it, checks student coverage and result identities, and stages the candidate plan and all student evaluations under `evaluation-revisions/<revision-id>/`. It publishes the new revision by atomically replacing `snapshots/evaluation-revision.yaml`. The engine and reporting reader load that pointer once per read and use only files from its revision. Previous revision files remain available. Existing runs without a pointer continue to read their prior `snapshots/evaluation-plan.yaml` and embedded student evaluations. The CLI uses this single `RunWriter::reevaluate` operation; it no longer updates the plan and students in separate calls. The execution plan, observations and attempts remain unchanged. Review writes update the active revision's student evaluation.

**Evidence** — Engine coverage verifies a reassessment publishes a complete revision, its pointer digest matches the staged plan, new grades use the new rules, and the frozen effective plan remains byte-for-byte unchanged. Reporting coverage verifies reports follow the active revision. Existing report and engine tests cover legacy runs without a pointer. Focused `thot-engine` and `thot-reporting` tests passed during implementation.

**Remaining qualification** — Add fault-injection coverage for a calculation failure after earlier students have been evaluated, partial staging/write failure, and report reads racing the pointer switch. Verify that every pre-switch failure leaves the old pointer and old results active, and that a post-switch report uses the complete new revision. Test incompatible reviewed-check rejection and compare attempt history and execution digest byte-for-byte. The publish boundary is one atomic pointer replacement; crash durability across power loss still depends on filesystem rename and directory-sync behavior and has not been qualified on supported deployment filesystems.

## Contract and reliability work

### C05 · Define one reassessment contract

Configuration and architecture previously disagreed about whether `thot run checks` used frozen or current evaluation rules. The intended behavior is to apply current assessment rules to committed observations. The command also used `prepare_run`, which validates the installed provider catalog and binaries even though reevaluation dispatches no test. That dependency made saved-evidence updates unavailable after provider packages were removed or upgraded.

**Implemented** — The CLI now calls `prepare_reevaluation`. It resolves the current project and instance inputs, compiles the workflow against operation contracts frozen in the run, and compiles current evaluation rules without loading the installed provider catalog, validating provider binaries, or resolving built-in preparation assets. `RunWriter::reevaluate` still rejects changed workflow nodes, roster, delivery assignments and provider identity before C04 publishes a revision. C04 also retains its reviewed-check compatibility guard. Configuration, architecture and domain-model documentation now state that current rules apply and identify the project/instance inputs that must remain available. Ordinary reporting continues to use only saved run data.

**Evidence** — `prepare_reevaluation` uses the saved operation map and then constructs a candidate containing current students, assignments, workflow nodes and evaluation rules. The existing compatibility check runs before revision staging. Focused provider-unavailable and changed-workflow integration coverage remains a release qualification; reporting's saved-run path does not resolve the live project. Compatibility for legacy v1 and current v2 run snapshots must be included in that qualification.

**Remaining qualification** — Demonstrate a rule-only reassessment with provider binaries/catalog entries unavailable, rejection of changed workflow/provider/roster/assignments before C04 publishes, ordinary report generation after removing the live project definition, and reassessment compatibility for v1 and v2 snapshots. Keep the selected project definition, instance/roster, effective settings sources and local delivery directories used to validate assignments available for reassessment.

### C06 · Replace diagnostic parsing with typed outcomes

Recovery and reporting previously inferred unavailable student input and external status hints from diagnostic wording. Retry budget recovery also counted every `platform_error`, and retry eligibility searched the diagnostic string for English transport messages and HTTP statuses.

**Implemented** — Attempts now persist an optional `reason_code` alongside the outcome and diagnostic. The engine classifies unavailable student bindings, retryable transport failures, confirmed non-delivery, reserved external statuses, test failures, infrastructure failures, timeouts, cancellations and interruptions. Recovery counts persisted retryable transport codes when calculating the remaining retry budget. Grading evidence carries reason codes, and reporting status, input markers, infrastructure projections and external-status hints consume them. `thot-core::run_files::legacy_reason_code` is the compatibility adapter for old records that do not contain a code. Unknown outcomes remain conservative.

**Evidence** — Workspace all-target compilation confirms the persisted record, evidence and reporting types agree. Existing run records deserialize with the optional field absent. The path for student-input classification no longer searches new records' diagnostic strings; only the legacy adapter contains that wording check.

**Remaining qualification** — The engine still converts transport diagnostics emitted by the current agent and delivery boundaries into `retryable_transport` through a centralized message adapter. Replace those remaining string inputs with typed I/O error kinds and transport status codes at their source. Demonstrate that changing diagnostic wording or locale leaves retries, resume, grades and statistics unchanged. Include a transport error whose text contains “student input”, missing input, confirmed non-delivery, a nonzero child exit and legacy evidence.

### C07 · Make roster selection and corrections consistent

Roster selection differed by command: discovery and preparation used `instances/<id>/students.csv`, while delivery guessing could fall back to `<project>/students.csv` without identifying the legacy case. Configuration also invited direct edits to generated assignments, which managed preparation later rejects.

**Implemented** — `thot-core::on_demand::roster::resolve_roster_csv` is the shared file selector for instance discovery, validation, preparation, input digests, offline planning and launch preparation. It prefers the instance-local CSV and rejects symlinks or non-regular roster files. Delivery guessing may use a project-root roster only when the caller explicitly selected an existing v1 instance and no instance-local CSV exists; it prints the selected legacy roster path. Launch does not regenerate a prepared v1 instance just because a project-root roster exists. Managed filtered guessing remains rejected and names `instance assign` as the correction path. Configuration now directs instructors to `instance assign` and `instance set`, and documents the fallback and filtered-guessing rules.

**Evidence** — The shared resolver is used by discovery, candidate preparation, preparation digests, launch preparation and delivery guessing. Managed overrides are reapplied by instance preparation, and `instance.yaml` edits remain protected by the generated-output digest. `cargo check --workspace --all-targets` passed after the changes.

**Remaining qualification** — Exercise instance-local and project-root rosters, a root-only roster with an explicitly selected v1 instance, inferred versus explicit selection, no roster, multiple cohorts, and manually edited managed output across list, prepare, preview, guess and launch. Confirm dry-run and validation leave no files, filtered managed guessing refuses without changing assignments, and `instance assign`/`instance set` corrections survive refresh. A project-root roster is intentionally not an automatic source for new or managed instances.

### C08 · Decide which target features belong in the release

**Decision implemented: ship the current subset and defer the five expansions below.** The configuration reference, architecture summary and requirements now describe the behavior enforced by the current planner. No release feature is advertised solely because its schema shape or legacy design document mentions it. Planner rejection remains the boundary for unsupported configuration.

| ID | Current release contract | Deferred expansion and evidence needed |
| --- | --- | --- |
| C08a | Exactly one platform per assessment. Multi-platform entries are rejected; same-assessment cross-platform references are not applicable. | Add per-platform settings and graphs, platform-scoped identities and sessions, and independent recovery. Prove observations cannot cross platform boundaries. |
| C08b | One student per assignment. The reserved `student_ids` form is rejected during planning. | Expand shared assignments into per-student references; prove independent leases, release, attribution and retry for at least two students, and reject duplicate role ownership. |
| C08c | `settings.language` accepts `en` only. CSV header aliases in English, Spanish and Catalan remain input parsing behavior, not UI localization. | Localize presentation after C06 while preserving raw observations and stable machine fields; validate all supported locales and examples. |
| C08d | Assessment YAML accepts only `reports.formats: [terminal]` and `reports.view: instructor`. CLI report flags independently provide terminal, CSV, YAML and JSON matrices/statistics, student and instructor PDFs, and Moodle CSV. HTML is unavailable. | Connect settings to report rendering; verify student redaction using synthetic students, and exercise each advertised format and projection before adding it to configuration. |
| C08e | `applicable_if` and `round_digits` are rejected during planning for checks, marks, rubrics and grades. | Test dependency cycles, false versus pending, excluded weights and ties-to-even across all evaluation levels before enabling either field. |

**Documentation changes** — `docs/configuration.md` now states accepted values and rejection/deferment in the schemas, settings, scoring, report and acceptance sections. Its locale examples use `en`. `docs/architecture.md`, `docs/requirements.md` and `docs/architecture-questions.md` distinguish current on-demand behavior from legacy/target descriptions. CLI report commands remain documented separately from assessment YAML options.

**Acceptance** — The documented settings match planner validation for all five rows. Deferred features are not presented as current guarantees. Existing CLI report commands remain available independently. This closes the release-scope decision; it does not implement the five expansions.

## Maintainability, efficiency and retirement

### C09 · Separate scheduling from operation-specific execution

`crates/thot-engine/src/execution.rs:61–1187` combines scheduling, retries, recovery, guest lifecycle, transfer, SDK Bash, standalone execution, evidence and persistence in one function. It repeatedly indexes untyped JSON. Lines 125–150 select the first libvirt import for recovery checks. Statistics operations are enumerated again at lines 195–204 and in `planning/workflow.rs:190`. Adding an operation can require synchronized edits in several stages.

**Change** — Decode supported plan versions once into typed execution inputs. Extract one attempt lifecycle with handlers for delivery, standalone and legacy SDK execution. Compile evidence dependencies and workspace ownership into the plan. Specify and validate import cardinality before relying on the first import. Keep cancellation, deadlines and durable commits in the shared scheduler.

**Accept when** recorded execution traces preserve attempt order, deadlines, cancellation, retry and release across both interfaces. A second import must either have unambiguous ownership or fail planning. A new results consumer should reuse the compiled dependency mechanism.

### C10 · Avoid repeated reads, copies and inventory scans

`native_module_offer` in `execution.rs:1229–1276` reads or deserializes, hashes and clones a blob for every node before deduplicating by digest. The SDK Bash branch reads it again at lines 559–579. For overrides, `apps/thot-cli/src/instance.rs:850–867,932–950` scans assignment resources, removes bindings across rows and searches for the student per correction. Many corrections can make this quadratic. These are source-level costs without measured runtime estimates.

**Change** — Group verified package identities within one offer, load each distinct package once, and move owned buffers into the map. Preserve per-node metadata, bounds and verification of distinct paths claiming the same digest. Index inventory and ownership by source/locator and student/role, apply changes, then serialize in deterministic order. Retain displaced rows for review.

**Accept when** instrumentation shows one read per identical package per offer for 100 repeated nodes. Reject mismatched bytes. Benchmark 100 and 1,000 synthetic corrections, record elapsed time and peak memory, and compare output with current matching, duplicate and displacement fixtures.

### C11 · Give limits a single owner

The protocol already declares `MAX_NATIVE_MODULE_BYTES` in `crates/thot-core/src/sandbox_protocol.rs:203`. The host offer at `execution.rs:1260` and guest staging at `apps/thot-alpine-agent/src/executor.rs:1083` repeat 32 MiB. The CLI launcher at `jobs.rs:221` and supervisor at `crates/thot-engine/src/control/agent.rs:115,248,394,436` use 30 seconds for different waits. [Plan 005](005-authorization-flow-plan.md) explicitly preserves the startup deadline.

**Change** — Reuse the protocol constant. Name startup, recovery and socket timeouts separately, share the startup value where semantics agree and inject a clock for tests. Keep the 30-second default. Expose a bounded host setting only if measured startup times justify it. Keep authorization expiry independent. Retain fixed protocol ceilings and public-address restrictions outside assessment control.

**Accept when** both peers agree at the byte limit and one byte over. Simulated slow startup, recovery and authorization expire independently. Older plans retain their behavior.

### C12 · Remove redundant CLI paths and isolate compatibility

- `apps/thot-cli/src/deliveries.rs:21,53–216` threads `acquire_lock` through several helpers. The production entry and test wrapper pass true. Remove the unused false branch and expose a single locked writer. Keep in-memory matching separate.
- `apps/thot-cli/src/jobs.rs:133` ignores `_verbose` and `_follow`. Callers pass false twice. `main.rs:23–57` aliases `log` to status without listing it in help. Remove unused parameters. Inventory scripts and document or deprecate the alias before removal. Split the compact command match and the dense `move_binding` closure into readable, tested functions.
- [ADR 0017](../../decisions/0017-automated-instance-preparation.md) requires v1, `group_id` and `--group` compatibility. [ADR 0016](../../decisions/0016-standalone-test-cli.md) preserves SDK recovery. Keep the guarded Bash branch at `execution.rs:529`, the legacy digest reader in `recovery.rs:171–193` and historical report adapters until a supported-version decision and rollback trial permit removal. Normalize at input boundaries and emit current schemas for new records.

**Accept when** help and command tests cover every retained spelling, concurrent writers still serialize, and current plus prior-version fixtures can be inspected and recovered under their declared contracts.

### C13 · Reconcile guidance and historical material

`AGENTS.md:5` still routes contributors to daemon/API crates outside the active workspace. `docs/README.md` calls instance preparation pending. [Plan 006](006-instance-flow-plan.md) records implementation for user testing and still describes a header existence check despite the current missing-input rule. [Tracking](tracking.md) skips Sprint 6–10 rows in the case 3 table and lacks a consolidated 004–006 record. `web/js/app.js` describes a future API and `runners/README.md` describes image definitions. Neither directory is an active Cargo member or identified as a shipped component in [deployment guidance](../../../deploy/ON_DEMAND.md).

**Change** — Update current entry points, add an evidence index with revision and environment, and mark superseded assertions in dated plans without rewriting old results. Check external references before moving unowned stubs to historical storage. Keep installer cleanup of retired services as upgrade behavior. Verify packaged contents independently of repository layout.

**Accept when** a contributor can follow the documented build and test paths from a clean checkout, every sprint links to its evidence or an explicit gap, and package inspection shows only intended runtime artifacts.

## C14 · Qualification and release evidence

Use the [Bash recovery record](recovery-qualification-evidence.md) as a regression baseline. [Sprint 12](sprint-12-release-evidence.md) qualified specific Alpine and Debian workflows. [Plan 006](006-instance-flow-plan.md) adds a direct-agent Bash run. These results belong to their recorded revisions. Rerun against the candidate archive and record revision, archive digest, host and guest versions, commands, run IDs, expected and actual outcomes, cleanup and evidence links. Use synthetic data and disposable services.

| Gate | Trial and required evidence |
| --- | --- |
| Supervision and approval | Install as documented, launch via the normal user service, approve and refuse in a terminal, redirect input, race an external decision, lose an acknowledgement and let approval expire. Assert one submission, no allocation before approval, durable decisions and service shutdown. [Plan 005](005-authorization-flow-plan.md) records helper coverage and a missing live trial. |
| Network and endpoints | Follow [plan 004](004-network-management-plan.md) on Alpine and Debian. Verify denied, isolated and user NAT modes, host veto, DHCP, DNS, frozen recovery and cleanup. Exercise HandTime reads and separately approved RoomBook writes on disposable public endpoints. Keep transport restrictions intact. |
| Intake and VM lifecycle | Run [case 002](002-ova-screening-kvm-debian_plan.md) with authorized read-only Drive access and a known disposable OVA. Verify disk inventory, nested BIOS/EFI capture, interruption, ownership-safe cleanup, saved artifacts, manual review and offline grades. Include C01 local tree transfer separately. |
| Distribution and rollback | Exercise each shipped package directly and through supported providers, including ignored namespace tests. Upgrade a prior supported SDK run, recover, compare reports, roll back and inspect again. Include C04 format compatibility. Check uninstall preserves evidence. |
| VirtualBox scope | [Sprint 11](sprint-11-virtualbox-evidence.md) leaves four operations unavailable. Keep them out of the shipped catalog and prove preflight rejection. Require a separate isolation decision and configured host qualification before advertising support. |

## Proposed sequence

| Stage | Work and suggested owner | Exit condition |
| --- | --- | --- |
| 0 · Scope and reproductions | C08a–e are deferred as documented; maintainer decides VirtualBox scope. CLI and engine contributors add failing boundary tests for remaining blockers. Start C13 and arrange C14 hosts. | Supported matrix, fixture inventory and expected failures recorded. |
| 1 · Correctness | C01–C05 implementation is complete; include C01 guest resume and cleanup, C04 fault-boundary, and C05 provider-unavailable and snapshot compatibility trials in C14. Contract maintainers implement C02 before C03. | Remaining blocker tests pass including fault cases. No migration of old evidence without a tested reader. |
| 2 · Consistency | Finish C06's typed transport classification. Include C07's cross-command roster qualification. Revisit C08c only if localization is approved as a future expansion. | Cross-command and saved-run behavior is qualified. Deferred features have explicit limitations. |
| 3 · Simplification | Use C09 characterization tests before extracting handlers. Measure C10, centralize C11 and simplify C12 in separate changes. Finish C13. | Identical evidence semantics, measured costs, updated help and documented compatibility window. |
| 4 · Candidate | Release maintainer runs C14 on the exact packaged revision. | Each advertised capability has linked passing evidence. Record exclusions, residual risks and sign-off below. |

For Rust changes run `make fmt`, `make lint` and `make test`. For release candidates also run `make build`, static guest builds and the packaging and catalog checks from Sprint 12. Schedule by dependencies above. Calendar estimates require the approved feature scope and host availability.

## Decision register

Mark one box per row. For C08 rows, approval means implement the expansion in this release. Deferral keeps the documented limitation. For rejected blockers, record the alternative or accepted risk before sign-off.

**December 2026, Sprint 9.** The comments of C01–C07 propose a mark and give its evidence. The boxes are empty because only the maintainer can sign them. C08 was decided earlier; its features are in [future ideas](../../future-ideas.md). C09–C14 continue in the [sprint plan](../../v1.0.0-sprint-plan.md).

| ID | Proposal | Approve | Reject | Defer | Comments, owner or evidence |
| --- | --- | :---: | :---: | :---: | --- |
| C01 | Local directory execution | [ ] | [ ] | [ ] | **Proposed: approve.** Tests: [folder used by a program](../../../crates/thot-engine/src/planning/tests.rs), [copy to the VM](../../../crates/thot-engine/src/execution/scheduler_tests.rs). Not tried with a real VM: include in C14 |
| C02 | Student binding policy | [ ] | [ ] | [ ] | **Proposed: approve.** Commit `aa73272`. Rule changed in Sprint 3: a test always runs, also without the value. Used by the [RoomBook](../../../examples/roombook/README.md) and HandTime examples |
| C03 | Generic roster and origin handling | [ ] | [ ] | [ ] | **Proposed: approve.** Commit `16595f7`. Tests: [any column is kept](../../../crates/thot-core/src/on_demand/roster.rs), [only the needed property is required](../../../apps/thot-cli/src/instance.rs) |
| C04 | Atomic reassessment | [ ] | [ ] | [ ] | **Proposed: approve.** Commit `db719f4`. Tests: [complete revision](../../../crates/thot-engine/src/grading/tests.rs), [reports use one revision](../../../crates/thot-reporting/tests/saved_run.rs). An interruption while publishing has no test of its own: include in C14 |
| C05 | Current rules over frozen evidence | [ ] | [ ] | [ ] | **Proposed: approve.** Commits `f460b21` and `c76abf3` (Sprint 4). Tests: [12 cases](../../../crates/thot-engine/src/planning/reevaluation/tests.rs) of accepted and refused changes, also after moving the project. Runs saved by earlier versions are refused on purpose |
| C06 | Typed failure reasons | [ ] | [ ] | [ ] | **Proposed: approve.** Commits `c5f12ce` and `cea18d7` (Sprint 6), which removed the remaining decisions based on message text |
| C07 | Roster selection and overrides | [ ] | [ ] | [ ] | **Proposed: approve.** Commit `50120a2`. Tests: [corrections survive and manual edits are refused](../../../apps/thot-cli/src/instance.rs), [selection and refresh](../../../apps/thot-cli/tests/instance_flow.rs) |
| C08a | Multiple platforms (defer expansion) | [ ] | [ ] | [x] | Current contract is exactly one platform. |
| C08b | Shared assignments (defer expansion) | [ ] | [ ] | [x] | Current contract is one student per assignment. |
| C08c | Localization (defer expansion) | [ ] | [ ] | [x] | Current language is English; CSV header aliases are separate. |
| C08d | Report formats and projections (defer expansion) | [ ] | [ ] | [x] | Configured output is terminal/instructor; CLI flags remain independent. |
| C08e | Conditional evaluation and rounding (defer expansion) | [ ] | [ ] | [x] | Both settings remain rejected by planning. |
| C09 | Scheduler and handlers | [ ] | [ ] | [ ] |  |
| C10 | Package and inventory efficiency | [ ] | [ ] | [ ] |  |
| C11 | Limits and deadlines | [ ] | [ ] | [ ] |  |
| C12 | CLI cleanup and compatibility | [ ] | [ ] | [ ] |  |
| C13 | Documentation and historical stubs | [ ] | [ ] | [ ] |  |
| C14 | Release qualification matrix | [ ] | [ ] | [ ] |  |

**Reviewer and date** ________________________________________

**Scope exclusions and residual risks** ________________________________________

**Additional comments** ________________________________________

**Candidate revision and evidence** ________________________________________

**Final disposition** [ ] Close approved scope  [ ] Keep open  [ ] Re-review after changes
