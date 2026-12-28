# On-demand architecture migration tracker

## Instance preparation

[Plan 006](006-instance-flow-plan.md) · [ADR 0017](../../decisions/0017-automated-instance-preparation.md) · Approved for implementation. Record code and qualification evidence per sprint.

| Sprint | Scope | Status |
| --- | --- | --- |
| 1 | Instance discovery and legacy selection | Implemented; focused discovery test passed |
| 2 | CSV import and roster-only preparation | Implemented locally; focused core tests passed |
| 3 | Frozen student JSONPath for execution and grading | Implemented locally; focused selector and grading checks passed |
| 4 | Local, Drive and mixed assignments | Implemented locally; deterministic matching, source precedence, CSV references, v2 instance loading and nested-local preparation integration covered by focused tests. See plan 006 for KVM and mocked Drive coverage. |
| 5 | Review, overrides and safe refresh | Implemented locally; commands, persistent corrections, digests, backups, manual-edit refusal, stale-override rollback, preview and lock tests pass. Crash and remote-source fault qualification remain open; see plan 006. |
| 6 | Automatic launch preparation and end-to-end qualification | Ready for user testing. CSV-only RoomBook validation, binding matrix, saved reports and isolated KVM Bash grades verified. See [qualification record](006-instance-flow-plan.md#user-test-qualification) for systemd and live service limits. |

[Case 1 · Bash division](#case-1-bash-division) · [Case 2 · OVA screening on KVM Debian](#case-2-ova-screening-on-kvm-debian) · [Case 3 · Complete test migration](003-complete-tests-migration.md)

## Case 1 Bash division

[Implementation plan](../migration-plan.md) • on-demand-arch • baseline 93d620d plus local examples/bash-hello-world • 2026-12-12

The 24 IDs cover the first use case only. Each ID maps to the work and acceptance criteria in the plan. Baseline dates record source inspection. End-to-end runtime qualification passed under X03 for this first use case; see [step 8 evidence](recovery-qualification-evidence.md). A dash means no recorded transition.

| ID | Component | Current | Missing | Partial | Implemented | Validated | Baseline evidence or gap |
| --- | --- | --- | --- | --- | --- | --- | --- |
| F01 | Local roster and originals | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Five instance files already match ADR 0015, resolution awaits validation |
| F02 | Assessment bindings | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Six intended criteria, miswired checks and escaped regex |
| F03 | Submission outcomes | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Duplicate 01 and 04, no verified grade matrix |
| C01 | V1 discovery and resolver | Validated | 2026-12-12 | — | 2026-12-12 | 2026-12-12 | Instance-relative source defaults missing |
| C02 | Release catalogs and profiles | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Native catalogue generator exists, required entries absent |
| C03 | Frozen compiler | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Freeze group and nested locators, enforce logical IDs |
| R01 | Run storage and preflight | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Atomic helpers and old result directories |
| R02 | Evidence and checkpoints | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Student persistence needs separate raw streams and v1 commits |
| L01 | CLI launch and inspection | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | jobs.rs directly invokes a worker |
| L02 | Local agent and ownership | Validated | 2026-12-12 | — | 2026-12-12 | 2026-12-12 | No target user supervisor or shared run lock |
| L03 | Engine executable and REST control | Validated | 2026-12-12 | — | 2026-12-12 | 2026-12-12 | No detached v1 authorization and completion protocol |
| P01 | Host readiness and baseline cache | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Image and preparation helpers assume existing host setup |
| P02 | Guest lifecycle and authentication | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Overlay and VSOCK code needs run ownership integration |
| E01 | Engine scheduling | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Student loop lives in provider |
| D01 | Acquire and host broker | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Extend direct-child lookup to confined nested paths and authenticated acquisition |
| D02 | Transfer and binding | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Verify isolated copies for repeated basenames |
| B01 | Native bash/run | Validated | 2026-12-12 | — | 2026-12-12 | 2026-12-12 | No Bash operation in native catalog |
| B02 | Raw capture and limits | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Executor and SDK have text-oriented capture |
| G01 | Exit and regex checks | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Current evaluator needs v1 evidence adapter |
| G02 | Rubric and final grade | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Existing arithmetic needs normalized v1 aggregation |
| G03 | Terminal instructor report | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Existing tables read prior result layout |
| X01 | Detached recovery and cleanup | Validated | 2026-12-12 | — | 2026-12-12 | 2026-12-12 | Frozen-plan recovery, actual transfer/Bash/agent loss, reboot, cancellation, stale metadata, exhausted budget and conservative cleanup passed |
| X02 | Installation and retirement | Validated | — | 2026-12-12 | 2026-12-12 | 2026-12-12 | Complete verified archive installed on a clean account; retired executables/services removed; legacy entry paths rejected; historical sources excluded |
| X03 | End-to-end qualification | Validated | 2026-12-12 | 2026-12-12 | 2026-12-12 | 2026-12-12 | Final cold/warm reference counts and grades, 27 real guest lifecycles, group/path isolation, history-preserving cleanup and reboot passed |

### Updating the record

Missing means the target capability is absent. Partial means reusable pieces exist with outstanding integration or corrections. Implemented means the full ID's changes are merged and build with focused checks passing. Validated means its plan acceptance cases passed with evidence on the required environment. A simulated provider cannot validate KVM behavior.

For every transition set Current and the corresponding latest date in YYYY-MM-DD. Append a history row with the commit and durable evidence reference, including host and run IDs for guest work. Preserve prior entries on regression, return the affected ID to Partial or Missing and describe the blocker. Update X03 when an earlier validation is invalidated. Keep original baseline observations intact.

| Date | ID | From | To | Revision and evidence |
| --- | --- | --- | --- | --- |
| 2026-12-12 | All | Unassessed | Per table | Static review of 93d620d and local fixture, see corresponding plan IDs |
| 2026-12-12 | F01, C01, C03, D01, D02, X03 | Per table | Unchanged | [ADR 0015](../../decisions/0015-instance-deliveries.md) supersedes the earlier requirement to flatten the fixture. Documentation decision only. |
| 2026-12-12 | F01–F03 | Partial | Validated | See the commit that adds this entry. On `thot-ondemand.lan`, a disposable Alpine KVM guest verified five input identities and produced 15 observations. The six checks yielded grades of 10, 9, 5, 8 and 0. [Guest evidence](grading-contract-evidence.md). Thot run IDs apply at step 8. |

At step 1, workspace testing was blocked. `make test` stops because the legacy Alpine test target includes the missing `docs/planning/20261206_complete_multiboot_usecase.md`. A retry excluding that target exposed CLI job API compile errors. A further reduced run encountered test-module dependency errors and exhausted local build space.

| 2026-12-12 | C01–C03 | Partial or Missing | Validated | See the commit adding this entry and [step 2 evidence](immutable-plan-evidence.md). Six compiler tests and the installed CLI on `thot-ondemand.lan` validate discovery, composition, contracts, frozen assignments and deterministic offline/startup plans. |

The CLI now compiles v1 projects through the engine planner. `thot run --plan` exercises the startup compiler and prints the frozen plan. Step 4 now supplies the supervisor and control boundary; provider dispatch remains assigned to steps 5 and 6. The retired CLI worker and standalone POC launcher have been removed from that entry path. Provider extraction and retirement of daemon dependencies remain assigned to P01 and X02.

| 2026-12-12 | R01–R02 | Partial | Validated | See the commit adding this entry and [step 3 evidence](persistence-evidence.md). Local library tests and host tests cover collision reservation, serialized durable commits, interruption boundaries, byte digests, reversible IDs, filesystem rejection and persisted validation failure. |

The on-demand CLI selects and inspects YAML under `runs/`. The host writer holds an exclusive advisory lock and acknowledges engine-owned state and attempt commands after durable publication. Step 4 connects that writer to the supervised local agent through its private command socket. Daemon-era repository consumers remain scheduled for provider extraction and distribution retirement under P01 and X02.

| 2026-12-12 | L01–L03 | Partial or Missing | Validated | See the commit adding this entry and [step 4 evidence](supervision-evidence.md). Systemd user-agent and engine tests on `thot-ondemand.lan` cover authentication, exact approval, timeout, cancellation, competing starts, client exit, same-engine reattachment, startup/engine loss and stale metadata. Terminal completion and lost acknowledgment use focused control tests; actual workflow completion remains assigned to X03. |

The step 4 revision reported the pending migrated Alpine provider and scheduler as a durable failure after reaching the dispatch boundary. Steps 5 and 6 now supply those components. Step 7 now supplies grading and instructor inspection. Resource-bearing recovery remains assigned to X01–X03.

| 2026-12-12 | P01–P02 | Partial | Validated | See the commit adding this entry and [step 5 evidence](provider-evidence.md). Actual unprivileged session guests on `thot-ondemand.lan` cover cold/warm caches, corruption quarantine/rebuild, no NIC, student isolation, native module negotiation and verified cleanup. Invalid compiled plans create zero guests. |

The engine executable injects the extracted provider through shared lifecycle contracts. Preparation uses offline image modification with host-fetched Alpine main-mirror packages. The agent durably acknowledges ownership intents and lifecycle updates. At the step 5 revision, the product reached provider preflight and recorded the pending scheduler as a durable failure. Step 6 now connects eligible workflow nodes to baseline and student-session creation.

| 2026-12-12 | E01, D01–D02, B01–B02 | Partial or Missing | Validated | See the commit adding this entry and [step 6 evidence](execution-evidence.md). The five-student Alpine run `run_20261212_131832_072` completed with 25 committed attempts. Native probes and separate fault runs cover binary capture, timeout, nonzero exits, missing work and inaccessible sources. Focused tests cover confined paths, acquisition identity/replay, rejected transfer publication and operational retries. |

The engine now runs all five ordered nodes per student and publishes durable observation evidence. Host acquisition uses only frozen assignments and retains staged copies. Fresh Alpine guests execute Bash through the native SDK, with separate raw streams, bounded capture and deadlines. Independent invocations continue after nonzero exits and timeouts. At step 6, workflow completion meant that observations were collected. Step 7 now persists evaluation and provides instructor reporting. X03 remains unvalidated until recovery, retirement and final end-to-end qualification are complete.

| 2026-12-12 | G01–G03 | Partial | Validated | See the commit adding this entry and [step 7 evidence](evaluation-evidence.md). Actual Alpine run `run_20261212_134638_711` produced 30 resolved checks and grades 10, 9, 5, 8 and 0. Reporting remained byte-identical with invalid live definition and the agent stopped. Focused tests cover pending propagation, scoring units and durable evaluation commits; the separate fault run covers missing work and operational pending. |

The engine evaluates frozen predicates against committed evidence and commits student evaluation through the local agent before terminal status. `thot report [RUN_ID]` reads snapshots and expedients directly, showing checks, rubric points, grades, progress, elapsed time and pending reasons. Confirmed missing submissions retain their identity and null grade. Infrastructure faults retain pending grades and visible status errors. At the step 7 revision, recovery, obsolete-path removal, distribution and final cold/warm qualification remained open under X01–X03; the step 8 record below closes them.

| 2026-12-12 | X01–X02, X03 | Missing or Partial | Implemented; X03 Partial | See the commit adding this entry. The migrated workspace passes formatting, Clippy, tests and release builds on `thot-ondemand.lan`. A clean ordinary-account installation completed smoke run `run_20261212_183830_655` with five nodes, six checks and grade 10. Full release and fault qualification remains open; this entry makes no recovery validation claim. |

| 2026-12-12 | X01–X03 | Implemented or Partial | Validated | Implementation `14f165c`, `67bbef3`, `e4c9155`; see the commit adding this entry and [step 8 evidence](recovery-qualification-evidence.md), with [machine-readable results](qualification-results.json). `thot-ondemand.lan` final cold `run_20261212_185308_830` and warm `run_20261212_185719_075` each passed 25 nodes, 15 Bash observations, 30 checks and grades 10/9/5/8/0. Actual fault, cross-group and path trials passed; reboot `run_20261212_191541_769` resumed the same frozen plan and finished at grade 10. All 27 final guest resources were removed, leases released, original hashes preserved, and the user service inactive. |

The first Bash/Alpine/local-file migration is qualified. `make fmt`, `make lint`, `make test`, release/static builds, generated-catalog verification and clean archive installation pass. Historical inspection remains independent of live definitions and services. The installer and active workspace ship only the on-demand path; independent historical source and deployment assets are retained under `retired/`. Deferred providers and configuration features remain outside this use case.


## Case 3 Complete test migration

| Sprint | Status | Baseline and evidence |
| --- | --- | --- |
| 1 · Contract and plans | Local planner validation | Started from `95aa43f`. See [Sprint 1 contract and planning evidence](sprint-1-contract-evidence.md) for the frozen schema, synthetic observations and remaining runtime work. Guest and VM qualification is tracked in the later sprints. |
| 2 · Process execution and evidence | Local agent simulation | See [Sprint 2 process evidence](sprint-2-process-evidence.md) for executable, stream, artifact and package validation. |
| 3 · Bash and delivery outcomes | Local planner, agent and saved-evidence validation | See [Sprint 3 Bash and delivery evidence](sprint-3-bash-evidence.md) for the execution, recovery and grading tests. |
| 4 · Project-defined external programs | Local planner, agent simulation and fixture checks | See [Sprint 4 external execution evidence](sprint-4-external-evidence.md). Acceptance covers file and local directory inputs, shell/Python/ELF launch, flags and repeated values, declared artifacts, missing interpreters, cancellation cleanup and external status 101. Real guest qualification is scheduled for Sprint 12. |
| 5 · Statistics, aggregation and CSV | Local unit, engine and standalone executable checks | See [Sprint 5 statistics evidence](sprint-5-statistics-evidence.md). The five operations use committed versioned results files, repeated selectors, staged CSV and source/process status separation. Real guest package qualification is scheduled for Sprint 12. |
| 11 · VirtualBox lifecycle and VM activity | Local simulated ownership/state checks and synthetic HTTP endpoint | See [Sprint 11 VirtualBox evidence](sprint-11-virtualbox-evidence.md). All four operations remain unavailable pending a qualified isolation boundary; no VirtualBox host was used. |
| 12 · Distribution, recovery and release | Local release checks and Alpine/Debian KVM smoke workflows | See [Sprint 12 release evidence](sprint-12-release-evidence.md). The 27-entry installed catalog and binary identities verified; full release closure remains open for Debian OVA/disk qualification, VirtualBox isolation and cross-version rollback. |
