# Migration plan for student parameters and Alpine file exchange

Test definitions, process and wire interfaces, and migration policy follow the [test module contract](../architecture/test-modules.md). Earlier implementation milestones describe the checkout at the time. Compatibility with pre-release test definitions or protocols is outside the first-release requirements.

**Status: staged migration.** Sprint 1 through Sprint 3 are implemented; later acquisition, virtiofs exchange, immutable input leases, and output artifact collection remain planned. See the [sprint tracker](student-inputs-virtiofs-sprints.md) for status and the [parameter binding contract](../architecture/test-parameter-bindings.md) for the implemented Sprint 3 behavior. Function signatures below describe the target architecture and may include components from later sprints.

## Outcome and boundaries

A professor can bind a test parameter directly to a property of the current student's expedient. The operation declares the expected type once in its catalogue entry. A URL becomes a validated parameter, a file becomes a guest-readable path, and a list becomes an ordered set of values. Acquisition stays on the trusted host. The Alpine runner publishes selected file inputs through a host-enforced read-only virtiofs export. The guest publishes file artifacts through a separate quota-limited writable export. The engine alone commits grades, provenance and artifacts to the run repository.

VSOCK continues to carry the session handshake, module offers and executable installation, task commands, progress, bounded diagnostic text, artifact manifests and acknowledgements. Domain bootstrapping still uses the seed disk. The migration concerns assessed input files and output files. Preparing the baseline or installing the platform agent has a different lifecycle. Preserve the existing network denial for offline students. A URL or account binding alone grants no network permission.

## Starting points that affect the migration

- The [CSV parser](../../crates/thot-engine/src/student_csv.rs) projects recognized headers into fixed student fields. The Alpine runner projects these again. Existing sandbox assignments support groups, names, provider IDs and several deliveries.
- In [execute_project](../../apps/thot-alpine-poc/src/main.rs), filename matches determine whether a VM is needed. The runner starts the clone before acquiring the student's deliveries, sets the first delivery's configured guest paths, stages files via StageFileChunk, then releases the acquired delivery. All four decisions must change together for shared artifacts and scalar-only tests.
- The [delivery crate](../../crates/thot-delivery/src/lib.rs) can borrow a local path or own a temporary Drive download. A borrowed path can change during a run. Releasing a download after mounting it would invalidate the export.
- The [Alpine protocol](../../crates/thot-core/src/sandbox_protocol.rs) uses wire version 4; the [native process ABI](../../crates/thot-core/src/native_test.rs) version 2 remains separately versioned. Native v2 sends typed parameters through argv and bounded attempt context/prior results through stdin, and returns bounded text observations. The Alpine host persists stdout/stderr with put_artifact. General guest-produced file artifacts need a new publication contract. Avoid adding output fields to strict wire structs without a protocol version change.

## Authoring and context

Illustrative new-schema platform test entries:

```yaml
tests:
  - id: website
    test: http/check_content
    parameters: {url: $.student.website_url, expected: Portfolio}
  - id: document
    test: pdf/check_text
    parameters:
      document: "$.student.pdf[?search(@.name, 'report')]"
      expected: Results
  - id: import
    test: libvirt/import_ova
    parameters: {ova: $.student.ova, name: course-lab}
```

The HTTP and PDF operations illustrate future modules. With a roster column website_url and reviewed assignment resources such as `{pdf: [appendix.pdf, final-report.pdf], ova: gdrive:example-id}`, the compiler can plan all three operations. A file inventory item has a display name and locator; these fields are available before file acquisition. Plain locator strings also work in file parameters. Naming the property in the CSV or assignment gives the same parameter path. A single legacy deliverable is exposed as `$.student.deliverable`.

## Component and interface changes

### 1. Shared types, catalogue and project validation

Extend thot-core (sandbox_project.rs, sandbox_contracts.rs); add student_context.rs. Extend packaging/native-tests catalogue generation and operation manifests with ParameterSpec and declared output roles. A ParameterSpec records kind (text, URL, account, file, directory, query expression or existing typed JSON), cardinality, required/default and limits. OutputSpec records role, required/optional, file count, allowed media types and byte limit. Keep all existing operation parameters and prior-result bindings. Schema namespaces for project syntax, manifest, wire messages, native ABI and persisted results evolve independently.

- `fn parse_binding(value: &Value, spec: &ParameterSpec, schema: ProjectSchema) -> Result<Binding, PlanError>` returns Literal or StudentQuery. Parse a complete $.student selector once with the existing JSONPath parser. Preserve literal query parameters, old-schema strings and the explicit literal escape. Reject malformed selectors with test ID and parameter location.
- `fn compile_tests(project: &SandboxProject, catalogue: &Catalogue) -> Result<Vec<TestTemplate>, Vec<PlanDiagnostic>>` resolves operations, parameter names, dependencies, input/output roles and execution capabilities before starting a VM. Reject unknown operations, invalid defaults and impossible placements. Validate value-dependent types and cardinality after joining each student.
- `StudentContext { student_id, properties, origins }` stores canonical identity and optional fields. Only properties form the queryable student object. Origins map property/item paths to roster rows, group/assignment entries and provider selectors. `BoundValue` distinguishes JSON values, pending artifact references and lists. `AttemptBinding` records parameter, selector, resolved references and source evidence. Keep these records private until the report projection step.

### 2. Roster, assignments and student storage

Modify thot-engine/student_csv.rs, assignments.rs, students.rs and storage.rs, thot-core StudentInput/Student, Alpine read_students_file/load_roster/validate_assignments, CLI assignment_commands.rs and daemon student/assignment API serialization. Add a shared student_context compiler in the engine. Add a forward database migration for optional attributes and named assignment data where daemon persistence is used; give pre-existing rows empty extension data. Preserve localized headers, CSV export/import round trips and existing student ID mapping.

- `fn parse_roster_csv(text: &str) -> Result<RosterImport, RosterError>` returns accepted rows, canonical headers, untouched optional string values and row diagnostics. Keep parse_students_csv as a compatibility adapter. Reject duplicate canonical headers. Enforce existing required headers and sandbox identity rules.
- `fn guess_properties(matches: &[InventoryMatch], reviewed: &AssignmentSet) -> Result<AssignmentProposal, AssignmentError>` groups matched files by lowercase extension across the reviewed roster. Use file for unclassified items. If any student has multiple items for one generated key, generate lists for all populated instances. Sort by filename then stable selector; preserve manual names and reviewed order. Surface uncertain matches and duplicate display names. Guess produces a reviewable proposal.
- `fn join_student(row: &RosterRow, assignments: &[AssignmentRow], inventory: &InventoryIndex) -> Result<StudentContext, JoinError>` combines individual/group entries and retains metadata needed by filename filters. Protect identity keys. An empty cell can receive an assignment. Two populated sources for one key produce a conflict naming both locations. A website-only student requires no file inventory. Query only providers needed for assigned selectors.
- `fn bind_test(template: &TestTemplate, ctx: &StudentContext) -> Result<BoundTest, BindError>` evaluates against a JSON root containing student. Interpret a selected scalar once; validate it according to the manifest. For a list parameter accept a selected array or an ordered sequence of matches, validate every item, and preserve order. A scalar file needs one item; a selected array requires indexing, filtering or a list parameter. Zero matches use the required/optional rule. Multiple scalar matches produce a binding diagnostic with candidate names. Keep list passing and per-delivery test repetition explicit in the normalized plan.

### 3. Host acquisition and artifact lifetime

Extend thot-delivery around DeliveryAgent and the local/Drive implementations. Add a scheme registry and run-scoped immutable artifact pool. New-schema bare file locators resolve under the configured delivery root. Provider credentials remain host-owned.

- `fn resolve_locator(raw: &str, kind: InputKind, sources: &SourceConfig) -> Result<ResourceRef, ResolveError>` applies the kind before interpreting schemes. Validate URL/account values without downloading them. Reject unsupported schemes, absolute host paths and root escapes. Keep Drive IDs and revisions when available.
- `fn acquire(ref_: &ResourceRef, limits: &IntakeLimits, pool: &mut ArtifactPool) -> Result<InputLease, AcquireError>` returns a host-only immutable object, size, digest, revision and cleanup ownership. Copy or reflink a borrowed local file into private storage and verify consistency against acquisition metadata and digest. An exclusively owned verified Drive download can be adopted. Pin content across attempts; detect revision changes instead of silently substituting bytes. For directory submissions freeze the bounded tree and hash a deterministic manifest of relative names, types, sizes and digests.
- `fn release(lease: InputLease, pool: &mut ArtifactPool) -> Result<(), CleanupError>` drops one consumer after its export is detached. Remove only owned objects with no remaining references. Retain the ownership journal when cleanup fails. Never hard-link mutable professor files into an allegedly immutable export.

### 4. Alpine provider and host virtiofs lifecycle

Create share.rs in apps/thot-alpine-poc. Modify settings.rs, execute_project, preflight_host, prepare_baseline, student domain creation and StudentCleanup. Use libvirt-managed virtiofsd devices with shared guest memory backing and unique mount tags; qualify the installed libvirt/QEMU/virtiofsd combination. See [libvirt configuration](https://libvirt.org/kbase/virtiofs.html). Bind the staged project inputs and deliverables needed by executable tests before launching the student VM. Run-level shared infrastructure may be reused, but the exported directory belongs to a single unit. Preserve the existing Alpine kernel policy when updating preparation identity.

- `fn probe_exchange(host: &HostConfig, profile: &PlatformProfile) -> Result<ExchangeCapabilities, PreflightError>` checks daemon availability, kernel/device support, shared-memory configuration, host-side read-only enforcement, UID/GID mappings, sandbox labels, quota backend and available capacity. Probe the actual guest mount during handshake. Fail before grading when required guarantees are unavailable.
- `fn prepare_exchange(key: &UnitKey, inputs: &[InputLease], limits: &ExchangeLimits) -> Result<UnitExchange, ExchangeError>` creates private input/output roots, controlled filenames, manifest and ownership record under a trusted runtime directory. Export only selected bytes. Use a hard filesystem quota or bounded backing filesystem for output, including file count/inodes. Set per-attempt limits inside the unit ceiling. Enforce output write permissions only for the owning guest process/agent. Keep the run repository, secrets, other students and input pool outside the writable tree.
- `fn attach_exchange(domain: &mut StudentDomainSpec, exchange: &UnitExchange) -> Result<(), DomainError>` emits two filesystem devices and compatible memory backing, enforces input read-only at the host/export boundary, and validates generated domain settings. Attach at clone creation. Maintain unique domain/lease ownership on partial launch.
- `fn close_exchange(exchange: UnitExchange, domains: &DomainInventory) -> Result<(), CleanupError>` verifies the domain and virtiofsd no longer hold the directories, then releases inputs, quota and export roots. Defer cleanup with a diagnostic if still attached. `fn recover_exchanges(root: &Path, domains: &DomainInventory) -> Result<RecoverySummary, CleanupError>` reconciles owned journals after reboot under the existing runtime lock; retain ambiguous or active owners for review.

### 5. Agent negotiation, mounts and task invocation

Extend thot-core/sandbox_protocol.rs and sandbox_contracts.rs, Alpine agent main.rs, vsock.rs, executor.rs and native_plan.rs. Use one coordinated runner/agent protocol. Authenticate the handshake, verify exchange readiness, seal the module offer, then permit tasks. Bound manifest size and acknowledge published outputs. Reject mismatched versions during preflight.

- `fn mount_exchange(spec: &ExchangeDescriptor, session: &Session) -> Result<MountedExchange, AgentError>` accepts only unit-bound tags, fixed private mount points and expected manifest digest. Mount inputs read-only, outputs writable, both nodev/nosuid/noexec for data. Check mount identity, access mode and manifest; send ExchangeReady with session and unit IDs. Control messages contain opaque IDs, safe relative names and metadata. No host paths.
- `fn project_inputs(test: &BoundTask, mounts: &MountedExchange) -> Result<GuestParameters, AgentError>` resolves allowlisted input IDs beneath the mounted root and returns named parameters with verified guest-local paths. Keep input mounts read-only and allocate separate writable space for extraction and declared output artifacts. Build argv and bounded context according to the [test module contract](../architecture/test-modules.md).

### 6. Output publication, repository and user-visible results

Add agent publication and host collection modules. Extend thot-engine/sandbox_repository.rs, Alpine persist_student_result and the daemon delivery_run_service/delivery_executor adapters. Update CLI validation, status/log, JSON/CSV/HTML reports, archives and API projections. Use the same context/binding plan on both run paths; only KVM Alpine implements the new transport. Other providers advertise their own materialization capabilities.

- `fn finalize_outputs(key: &AttemptKey, specs: &[OutputSpec], dir: &AttemptOutputDir) -> Result<OutputManifest, ArtifactError>` waits for task completion, stops remaining writers, validates declared regular files and limits, hashes and closes files, and atomically publishes a manifest. Bind manifest digest, role, relative file, size and digest to the attempt. Missing required output is an incomplete observation unless the operation explicitly defines it as a student assessment. An absent optional output is valid.
- `fn collect_outputs(key: &AttemptKey, manifest: &OutputManifest, root: &OwnedDir, repo: &mut ProjectRunRepository) -> Result<Vec<ArtifactReference>, ArtifactError>` accepts only descriptors for this session/attempt. Open paths relative to a trusted directory descriptor with beneath/no-symlink semantics, reject special files and hard-link aliases, stream and independently verify size/digest under quota. Treat every guest byte and filename as untrusted. Never trust a guest rename or chmod as host-enforced immutability. Ingest into host-private temporary objects before committing references.
- `fn put_artifact_stream(&mut self, src: impl Read, expected: &BlobDescriptor, limit: u64) -> Result<ArtifactReference, RepositoryError>` supplements put_artifact for large blobs. Stream to repository-local temp, validate, fsync and atomically install under digest; verify an existing object on deduplication. No partially verified artifact is visible as a completed result.
- `fn commit_attempt(&mut self, key: &AttemptKey, result: &AttemptResult, manifest_digest: Digest) -> Result<CommitReceipt, RepositoryError>` publishes outputs, binding evidence and outcome as one logical journaled commit. Acknowledge over VSOCK only after durable commit. Replayed identical manifests return the same receipt. Reject conflicting duplicates. A timeout/cancellation can retain explicitly marked partial diagnostics; it cannot finalize a successful assessment.
- Store source locator/selected revision and verified input identities in instructor evidence. Store only used properties in attempt projections. Keep raw roster/assignment snapshots private and filter exports explicitly. Record observed time and bounded evidence for live resources. Archive round trips must resolve artifact references without the share. Update docs/guides, deployment prerequisites, CLI reference and mixed/OVA examples when features ship.

## Error and retry policy

| Condition | Run behavior |
|---|---|
| Invalid schema, selector, unknown operation, collision or ambiguous scalar | Explain student/test/parameter and source locations. Detect deterministic project errors before VM creation. Require corrected configuration for a new plan. |
| Absent required student value | Mark affected test not delivered under project grading policy; continue independent tests. Dependency propagation follows existing grading rules. |
| Provider auth failure, acquisition timeout, changed revision | Infrastructure pending for affected attempts. Retry transient errors within deadline against the pinned identity; request fresh authorization or new run for changed inputs. |
| Mount, negotiation, quota configuration or session mismatch | Abort unit startup, unwind owned resources, record infrastructure reason. No implicit transport downgrade. |
| Budget exhausted, path escape, malformed manifest, changed output bytes | Stop collection, discard uncommitted temp objects, record resource-limit or protocol/integrity failure. Preserve bounded diagnostics. |
| Worker/agent loss before acknowledgement | Recover using attempt key, manifest digest, domain and lease journal. Replay collection only if identity and bytes verify; otherwise mark interrupted. Never rerun a side-effecting test as an acknowledgement retry. |

## Ordered delivery and acceptance gates

Measure acquisition and import on a representative host. Qualify typed binding, immutable acquisition, read-only exchange, output quotas and idempotent collection in order. Verify scalar-only execution and full import/start/stop/destroy on the real nested environment. Ship runner, catalogue and prepared guest agent together. See the [module sprints](native-test-migration.md) for executable and wire changes.

## Decisions for implementation review

Confirm hard quota support and read-only enforcement on the target host before choosing the concrete libvirt XML generator. Decide the private roster export policy, maximum artifact sizes/counts, large-output retention, qualification threshold for switching defaults. Measure whether guest-side rehash of immutable input dominates import before considering a weaker verification policy. Assign an owner to qualify each network-capable executor independently of the offline Alpine rollout.
