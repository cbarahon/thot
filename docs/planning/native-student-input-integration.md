# Finish the native test and student input integration

## Scope and review

Use main at `cf44c15` as the implementation baseline and the native test branch at `e652729` as the source for the module planner, launcher, scheduler and grading changes. This plan supersedes the compatibility proposals in the [integration decision report](native-module-integration-decisions.md). The [student input plan](student-inputs-virtiofs-migration.md) defines file exchange and student context. The [native test sprint plan](native-test-migration.md) and the engine dispatch inventory in `crates/thot-engine/src/tests/mod.rs` define the migration scope.

| Previous integration choice | Decision for the first production release |
|---|---|
| Keep main’s immutable acquisition, student context, artifact ingestion and daemon run index | Correct. Build module invocation on these facilities. Keep the engine responsible for durable evidence and grades. |
| Ship several module families on main and leave CSV unpublished | A sound intermediate step. Make inputs and prior-result selection operation-specific so instructor CSV can run as the first test. Packaging alone does not qualify a family. |
| Expose the strict parser and observation evaluator as libraries | Incomplete. Connect them to the shared project loader, scheduler and grader. Remove the competing grammar, including redundant test-level expectations. |
| Keep two launch interfaces and consider older agent support | Adopt one named-argument executable interface and one host/agent protocol. Bring main’s output contract into both. Reject mismatches at startup. Ship runner, agent, SDK and catalogue together. |
| Keep virtiofs opt-in | Appropriate during qualification. Make virtiofs the only file exchange in the release. A mount failure must stop the affected work. |
| Preserve the legacy VM Activity worker, HTTP VirtualBox service and aliases | Migrate their consumers before deletion. Libvirt aliases invoke libvirt and do not establish VirtualBox parity. Convert examples to canonical operation names. Identify any genuinely required VirtualBox-specific behavior before declaring coverage. |
| Keep main’s API and add validation and spelling aliases | Use the indexed run API and shared validator. Pick one request spelling, update CLI and examples together, and delete the alias. A compatibility window, historical report decoder and offline project converter are unnecessary. |

## Ordered work packages

### 1. Inventory operations and freeze the authoring contract
See the [authoring contract](native-authoring-contract.md) and [operation inventory](native-operation-inventory.md) for the work package 1 deliverables.

- Enumerate every registered engine handler, extern program and installed module. For each, record consumers (including bundled project archives), parameters, input source, prior results, observation, grade rule, required tools and supported provider. Track a fixture and qualification result per row. Distinguish similarly named aggregation tests and rubric checks.
- Define one concise declaration with an ID, one builtin or extern reference and only the arguments or scheduling conditions the author needs. Put types, cardinality, defaults, capabilities and output roles in the operation definition. Retain explicit distinctions for literals and queries where a value would otherwise be ambiguous.
- Use one student view for standard fields, arbitrary CSV headers and assigned resources. Define collision precedence, empty values, multiple matches and ordering in the binding contract. Exercise OVA and PDF file bindings alongside URL and GitHub account scalars for the same student. These are binding fixtures, not a requirement to build new assessment families.
- **Gate:** Review a minimal mixed project and its effective plan. It should need no transport fields, guest paths, repeated type declarations or test-level grade rules.

### 2. Connect one planner and bind per test and student

- Combine the branch declaration and requirement compiler with main’s parameter specs. Resolve builtin manifests and instructor externs within their allowed roots, seal executable identity and arguments, and reject unsupported operations and capabilities before launch. Make CLI validation, daemon submission and execution use the same plan.
- Separate project validation from per-student binding. Resolve JSONPath against the individual student before scheduling that unit. Report student, test and parameter for missing, ambiguous or ill-typed values without dumping private roster fields. Acquire only selected files or directories on the host. Pass scalars directly without a file lease or implicit network access.
- **Gate:** Compare CLI and daemon plans. Run two tests selecting different resources for the same student and the same test for two students. Cover custom columns, lists, missing files, literal values and a scalar-only unit.

### 3. Unify module launch and file exchange

- Assign one fresh wire version for the combined handshake and one executable ABI identifier for the combined SDK. Update shared types, catalogue generator, host runner, agent and every packaged binary together. Check target, digest, ABI, capabilities and mount readiness before invoking a sealed operation.
- Pass typed values as named arguments and bounded execution context through stdin. Keep observations and diagnostic streams bounded. Carry declared output roles, limits and manifests through this interface. Apply the same sealing and evidence rules to externs.
- Project selected immutable leases into a read-only virtiofs input tree per unit. Preserve filenames needed by inspection tools. Publish files through a separate quota-limited writable share. Keep vsock for control, module installation, observations, manifests and durable acknowledgements. Verify paths, sizes and hashes before host commit and acknowledgement.
- **Gate:** Exercise missing mounts, wrong versions, tampered binaries, cancelled units, invalid output paths and acknowledgement loss. Verify retry idempotence, cross-unit isolation, lease release and scalar-only execution. Demonstrate that deliverable bytes never travel in vsock file chunks.

### 4. Finish the legacy operation inventory

| Family | Implementation and evidence required |
|---|---|
| Statistics, select and join | Bind prior rows for the current unit. Check ordering, missing fields and group membership against fixture observations. |
| CSV import | Declare instructor file input on the individual operation, enforce instructor-root containment, project the file read-only and test typed rows with no preceding test. |
| Disk inspection | Run each libguestfs operation against representative projected images, including Tiny Core. Distinguish missing tools from a negative observation. |
| VM lifecycle | Run import, start, stop and destroy with clone-scoped ownership. Check timeout, cancellation and orphan cleanup. Compare the inventory’s required guest behavior before removing the VirtualBox service. |
| Network and SSH | Qualify a provider with explicitly authorized access to a fixture service. Check offline refusal, host-key handling and credential redaction. URL and account values confer no network permission. |
| Externs | Convert instructor scripts and binaries to sealed sandbox invocation. Compare observations, streams and artifacts and reject out-of-root executables. |

Close any additional rows discovered in step 1 with a migrated consumer and fixture. A missing provider or tool leaves the row open.

### 5. Switch scheduling, grading and user entry points

- Schedule from recorded observations, with explicit handling for missing evidence, dependency cycles and infrastructure errors. Move points into checks and rubrics. Verify a nonzero process exit can earn credit and missing evidence stays pending.
- Persist the effective plan, observations, input provenance, artifacts and grade decisions using main’s indexed runs. Compare live, restarted and regraded results produced under the new contract. Verify instructor, student and export views enforce visibility rules.
- Convert every shipped project, archive, CLI template and daemon example. Route VM Activity consumers through the shared planner and worker. Remove old dispatch, test-level expectations, HTTP-agent service and install entries, spelling and operation aliases, obsolete protocol decoders and deliverable chunk fallback. Preserve delivery-provider acquisition and unrelated VM preparation.
- **Gate:** Validate all shipped projects from a clean installation. Run one mixed builtin/extern project from CLI and daemon. Compare evidence and grades, fetch a verified artifact by run ID and verify cleanup after interruption.

### 6. Qualify and release as one distribution

- Extend distribution verification to compare installed bytes, digest, target, named-argument ABI, operation specs, output roles and required capabilities. Reject missing executables, duplicate operations and catalogue entries that cannot run on their advertised target.
- Reproduce the full-size OVA export issue on a disposable nested-KVM host with resource monitoring and retained host logs. Record filesystem capacity, peak storage and memory, acquisition and export timing, guest mount and launch, artifact commit and final cleanup. Repeat with concurrent consumers and cancellation. The [last host run](evidence/student-inputs-virtiofs-sprint-8-20261204.md) stopped during export.
- Once qualification passes, remove the opt-in switch and release a matched runner, agent, SDK and catalogue. Update installer, operator and author guides. Run format, lint and workspace tests and attach the clean-install and real-host results to the sprint tracker. Release requires evidence for every inventory row and an end-to-end run without legacy execution or deliverable transport.

## Work package 3 implementation

The virtiofs session uses wire version 6. The guest accepts module offers and task execution after mounting the authenticated unit's exchange. The offer pins process ABI 3, the Alpine target, executable digests, capabilities and declared outputs. The output-manifest schema version is independent of the process ABI.

Each SDK executable receives the operation followed by one `name=JSON` argument per bound parameter. Bounded JSON stdin supplies the attempt key, prior observations and output context. Instructor externs follow the same event and output contract. Declare their parameter and output specs under the platform's `extern` mapping keyed by path relative to the project extern directory. The host reads a bounded POSIX shell script or x86-64 ELF, hashes its bytes and includes it in the module offer. Rebuild the guest agent and regenerate the installed catalogue with the matching binaries before qualification.

Real mount, full-size delivery, cancellation and reconnection behavior still require the final deployment run. The older transports remain selectable during migration. Select virtiofs for work package 3 qualification.

## Work packages 4 and 5 status

The Alpine runner supports `sandbox_platforms[].network.student_tests` set to `allow` or `deny`. The shipped default is `allow`, which attaches the libvirt default network. An explicit `deny` omits the student NIC and network module capabilities. Prepare the guest with Nmap to advertise that operation. Final qualification needs both reachable and offline fixture runs.

The native libvirt catalogue exposes canonical `libvirt/*` operations. The separate legacy VirtualBox service still executes actual VirtualBox lifecycle operations. The native VirtualBox module uses a prepared sandbox VBoxManage installation. Qualifying a sandbox that can run VirtualBox remains open. The VM Activity and Linux Competition projects depend on that work. See the [VM Activity migration notes](../../examples/vm-activity-poc/MIGRATION.md) and [Linux Competition migration notes](../../examples/linux-competition/MIGRATION.md).

The OVA screening example uses the new test declaration syntax. Remaining work includes the other example and template conversions, a packaged provider for VirtualBox, evidence and regrade comparison, and removal of the legacy routes and transport after their consumers move. One clean-install main-only OVA lifecycle run is now recorded; final integrated deployment tests remain open.

## Work package 6 release checks

The release workflow verifies the staged catalogue and manifests against the operation declarations and executable hashes before archiving the distribution. The check rejects missing packages, incorrect ELF targets and inconsistent catalogue metadata. Use the same version passed to generation when running `python3 packaging/native-tests/catalogue.py RELEASE_DIR VERSION --verify`.

**Partial host evidence (2026-12-05):** a clean installer run from a locally built package at main commit `170d8b2` passed catalogue verification and completed the four OVA screening tests with an 8.49 GB local OVA. Details are in the [qualification record](evidence/ova-screening-main-qualification-20261205.md). This does not certify the unmerged native test branch. The measured `MemAvailable` dipped below Sprint 8's 2 GiB floor; the distinct 11.96 GB attempt, Drive intake, concurrent units, cancellation, recovery, paired VSOCK comparison, and integrated release remain open. Keep virtiofs opt-in and retain legacy routes until the remaining gates pass.
