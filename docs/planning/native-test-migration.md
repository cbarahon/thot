# Test module implementation sprints

The [accepted contract](../architecture/test-modules.md) defines the first release. Sprint status is recorded inline below. Existing foundations include typed bindings, a digest catalogue, Alpine offers, two Rust family binaries and the VM activity check evaluator; the migration completes their integration into the shared contract. Signatures below are proposed Rust interfaces (domain types abbreviated). Err denotes a typed planning, protocol, infrastructure or storage failure. Student observations and ordinary predicate misses are values, not exceptions.

### 1. Parse one authoring format

Update thot-core/sandbox_project.rs, shared parameter declarations, project settings/default expansion, CLI validate and effective-plan output. Replace SandboxTest's action/argv, delivery, capture and grading fields. Create Requirement as an untagged string or strict mapping. Remove injected defaults for removed fields.

- parse_test(value: Value) -> Result<TestSpec, ConfigError> returns ID, operation, parameters, timeout and requirements. Reject unknown keys, invalid references, nonpositive timeouts and mixed formats with field locations.
- compile_requirements(test: &TestSpec, earlier: &[TestId]) -> Result<Vec<RequirementPlan>, ConfigError> resolves references and parses JSONPath once. Reject unknown, forward and cross-platform dependencies.

Gate: parse the three contract examples, reject old syntax and invalid paths, and show resolved defaults through the normal CLI.

### 2. Resolve and seal operation definitions

Update packaging/native-tests/catalogue.py, both family JSON specs, Alpine load_installed_catalogue, validate_builtins and resolve_test_modules. Create a project extern descriptor keyed by relative executable path, with parameter_specs in the platform catalogue format. Remove delivery_parameter. Align stats extractor specs with their handlers (condition currently appears as required in the catalogue but is absent from the native parameter struct).

- resolve_operation(reference: &OperationRef, project: &Path, catalogue: &Catalogue) -> Result<ResolvedOperation, PlanError> returns target, digest, argument specs, capabilities and platform/extern launch kind. Reject duplicates, missing targets and extern paths escaping the root.
- build_offer(unit: &UnitPlan, target: &Target) -> Result<ModuleOffer, PlanError> pins operations to test IDs and blobs. Reject conflicting metadata or size excess; deduplicate exact bytes.

Gate: four libvirt operations need one binary transfer; a changed extern executable has a new digest; unknown and unsupported families fail preflight.

### 3. Bind inputs before scheduling

**Status: implemented for the current Alpine staging transport.** The runner compiles typed parameter bindings before VM provisioning, derives scheduling and file selections from the bound task, and projects declared file/directory parameters to verified guest paths. Student tests with missing required inputs are skipped independently. Immutable leases and virtiofs exchange remain in the student-input migration.

Reuse engine/student_context.rs and test_binding.rs. Coordinate with [student input migration](student-inputs-virtiofs-migration.md) for immutable acquisition, leases and guest projection. Replace Alpine matching_deliveries, delivery_arguments and implicit path insertion; remove filename-based clone admission. Keep source identity and selection order through materialization.

- bind_task(op: &ResolvedOperation, test: &TestSpec, student: &StudentContext) -> Result<BindingOutcome, BindError> returns typed values or a missing-required-input outcome. Ambiguous selections and wrong types identify test and parameter.
- project_inputs(task: &BoundTask, exchange: &MountedExchange) -> Result<GuestParameters, InputError> replaces only declared file/directory bindings with verified guest paths, preserving list order. Integrity, unavailable provider and mount errors remain infrastructure failures.

Gate: two different named files reach their respective tests, a scalar-only test runs with no delivery, and a missing OVA blocks only consumers. Reuse the resource workstream's lease/cleanup fixtures.

### 4. Implement the executable interface

**Status: implemented; qualification remains.** The shared ABI is version 2: sorted operation and `name=value` arguments carry parameters, while bounded stdin carries attempt identity, prior observations and artifact-role context. The SDK validates arguments against packaged operation specs and emits sequenced progress plus one terminal event. Focused workspace targets compile; direct-binary edge cases and event failure gates have not been run. Extern shell processes remain on the existing process capture path pending Sprint 5 launch unification.

Replace thot-core/native_test.rs request encoding and thot-test-sdk::serve/decode_request. Update apps/thot-test-modules/src/libvirt.rs and stats.rs, reuse thot-test-logic. Drop the SDK's former run/context-file CLI convention. Keep bounded progress and terminal result decoding.

- encode_args(operation: &ResolvedOperation, params: &GuestParameters) -> Result<Vec<OsString>, ArgumentError> produces the contract's deterministic argv excluding argv[0]; extern dispatch consumes the operation path.
- decode_args(args: &[OsString], specs: &OperationSpecs) -> Result<(Operation, Parameters), ArgumentError> reconstructs typed parameters. Reject duplicates, invalid types, unsupported operations and oversize values.
- serve(handler: Handler) -> ExitCode reads bounded context, dispatches validated argv and emits events. Handler signature: fn(&Operation, &Parameters, &AttemptContext, &mut TestContext) -> Result<Observation, ModuleError>. Explicit module errors are terminal events; failure to write a complete stream is a process failure.

Gate: run the two binaries directly with array, empty string, spaces and equals-sign arguments. Verify prior-result statistics, observed nonzero exit and malformed requests independently.

### 5. Agent and provider launch

**Status: implemented; qualification remains.** The Alpine runner and agent now negotiate one protocol version (v4), seal a single offer format for native modules and instructor extern programs, and dispatch pinned executables by launch kind. Native binaries use the versioned event ABI; extern ELF programs run directly and scripts run through `/bin/sh`, with named parameters passed as argv. Offer validation binds operation, test, digest, capabilities and attempt context; cached baseline identity includes the agent protocol. Focused compilation and runtime qualification gates remain to be recorded.

Update thot-core/sandbox_protocol.rs and sandbox_contracts.rs, Alpine agent main.rs, native_plan.rs, executor.rs, host negotiate_modules and provider supervision. Replace v2/v3 selection and obsolete shell/ELF launch variants with one matching runner/agent wire version. Invalidate cached baselines carrying an obsolete agent. Keep authenticated bounded transfer, sealing, timeouts, cancellation and ownership checks.

- seal_offer(offer: &ModuleOffer, store: &BlobStore) -> Result<SealedPlan, ProtocolError> verifies version, target, capabilities and every required digest; reject missing/corrupt bytes.
- launch(task: &Task, plan: &SealedPlan) -> Result<ChildInvocation, LaunchError> checks unit, operation and attempt, sets exact argv, stdin and working directory. Reject replay, path or scope mismatch.
- execute(invocation: ChildInvocation, limits: Limits) -> Result<ExecutionRecord, AgentError> supervises the process and records elapsed time, streams, exit/signal and status. Decode platform events; capture extern directly. Return timed-out and interrupted records where possible; distinguish malformed terminal output from observed command failure.

Gate: exercise real host/agent handshake, shared blob transfer, extern with interpreter, unsupported target, timeout, malformed events and cleanup following interruption.

### 6. Schedule from observations

**Status: implemented for the current Alpine runner; repetition and multi-provider qualification remain.** The shared engine now evaluates string and JSONPath prerequisites from completed observation records and distinguishes unsatisfied prerequisites from unavailable upstream evidence. Alpine scheduling calls the same launch decision before each test, carries the skip/pending cause into its result, and no longer stores a parallel `passed` flag with each result. Current execution produces one repetition per test; the engine requirement evaluator handles all supplied repetitions independently.

Update Alpine execute_project and dependency_has_pending_result, and move dependency evaluation into the shared engine for daemon and CLI entry points. Remove the per-test passed boolean and inline evaluate_sandbox_test call. Evaluate in declaration order within the unit.

- evaluate_requirement(req: &RequirementPlan, records: &[ExecutionRecord]) -> Result<Gate, PredicateError> returns Ready, Unsatisfied(reason), or UpstreamUnavailable(cause). Require a nonempty set of completed repetitions. Query each singleton array independently. A syntactically valid query with no selected node is false.
- decide_launch(task: &TaskPlan, history: &UnitHistory) -> Result<LaunchDecision, PlanError> requires all gates and bound inputs. Return Run or Skip with upstream ID and reason, retaining pending infrastructure causes. Do not schedule from grades.

Gate: demonstrate zero-exit shorthand, combined regex/exit predicate, recovery on code 2, skipped and pending prerequisites, two repetitions with one miss, and independent cleanup.

### 7. Grade and persist separately

**Status: core Alpine observation/check/grading path implemented; sprint remains open.** Test execution now persists immutable attempt records with scoped identity and verified stdout/stderr artifact references. The engine evaluates each configured check directly from completed observations (optional JSONPath predicate, default exit-code-zero rule), then applies rubric criteria or independent evaluation items. Reports contain observations and separate check outcomes; the test-assessment shortcut has been removed. The store exposes digest-verified observation reads, which the Alpine grading path uses. The current authored check model does not yet adapt every existing property/statistics/CSV check kind, and CLI/API revision workflows plus live/archive/regrade equivalence remain open. Compile checks pass; the sprint's behavior and integration gates have not been executed.

Update engine/checks.rs, evaluation.rs, rubrics.rs, sandbox_repository.rs and test_result_store.rs, Alpine persist_student_result and daemon result projection. Adapt CLI reports/regrade, API views, expedients and archive export/import to a common observation. Preserve bounded evidence and attempt identity. Remove the sandbox shortcut that converts a test's own assessment into a check result.

- save_observation(key: &AttemptKey, record: &ExecutionRecord) -> Result<RecordRef, StoreError> commits streams, metadata and references once; reject conflicting replay or missing evidence.
- evaluate_check(check: &CheckSpec, evidence: &EvaluationEvidence) -> Result<CheckOutcome, CheckError> selects records and evaluates the documented property, regex, JSONPath, statistics, aggregate or CSV rule. The outcome carries result or pending cause. Invalid property/type/document is diagnostic; empty predicate matches fail the check.
- grade(checks: &[CheckOutcome], rubric: &Rubric) -> Result<GradeOutcome, GradeError> returns points or pending under rubric policy. Regrade reads saved evidence without executing tests.

Gate: two checks judge one observation differently; a nonzero exit can earn full credit; an unavailable platform stays pending. Live, archived and regraded views agree.

### 8. Replace engine-side family dispatch in increments

**8a status: implemented in the packaged Alpine data module; runtime qualification remains.** `thot-test-stats` now advertises `stats/regex_extract`, `stats/yaml_extract`, `aggr/select`, `aggr/join`, and `import/csv`. Statistics and aggregation operations receive only the selected same-unit prior observations; catalogue metadata now declares prior-result parameters per operation, so CSV import receives none. CSV inputs are declared as bounded file parameters and resolve through the staged instructor-input mapping. The old engine dispatch routes remain available to their existing consumers. Fixture tests cover typed selectors, ordered joins, recovery exit codes, quoted CSV fields and group delivery lookup; compile checks pass, but fixtures and Alpine runtime execution have not been run.

**8b status: implemented in the packaged Alpine disk module; runtime qualification remains.** `thot-test-disk` advertises the three `libguestfs/*` inspection operations. Each accepts one staged guest-local disk file under `/work`, resolves image format from its extension, and runs the required guest libguestfs tools with argument arrays. CSV and inspector XML are decoded into structured observations; Tiny Core initramfs candidates are downloaded with guestfish and inspected with bounded gzip and CPIO parsing. Missing required tools produce a module infrastructure error. The implementation is compile-checked, but representative-image and missing-tool runtime qualification have not been run.

**8c status: implemented as packaged Alpine network and SSH modules; provider qualification remains.** `thot-test-network` advertises `network/nmap` and `thot-test-ssh` advertises `ssh/get_host_info`. Both declare explicit TCP network capabilities; Nmap also requires its guest executable. The SSH module pins a first-seen host key per student unit, uses a fixed remote information command, and keeps the password out of its observation and diagnostic text. The current Alpine agent does not advertise network capabilities because student clones run with networking disabled, so these operations fail preflight there. Compile checks pass; a provider with an authorized route to the fixture service and the Nmap tool has not been qualified.

Inventory in crates/thot-engine/src/tests/mod.rs. Move observation logic into family executables; keep checks, run-wide aggregation and rubric evaluation in the engine. CLI and daemon use the same validated plan and provider. Remove engine execution routes when replacing their consumers. Each row is an independently reviewable sprint with the common handler signature from sprint 4.

| Increment | Changes and interface responsibilities | Completion evidence |
|---|---|---|
| 8a Statistics and data | Wire stats prior rows from the same unit. Port aggr/select, aggr/join and import/csv test handlers. Declare file inputs and required prior-result projections separately from similarly named grading checks. | Result fixtures for selectors, missing fields, typed CSV input and group membership. |
| 8b Disk inspection | Port libguestfs/disk_info, linux_rootfs_info and linux_tinycore_info and their parsers. Resolve only guest-local disks and check guest tool availability. | Representative image yields structured observations; missing tool reports infrastructure failure. Implementation is present; runtime evidence remains outstanding. |
| 8c Network and SSH | Port network/nmap and ssh/get_host_info on a provider with the necessary network policy and tools. Keep credentials out of evidence/logs. | Qualified sandbox reaches its fixture service; unavailable capability fails preflight. Module implementation is present; provider runtime evidence remains outstanding. |
| 8d VirtualBox | Port import_ova/start_vm/stop_vm/destroy_vm with clone-scoped ownership, retaining the case-sensitive VirtualBox namespace. Retire the separate HTTP agent, daemon dispatch, service assets and installer entries once superseded. | On a configured VirtualBox host exercise full lifecycle, timeout and cleanup. Unsupported provider rejected at planning. Native sandbox operations are implemented as libvirt-backed aliases in the case-sensitive VirtualBox namespace; the sample project uses those aliases. Keep the legacy daemon HTTP agent until Sprint 9 replaces its VM Activity execution path. Configured-host lifecycle qualification remains outstanding. |
| 8e External programs | Retire engine extern execution after migrating instructor fixtures to sandbox extern paths and named arguments. Remove duplicate example shell libvirt implementation. | Direct script and binary capture identical record shapes; out-of-root files rejected. The OVA screening example now uses a sandbox extern with named file input, and the duplicate shell module fixture is removed. Keep legacy engine extern dispatch until Sprint 9 migrates the remaining VM Activity fixture and daemon path. Direct script/binary capture and boundary rejection evidence remain outstanding. |

For each family register the spec, target and packaging entry together. An operation is available only on qualified targets. Expose host-only imports or run-wide data as explicitly prepared projections if needed; never hand a module the host repository.

### 9. Cut over authoring, packaging and release

**Status: initial CLI/daemon integration and release validation are implemented; end-to-end migration and qualification remain open.** `thot validate`, effective-plan display, daemon project validation/submission, and local worker execution share the sandbox project validator. Sandbox API runs use the same native KVM runner and remain active for socket-service lifetime tracking. Release packaging validates its generated catalogue against packaged executable bytes, manifests, target, capabilities and ABI. Legacy VM Activity routes and HTTP-agent assets remain until their projects and assessment flow are migrated; qualification gates below have not been completed.

Update CLI templates/help, example projects and extern scripts, README and guides, daemon/API configuration loaders, release workflow, deploy/install.sh, build targets and catalogue generator. Remove retired transport decoders, fallback dispatch, test-level expectations and obsolete fixtures. Ship one coherent runner/agent/catalogue/SDK set. Keep unrelated preparation actions and delivery-provider services intact.

- validate_distribution(root: &Path, target: &Target) -> Result<DistributionManifest, ReleaseError> checks every advertised operation against its packaged executable, capability spec, target, digest and ABI. Reject dangling or duplicate entries.
- validate_project(root: &Path, catalogue: &Catalogue) -> Result<ProjectPlan, ConfigError> is the shared validation entry point for config inspection, CLI run and daemon submission. Show resolved operations and bindings without staging files.

Gate: validate every shipped project and inspect effective plans; build and install a clean release; run mixed extern/native checks and a nested OVA lifecycle in a disposable Alpine clone; verify evidence and regrade. Record specific environment and observed outcomes in the sprint tracker. Run repository format, lint and workspace tests for the implementation changes. Mark a sprint complete only with the listed evidence.
