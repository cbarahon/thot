# On-demand architecture review and POC decision record

> This historical review predates the [use-case plan](on-demand-architecture-migration/migration-plan.md). References to numbered gaps and phases describe the retired schedule.

**Conclusion.** The redesign has a coherent unit of work: a professor selects a group, an engine freezes its assessment, a disposable guest produces observations, and the professor can inspect the resulting files after the engine exits. The main obstacle to a first implementation is disagreement about what those files and their states mean at the boundaries between components. A second obstacle is that the migration plan puts real multiboot and Drive qualification ahead of exercising this basic path.

**Decision requested.** Approve one local, sequential assessment as the first vertical slice. Settle the seven points below before starting it. Several have an answer already recorded in a later decision and need the conflicting text reconciled. The remaining items can have a named owner and a future trigger. A successful POC would establish a path from project to evidence on one workstation. Production recovery, additional providers and large-submission qualification each need separate evidence.

**Review scope.** This is a review of the working-tree documentation: the index, requirements, domain model, architecture, questions and policies, migration plan, development and operations reference, all fourteen ADRs and their index, and all six guides. Statements about current behavior and prior qualification below are attributed to those documents. No host or implementation qualification was performed for this review.

## How to close the review

Use the IDs in comments and planning issues. In each entry replace *Open* with *Accepted*, *Revised* or *Deferred*. Record the owner, decision and date, plus the document changed or the reason for deferral. For a deferred item give a trigger for reopening it. The architect owns consistency of the resulting documentation. The professor owns assessment policy, the runner maintainer owns execution semantics, and the operator owns host qualification. These are suggested roles for assigning the work.

## Decisions needed to start the POC

### P1. Choose the smallest run that exercises the redesign

Migration phases 1–4 postpone the first target-layout assessment until after unrelated work on PDF fonts, instructor reviews, Drive, multiboot, caching and recovery. Implementing the phases literally would test the interaction between the new loader, provider and assessment model very late. The published lifecycle result used an 8.49 GB OVA and left under 2 GiB free on the test host. It establishes little about an ordinary user starting the new engine. [Migration phases](on-demand-architecture-migration/migration-plan.md) · [Qualification record](requirements.md#53-current-implementation-and-qualification-status) · [OVA guide](guides/ova-screening.md)

**Proposal.** One CLI, one user service, one engine, one group, one KVM provider, one instructor-supplied observation test and one small local text submission per assigned student. Use one check, a mark equal to that check, a one-item rubric and a grade equal to the rubric. Run students sequentially. Inspect an instructor result from disk. Exercise the actual process, guest and data boundaries. Defer GUI, remote sources, nested VMs, multiple providers, shared caches across projects, general formula support, reviews and signed exports. Keep existing project entry points available. The acceptance cases below define the finish line.

**Record P1** — Open · Owner: ___ · Decision/date: ___ · Comments or changes: ___

### P2. Give the implementer one target project and one identity per input

The closed policies specify three v1 filenames and schema identifiers. The only worked authoring example is a flat v4 project. The migration plan calls for a compatibility loader, while the discovery policy keeps older formats behind their own entry points. A v4 example also accepts a selector with no matches and lets the test report missing input. The target parameter policy rejects missing required values before dispatch. A migrated project could consequently change a student's result merely by changing loaders. [Project and parameter policies](architecture-questions.md#closed-implementation-policies) · [Project authoring](guides/creating_project.md) · [Migration gaps 2 and 3](on-demand-architecture-migration/migration-plan.md)

**Proposal.** Approve a worked v1 fixture in the domain model before implementing its loader. Use the existing three version IDs and default paths. Put a platform, ordered acquisition and observation nodes, and evaluation in the definition. Put the roster and a logical delivery ID mapped to a local source locator in the instance. Use the logical ID in the prerequisite. Bind a verified file only after that prerequisite passes. Distinguish an invalid definition (unknown ID) from a valid assignment whose file is absent. Start with one student per assignment and one file per recipient. Leave group assignments and conversion behind the existing workflows for this slice. Close when an author can identify where each value belongs and a developer can derive the same plan from the fixture.

**Record P2** — Open · Owner: ___ · Decision/date: ___ · Comments or fixture link: ___

### P3. Assign one owner to each copy and define when it disappears

[ADR 0015](decisions/0015-instance-deliveries.md) resolves ownership. Originals live in each instance. Only verified acquisition of an assigned logical delivery satisfies a prerequisite. Leases and cleanup apply to working copies.

**Proposal.** Apply ADR 0011. The acquisition node asks the engine to authorize the assigned source and the local agent to copy it to run/student staging. Publish availability only after the copy and digest are complete. Use explicit transfer to the guest. The guest clone owns its disposable copy. Omit the optional release node in the first fixture and demonstrate explicit cleanup after the run. The durable acquisition record survives cleanup. Sequential execution with private staging needs no reference counts on originals. Close with an agreed ownership/retention rule for success, failure and cancellation.

**Record P3** — Ownership decided on 2026-12-12. Verify retention and isolation under [X03](on-demand-architecture-migration/migration-plan.md).

### P4. Agree what the professor sees for each failure

The domain taxonomy omits invalid content from delivery availability, although requirements distinguish it. The intake guide says unmatched filters earn zero, the professor guide calls for review, and target policy leaves the choice to the project. A generic nonzero exit cannot distinguish invalid student work from a failed transfer. Even a failed JSON decode can reflect Thot truncating an otherwise valid stream. These distinctions affect grades. [Domain state taxonomy](domain-model.md#4-execution-and-availability-state-taxonomy) · [Requirements §§3.4–3.5 and 4.3](requirements.md) · [Delivery filters](guides/delivery-agents.md#filter-deliveries-for-a-test) · [Current check behavior](guides/creating_project.md#evaluation) · [ADR 0003](decisions/0003-separate-observation-from-assessment.md)

**Proposed fixture policy.** Keep delivery state, test outcome and evaluation value separate. Decide the following examples before implementing the evaluator. An acquisition attempt supplies a reason as well as a status.

| Situation | Evidence and evaluation visible to the professor |
| --- | --- |
| Verified file, observation meets or fails a criterion | Preserve the observation in both cases. The check yields 1 or 0 respectively. |
| Assigned file confirmed absent | Record missing submission and skip the dependent test. The fixture leaves the grade unset with a missing-work reason. |
| Submission present but invalid for its declared format | Preserve its digest and validation finding. Apply an explicit content criterion if configured. |
| Source unreadable, guest unavailable or transfer digest mismatch | Record the operational failure and affected node. Dependent grade stays pending. Independent students continue. |
| Timeout or truncated stream needed by a check | Preserve timing or truncation evidence. Leave the affected criterion pending for this fixture. |

Close with an agreed vocabulary and a terminal run status for a finished roster containing pending grades. **Suggested convention:** `completed` with reported student-level issues when all eligible work was processed, `failed` when the controller could not finish. An instructor should be able to tell the two cases apart without opening a guest log.

**Record P4** — Open · Owner: ___ · Decision/date: ___ · Comments or alternative outcomes: ___

### P5. Use one launch protocol and distinguish cancellation from failure

Migration gap 1 and phase 3 offer stdio, Unix socket or HTTP for frontend control. ADR 0014 and the closed policies already select agent-supervised launch and authenticated loopback REST polling. Requirements §3.3 assigns supervision to launchers, although the launcher may exit. ADR 0014 describes a timeout as cancelling the run, while the protocol specifies terminal `failed` on timeout and `cancelled` on refusal. The domain model combines run and expedient states and omits the authorization transition. Clients cannot infer a stable status from these texts. [ADR 0014](decisions/0014-detached-run-supervision-and-recovery.md) · [Run protocol](architecture-questions.md#closed-implementation-policies) · [Domain states](domain-model.md#4-execution-and-availability-state-taxonomy) · [Architecture workflow](architecture.md#4-run-workflow)

**Proposal.** Use the closed protocol. The CLI starts the agent, the agent owns the engine process, and the engine owns assessment progress. Keep frontend REST, the private bootstrap channel and the guest channel distinct. Persist terminal status before acknowledgment. A later CLI reads terminal results from the run directory. To demonstrate detach and single-run locking, close the first CLI while running, inspect with a second CLI, and attempt a competing launch. Exercise explicit cancellation separately. This fixture uses no risk-bearing operation. Defer an interactive approval demonstration until such a platform is introduced, while rejecting unsupported operations during validation.

**Record P5** — Open · Owner: ___ · Decision/date: ___ · Comments: ___

### P6. Establish which state readers can trust after interruption

The engine persists observations, yet several descriptions have the local agent temporarily change file permissions to update run files. Atomic replacement of one YAML file cannot commit an artifact, an expedient and a run summary together. A reader or a restarted engine could see completion before evidence exists. “Immutable runs” also includes removable runtime and later review updates. [Architecture §§2–4](architecture.md) · [Durability requirements](requirements.md#43-reliability-failure-distinction-and-historical-integrity) · [Project storage model](domain-model.md#12-runtime-artifacts-and-shared-assets)

**Proposal.** Give the engine sole responsibility for committing assessment progress. The broker owns temporary downloads and reports verified outcomes to it. Publish artifacts first, then atomically replace the student checkpoint referencing them, then derive run progress. Treat unreferenced partial artifacts as incomplete attempts. Preserve original IDs in summaries and reserve run-level names such as `runtime` when encoding student paths. Terminal snapshots and observations are historical evidence. Staging and overlays remain disposable, and future reviews can be separate revisions. For the POC, agree to detect an interruption and retain the last committed evidence for inspection. Automatic replay is a subsequent milestone under ADR 0014.

**Record P6** — Open · Owner: ___ · Decision/date: ___ · Comments or checkpoint example: ___

### P7. Name the host and the qualification boundary

The professor and operations guides qualify the system libvirt connection, system storage and group setup. The target asks for user-scoped virtualization and run-local writable disks. ADR 0002 still lists the current system groups as a consequence. Documented multiboot, OCR and VM lifecycle successes do not establish that the target session can boot a guest, authenticate the agent, transfer a file and clean up without elevated access. [Host setup](development-and-operations.md#22-kvm--libvirt-host-setup-for-thot-run) · [ADR 0002](decisions/0002-userspace-first-and-sandbox-isolation.md) · [Migration gap 5](on-demand-architecture-migration/migration-plan.md) · [Storage decision](decisions/0012-project-local-runtime-and-shared-caches.md)

**Proposal.** Choose one x86-64 Linux workstation with systemd user services, a supported local project filesystem, KVM and session libvirt. Use Alpine, one prepared credential-free base and VSOCK transfer. Choose an explicit student-phase network restriction for this local fixture. Record host, image version, connection URI and available disk/RAM. First engineering task: create a run-owned overlay, start one guest, exchange a small file and digest, and remove only owned resources. If it fails, record the operation, error and host constraint before considering a provider change. A simulated provider can exercise the planner while this is investigated, but only the real-host run closes the provider milestone.

**Record P7** — Open · Owner: ___ · Decision/date: ___ · Named host/operator or provisioning issue: ___

## Decisions that can wait

Each row names the point at which deferral becomes expensive. Closing this review only requires agreement on the trigger and ownership for these rows.

| ID and trigger | Finding and recommended disposition | Status · owner · decision/date · comments |
| --- | --- | --- |
| D1 · Before automatic reboot recovery | The active lock, token and process metadata are in the ephemeral runtime directory. After reboot, the agent needs durable information to locate the active project, potentially on an unavailable mount. Keep a private user-level pointer to the project and run, verify the project checkpoint on restart, and specify how to surface an unavailable project. Test same-boot reattachment, reboot, and a crash between terminal commit and acknowledgment separately. [ADR 0014](decisions/0014-detached-run-supervision-and-recovery.md) · [Storage locations](domain-model.md#12-runtime-artifacts-and-shared-assets) | Open · ___ · ___ · ___ |
| D2 · Before replaying a stateful guest workflow | Repeating just the interrupted node assumes earlier guest state still exists. Import, start and boot capture may depend on a domain, disk or artifact lost with the guest. Idempotency alone cannot reconstruct it. Identify which earlier inputs and guest state survive, then choose the replay boundary. An initial option is to recreate the student's sandbox and replay its declared retry-safe preparation and prerequisites. Record attempts separately and define operator handling for external side effects. [Boot capture decision](decisions/0009-multiboot-boot-capture-and-deferred-bindings.md) · [Recovery policy](decisions/0014-detached-run-supervision-and-recovery.md) | Open · ___ · ___ · ___ |
| D3 · Before enabling guest acquisition with credentials | ADR 0013 accepts a raw provider token retained in a private template inherited by every clone. The Drive guides describe host-only tokens and ADR 0005 describes account-wide read access. Per-run approval leaves the cached copy in place afterwards. The POC can use the default host broker throughout. Require a concrete guest-only use case before building this option. If retained, specify token type, rotation, revocation, lease/cleanup and exclusion from archives, and qualify them with a test account. Dropping the option would amend ADR 0013. [Acquisition decision](decisions/0013-acquisition-boundary-and-risk-authorization.md) · [OAuth decision](decisions/0005-google-drive-desktop-oauth-readonly.md) · [Drive pilot checks](guides/google-drive-developer.md#pilot-acceptance-checks) | Open · ___ · ___ · ___ |
| D4 · Before a second source or cross-platform consumer | The requirements ask every acquisition test to list all submissions, even for direct URLs, individual transfer locators and archive extraction. Independent assignment tools need inventory without starting a guest. Reuse host-side discovery for enumerable sources, allow explicit locators for others, and model extraction as processing an acquired input. This requires revising the universal list requirement. For cross-platform files, identify the host publisher and dependency ordering before adding guest-read-only shares. [Intake requirements](requirements.md#32-deliverable-lifecycle-and-intake) · [Sharing policy](architecture-questions.md#decided) | Open · ___ · ___ · ___ |
| D5 · Before large deliveries, writable exchanges or parallel students | Limits on individual transfers and captured streams do not bound accumulated staging, overlays, expanded archives or processed YAML. Retention until explicit cleanup can grow with the whole roster, even sequentially. Document peak storage for a representative large run, specify behavior on disk exhaustion, and qualify in-run limits before offering writable virtiofs. Keep the POC on small fixtures with bounded transfers. [Resource requirements](requirements.md#41-resource-efficiency-and-workstation-suitability) · [Operations limits](development-and-operations.md#31-sandbox-project-configuration-configurationthotyaml) | Open · ___ · ___ · ___ |
| D6 · Before extending catalogs and reporting | Packaged native modules already declare parameters, outputs and binary digests. The target adds versioned platform and operation catalogs, risk predicates and evaluation semantics. Maintain one declaration per operation and derive release catalogs from it. Separate native JSON ABI events from captured test stdout, which can be plain text or structured data. Before adding archives, identify portable evidence, excluded runtime/secrets, and how signed historical evidence relates to later review revisions. [Module author guide](guides/module-developer.md) · [Catalog policy](architecture-questions.md#closed-implementation-policies) · [Report baseline](decisions/0010-native-daemon-runs-on-shared-runner.md) | Open · ___ · ___ · ___ |
| D7 · Before publishing revised guides | The ADR index labels 0001–0003 implementation-specific although their decisions underpin the target. The questions page mixes decided policy with unresolved risks. The delivery guide mixes earlier selector behavior with current v4 instructions and a zero-grade example with target grading policy. Label contracts by scope and link each decided policy to one owning document. Keep installation commands and legacy behavior in the practical guides. Use the migration plan to track delivered and qualified milestones separately. [ADR index](decisions/README.md) · [Policy inventory](architecture-questions.md) · [Delivery guide](guides/delivery-agents.md) · [Professor workflow](guides/professor.md) | Open · ___ · ___ · ___ |

## Implementation order and evidence of completion

| Order | Work and accountable role | Observable result |
| --- | --- | --- |
| 1 | Architect and professor close P1–P7, attach the v1 fixture and agree its expected results. Operator identifies the host. | One project and expected expedients can be reviewed on paper. Every deferred point has an owner and trigger. This is the gate to **start implementation**. |
| 2 | Operator and provider maintainer run the P7 host check. In parallel, engine maintainer compiles and validates the fixture. | A real guest can receive a verified input. The loader selects the correct instance, freezes the effective definition and rejects an unknown prerequisite before starting a guest. |
| 3 | Runner maintainer connects CLI, agent, engine, acquisition, guest test and evaluator. | A synthetic student with a matching file receives the expected grade. A second student's confirmed absence takes the chosen missing-work path. A separate unreadable-source trial yields a pending result with a diagnostic. In all cases the original files remain intact. |
| 4 | Professor and operator inspect a detached run, a cancelled run and an interrupted attempt. | A second launch identifies the active run. Inspection after engine exit shows separate raw streams, digest, checkpoint and grade reason. Cancellation preserves completed evidence and staging. Explicit cleanup removes verified run-owned staging and disposable resources. Later definition edits leave the earlier evidence readable. |

Record the POC outcome here when those trials have been run: **host and fixture revision** ___ · **results/evidence** ___ · **remaining limitations** ___ · **decision on the next migration increment** ___.
