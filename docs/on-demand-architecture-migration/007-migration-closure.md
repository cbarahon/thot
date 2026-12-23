# 007 · On-demand migration closure review

**2026-12-23 · Branch snapshot `72f55cd` · Proposed for review**

**Recommendation — keep migration closure open.** Preserve the qualified Bash baseline. Address four issues before widening release claims. A valid directory workflow cannot start, roster data can select policy parameters, an application-specific column can invalidate a cohort, and reassessment can leave results from different rule versions on disk.

This is a documentation-only review. All proposals await a decision. The [decision register](#decision-register) has one editable row per proposal. Approval authorizes the proposed scope only. Record implementation and evidence separately.

## Basis and limits

I used the [architecture](../architecture.md), [requirements](../requirements.md), [domain model](../domain-model.md), [configuration contract](../configuration.md), [ADRs](../decisions/README.md) and plans 001–006. I treated explicit later decisions as controlling during migration. Where sources disagree, the recommendation below identifies which behavior to preserve. A target feature can remain deferred if the release clearly states the limitation.

I traced selected paths in the active [Cargo workspace](../../Cargo.toml), operation contracts, CLI, planner, execution, persistence, recovery, reporting and packaging. Paths and line numbers below are repository-relative at the reviewed revision. Findings from source inspection describe reachable behavior or risks. Proposed acceptance tests are future work. This is a risk-based review, with limited coverage of individual measurement algorithms, provider image builders and installer scripts. Historical sources under `retired/` are excluded from product findings.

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

**Current implementation** — `crates/thot-engine/src/planning/workflow.rs:582–610` accepts student-property selectors for text, integer, Boolean and scalar parameters, then rejects selected parameter names such as `command`, `regex`, `query`, `method`, `path` and `args`. This name-based restriction prevents some professor-authored combinations and requires planner changes as operations are added. Student bindings also pass through typed conversion in `crates/thot-engine/src/execution.rs:1998–2060`. Separately, `from_result` bindings exist for earlier test outputs, but are checked against operation parameter types during planning. These mechanisms do not yet implement one consistent rule that selectors are assessment expressions and their selected values are text at the executable boundary.

For example, an earlier test can emit `{"host":"api.example.test"}`. A later test should be able to select `$.host` and pass `api.example.test` as a CLI value. Likewise, an assessment can select a student's `api_host` property and pass it to `base_url` or `allowed_hosts`. The HTTP operation remains responsible for parsing the URL and checking its host rules. Network policy and sandbox limits still apply. The selected text does not grant network access by itself.

**Assessment** — This model supports chaining and future professor-defined combinations without a list of parameter names. It also matches the standalone interface in [ADR 0016](../decisions/0016-standalone-test-cli.md), where the agent passes named values to an executable. The operation contract still matters for CLI shape, repeated versus singular arguments, maximum bytes and required parameters. It need not declare which parameters may use selectors or the semantic type of selector output. A test that expects an integer parses and validates the text itself, then reports malformed input as an operation/input failure. Thot continues to validate the selector expression and resolve it only from the appropriate frozen student or prior committed result. Student-provided text is not spliced into or evaluated as assessment-authored selector syntax.

**Recommendation** — Adopt this behavior for test parameters and result-dependent checks. Remove parameter-name restrictions on selector bindings and stop converting selected values to integer or Boolean in the engine before CLI dispatch. Resolve a selector to one text value for a singular argument, or an ordered list of text values for a repeated argument. Preserve the existing operation contract for argument cardinality, required fields and size limits. Keep check semantics clear: checks that compare observed values may resolve selector operands as text, while a test executable receives selector results as CLI text and owns operation-specific parsing. Keep sandbox, process, network and host authorization controls independent of selector binding.

**Acceptance checks** — Bind values from student properties and earlier test results into ordinary text parameters, integer-like parameters, `regex`, `jsonpath`, `base_url` and `allowed_hosts`. Verify each resolved value arrives at the executable unchanged as a CLI string, including leading zeros, spaces and selector-looking text. Test repeated results preserve order and singular selectors reject ambiguous multiple matches. Verify missing values and malformed selector expressions produce clear pending/planning diagnostics, while malformed operation values are reported by that test without stopping independent tests. Confirm network and process sandbox restrictions remain in force.

### C03 · Treat activity fields as professor-defined student properties

**Definition** — Thot has a small set of reserved student fields for identity, such as student ID, name and email. Beyond those, property names and values belong to the professor's assessment or activity. Names such as `handtime_url`, `base_url`, `api_ip` and `expected_status` have no built-in meaning to Thot. They are ordinary custom properties. The assessment may select one and pass it to an operation. That operation can validate the received value for its own purpose, as described in C02.

**Current implementation** — `crates/thot-engine/src/planning/inputs.rs:180–204` applies special URL parsing and trailing-slash removal to a student property named `handtime_url`. This can reject a roster even when the assessment never uses that property, and it can change the stored value. `crates/thot-core/src/on_demand/student.rs:38` has a special selector branch for the same name although generic property selection already exists. Elsewhere, CLI readiness in `apps/thot-cli/src/instance.rs:967` and binding resolution in `crates/thot-engine/src/execution.rs:2019–2034` infer special URL behavior from the operation parameter name `base_url`. The latter concerns an operation parameter rather than a student-property name, but it still embeds assumptions about a particular activity or operation into generic Thot code.

**Proposed change** — Remove application-specific property-name branches from roster import, selector resolution and generic readiness. Preserve custom property names and values as authored, without parsing, trimming or normalizing them. Select custom properties only through the assessment-authored selector. Let the receiving operation validate its own argument. If an operation needs an HTTP origin, its own contract and implementation should reject invalid input. Keep generic Thot protections such as selector syntax checks, argument size limits and sandbox network restrictions. Do not make a custom field globally required merely because one activity uses it.

**Acceptance checks** — Import unused custom fields named `handtime_url`, `base_url` and arbitrary names containing URL-like or malformed values without changing them or rejecting students. Select a value for an HTTP operation and verify that the operation reports an invalid URL for only the affected test, while independent work continues. Select the same property for a plain text operation and verify it is passed unchanged. Rename the property and repeat. Verify only reserved identity fields receive Thot-defined handling and saved historical snapshots remain readable.

### C04 · Publish reassessment consistently

**What reassessment does** — After a run is finished, `thot run checks` can apply the current assessment checks, marks and grades to the evidence already saved in that run. It does not execute tests again. This is useful when a professor corrects an evaluation rule and wants to update grades from the same observations.

**Current write order** — In `apps/thot-cli/src/jobs.rs:378–405`, the command first compiles the candidate rules and asks the run writer to replace `snapshots/evaluation-plan.yaml`. It then calculates each student's new evaluation and writes those evaluations one at a time. `crates/thot-engine/src/sandbox_repository/on_demand.rs:766–815` checks compatibility and reviewed checks before replacing the plan. `replace_evaluation` persists each student's result separately at lines 1306–1333.

If the process stops after the plan is replaced but before all student results are replaced, the run directory can contain the new rules with old results for some students and new results for others. A later report may therefore present data from different reassessment attempts. The command could also fail while calculating or writing a later student's result, leaving earlier writes in place. The code checks digests and review compatibility, but those checks do not make the group of writes atomic. This is a failure-window identified by tracing the write order. No interruption was reproduced during this review.

**Proposed change** — Treat one reassessment as a complete candidate update. First calculate results for every student without changing the currently visible run. Validate the candidate evaluation plan, its digest, every result's digest, and compatibility with saved reviews. Then stage the new plan and all results under one revision ID. Publish that revision with one durable switch, such as a small active-revision record. Reports should read that record once and use only files from that revision. Keep the previous revision until the new one is fully published and can be recovered. The execution plan, observations, attempts and original run identity must not change. Define how existing runs with the current snapshot layout are read and upgraded.

**Acceptance checks** — Inject interruption at three boundaries: before staging, after staging only some student files, and immediately after the active-revision switch. Before the switch, reports must continue to show the complete old evaluation. After the switch, they must show the complete new evaluation. No report may combine revisions. Test a calculation failure for a later student, a disk write failure, an incompatible reviewed check, and concurrent report reads. Rejected or interrupted reassessment must preserve previous grades, reviews and active plan. Confirm the execution digest and attempt history remain byte-for-byte unchanged.

## Contract and reliability work

### C05 · Define one reassessment contract

[Configuration](../configuration.md#L663) at line 663 promises frozen rules. [Architecture](../architecture.md) at line 175, the CLI and `crates/thot-engine/src/grading/tests.rs:266` allow new evaluation rules. The latter behavior is intentional. There is also a dependency mismatch. `prepare_run` in `planning/mod.rs:118–153` resolves the installed project and loads the catalog before the compatibility comparison at lines 315–336. Even though that comparison excludes platform binaries, missing installation inputs can block a saved-evidence update.

**Change** — Adopt the architecture behavior in help, examples and reference. Distinguish reading a report from changing grades. Compile current evaluation definitions against frozen operation contracts and compare execution-relevant project inputs without requiring the current provider installation. Keep rejection of changed workflow, roster, assignments and reviewed checks. Explain which project files must remain available.

**Accept when** a rule-only edit updates grades with provider assets unavailable, an ordinary report works without the live project definition, and incompatible edits fail before C04 publishes. Test v1 and v2 snapshots.

### C06 · Replace diagnostic parsing with typed outcomes

Recovery classifies an attempt using `contains("student input")` in `crates/thot-engine/src/execution.rs:158–171`. Reporting repeats that test in `crates/thot-reporting/src/{projection.rs:282,saved.rs:357,statistics.rs:447,534}`. Retry eligibility at `execution.rs:2743–2758` matches English I/O messages and HTTP status text. Rewording or translating a diagnostic can change failure counts or retry decisions.

**Change** — Persist a versioned reason code with the existing outcome and human diagnostic. Classify I/O kinds, transport statuses and unavailable student values at their origin. Centralize retry policy and pending-result mapping. Restrict text interpretation to an adapter for old records. Preserve unknown failures conservatively.

**Accept when** varying message text or locale leaves retries, resume, grades and statistics invariant. Include a transport error containing the words “student input”, missing data, confirmed non-delivery, a nonzero child exit and legacy evidence.

### C07 · Make roster selection and corrections consistent

The configuration table at line 60 retains a project CSV fallback. `apps/thot-cli/src/deliveries.rs:333–337` implements it. Discovery in `crates/thot-core/src/on_demand/mod.rs:239`, launch and preview in `jobs.rs:366,419`, and `instance.rs:688–703` depend on the instance CSV. Also, configuration lines 184–193 suggest directly editing assignments. Managed output explicitly rejects manual edits at `instance.rs:715–729`.

**Change** — Use one roster resolver for preparation, inventory, preview, digesting and launch. Limit the root fallback to explicitly selected legacy instances, with a diagnostic identifying the chosen file. Preserve prepared v1 instances without auto-overwriting them. Document corrections through `instance assign` and `instance set` for managed output. Document filtered guessing restrictions separately.

**Accept when** both CSVs, root-only legacy input, no CSV, multiple cohorts and manually edited output yield consistent decisions across commands. Dry runs leave no files. Corrections survive regeneration.

### C08 · Decide which target features belong in the release

The following are distinct scope decisions. I recommend documenting the current supported subset immediately and tracking expansions separately. Keep clear planner errors for unsupported values.

| ID | Contract and observed limit | Proposed completion test |
| --- | --- | --- |
| C08a | Configuration lines 429, 435 and 582–585 describe multiple platforms. `crates/thot-core/src/on_demand/mod.rs:124–126` requires exactly one. Settings and planner select index zero. | Compile per-platform settings and graphs, scope identities and sessions by platform, and recover two profiles independently without crossing observations. |
| C08b | Configuration line 527 defines shared `student_ids`. `crates/thot-engine/src/planning/inputs.rs:253` rejects them. | Expand a validated assignment into per-student references. Prove independent leases, release, attribution and retry for two students. Reject duplicate role ownership. |
| C08c | Configuration lines 440 and 691 offer English, Spanish and Catalan and use Spanish in the worked example. `crates/thot-core/src/on_demand/settings.rs:268` accepts only English. | After C06, localize presentation while preserving raw observations and stable machine fields. Compile the worked example in CI. |
| C08d | Configuration lines 678–679 offer six formats and three projections. `crates/thot-engine/src/planning/evaluation.rs:155–162` accepts only terminal and instructor in YAML. CLI export support is separate. | Connect supported settings to report rendering. Verify student redaction with two synthetic students before enabling that view. Exercise each documented format or mark it deferred. |
| C08e | Configuration lines 648–651 explicitly defer `applicable_if` and `round_digits`. `planning/evaluation.rs:599–604` rejects both as intended. | Keep deferred for this release. Before enabling, test dependency cycles, false versus pending, excluded weights and ties-to-even across marks, rubrics and grades. |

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
- [ADR 0017](../decisions/0017-automated-instance-preparation.md) requires v1, `group_id` and `--group` compatibility. [ADR 0016](../decisions/0016-standalone-test-cli.md) preserves SDK recovery. Keep the guarded Bash branch at `execution.rs:529`, the legacy digest reader in `recovery.rs:171–193` and historical report adapters until a supported-version decision and rollback trial permit removal. Normalize at input boundaries and emit current schemas for new records.

**Accept when** help and command tests cover every retained spelling, concurrent writers still serialize, and current plus prior-version fixtures can be inspected and recovered under their declared contracts.

### C13 · Reconcile guidance and historical material

`AGENTS.md:5` still routes contributors to daemon/API crates outside the active workspace. `docs/README.md` calls instance preparation pending. [Plan 006](006-instance-flow-plan.md) records implementation for user testing and still describes a header existence check despite the current missing-input rule. [Tracking](tracking.md) skips Sprint 6–10 rows in the case 3 table and lacks a consolidated 004–006 record. `web/js/app.js` describes a future API and `runners/README.md` describes image definitions. Neither directory is an active Cargo member or identified as a shipped component in [deployment guidance](../../deploy/ON_DEMAND.md).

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
| 0 · Scope and reproductions | Maintainer decides C05, C07, C08a–e and VirtualBox scope. CLI and engine contributors add failing boundary tests for remaining blockers. Start C13 and arrange C14 hosts. | Supported matrix, fixture inventory and expected failures recorded. |
| 1 · Correctness | C01 implementation is complete; include its guest resume and cleanup trial in C14. Contract maintainers implement C02 before C03. Persistence contributors design C04 against the C05 compatibility decision. | Remaining blocker tests pass including fault cases. No migration of old evidence without a tested reader. |
| 2 · Consistency | Complete C05–C07 and approved C08 items. Separate C06 reason codes from translated output before C08c. | Cross-command, saved-run and projection tests pass. Deferred features have explicit limitations. |
| 3 · Simplification | Use C09 characterization tests before extracting handlers. Measure C10, centralize C11 and simplify C12 in separate changes. Finish C13. | Identical evidence semantics, measured costs, updated help and documented compatibility window. |
| 4 · Candidate | Release maintainer runs C14 on the exact packaged revision. | Each advertised capability has linked passing evidence. Record exclusions, residual risks and sign-off below. |

For Rust changes run `make fmt`, `make lint` and `make test`. For release candidates also run `make build`, static guest builds and the packaging and catalog checks from Sprint 12. Schedule by dependencies above. Calendar estimates require the approved feature scope and host availability.

## Decision register

Mark one box per row. For C08 rows, approval means implement the expansion in this release. Deferral keeps the documented limitation. For rejected blockers, record the alternative or accepted risk before sign-off.

| ID | Proposal | Approve | Reject | Defer | Comments, owner or evidence |
| --- | --- | :---: | :---: | :---: | --- |
| C01 | Local directory execution | [ ] | [ ] | [ ] |  |
| C02 | Student binding policy | [ ] | [ ] | [ ] |  |
| C03 | Generic roster and origin handling | [ ] | [ ] | [ ] |  |
| C04 | Atomic reassessment | [ ] | [ ] | [ ] |  |
| C05 | Current rules over frozen evidence | [ ] | [ ] | [ ] |  |
| C06 | Typed failure reasons | [ ] | [ ] | [ ] |  |
| C07 | Roster selection and overrides | [ ] | [ ] | [ ] |  |
| C08a | Multiple platforms | [ ] | [ ] | [ ] |  |
| C08b | Shared assignments | [ ] | [ ] | [ ] |  |
| C08c | Localization | [ ] | [ ] | [ ] |  |
| C08d | Report formats and projections | [ ] | [ ] | [ ] |  |
| C08e | Conditional evaluation and rounding | [ ] | [ ] | [ ] |  |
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
