# Implementation plan for portable Thot tests

**Status: proposed implementation, December 2026.** The selected [local evaluation architecture](../architecture/local-evaluation.md) and [ADR-0017](../decisions/0017-local-evaluation-cli.md) govern execution. The [VM activity reference](../implementation/vm-activity-reference.md) defines the compatibility cases. Signatures and message names below are proposed interfaces. The existing public command for an evaluation remains `thot run`.

## Implementation progress

The shared request types and `thot-test-sdk` implement an initial JSON process interface. A project can opt in by declaring `module.native-json@1` alongside `module.linux-x86_64-elf@1` in its existing pinned module manifest. Set the test's `argv` to an operation reference followed by a JSON object encoded as one string. The Alpine runner constructs the request and gates execution on the advertised capability. The agent sends the request on stdin, validates buffered events and projects the terminal observation into the existing result record. Project-provided native modules can use the protocol 2 compatibility path.

The Alpine runner also resolves `builtin: family/operation` from the installed Linux x86-64 catalogue. It pins the manifest and exact executable bytes in the run and stages them once per clone. The release builder creates that catalogue from the module specs under `packaging/native-tests`. The current entries cover the four libvirt lifecycle operations and both statistics extractors. The OVA screening example selects those entries, while the installed Alpine preparation script configures the nested libvirt services.

Alpine built-in plans use protocol 3. After the authenticated handshake,
the runner offers its pinned operations and the agent requests missing
executable digests. The runner sends only those binaries using the existing
bounded file transfer. The agent verifies the file hashes when sealing the
offer and restricts native execution to the sealed test and operation in
that clone. It rejects duplicate starts within the same connection. Old
projects without built-ins can still negotiate protocol 2.

Durable result acknowledgement and replay, independent cancellation,
generalized staged input and resource references, live module events, the
daemon transition, and the other test family ports remain pending.

### Adding an operation to the current Alpine catalogue

Add an operation handler to a Rust binary under `apps/thot-test-modules` and
dispatch it through `thot_test_sdk::serve`. Deserialize named parameters
into a type with `#[serde(deny_unknown_fields)]`. Use observation exit codes
for assessment results and `ModuleError` for invalid requests or missing
infrastructure. The SDK handles stdin, CLI context files, and JSON output.

Register the operation in the binary's spec in `packaging/native-tests`.
A spec can bind one matching delivery to a named parameter. The runner
supplies that path after delivery filtering. For an operation without a
delivery argument, set the binding to null. The current runner still selects
tests per assigned delivery. A spec can name a prior result selector parameter. The runner validates that
the selectors name earlier tests and sends only the selected evidence from
the same evaluation unit. This initial implementation sends bounded
observations with the request. Capabilities in the spec must be supported by
the target agent. An operation that reuses existing capabilities needs no
agent dispatch code. A new binary also needs a build target and a release
and installer entry.

Select the operation in a project with `builtin: family/operation` and an
optional `parameters` mapping. Use the existing test dependency, timeout,
filter and rubric fields to control assessment.

## Boundaries and starting points

The engine chooses tests, resolves assignments and dependencies, controls repetitions, applies output filters, and grades saved evidence. The provider prepares a baseline, owns each disposable clone and its cleanup, and relays authenticated messages. The sandbox agent launches a bounded process per test. Stateful operations in a sequence share the same unit, platform, clone and resource registry. A student VM imported by a test is a child of that sandbox. The engine never receives its management socket.

Today `thot-engine/src/tests/mod.rs` dispatches daemon tests using engine objects and paths. VirtualBox has an additional HTTP agent. The local Alpine execution loop, package resolution and delivery staging live in `apps/thot-alpine-poc/src/main.rs`. Its agent already verifies package hashes and launches ELF or shell packages, but ELF launch alone has no standard request/result semantics. The example's four libvirt actions run one shell package containing Python. Migrate both execution paths through the existing `SandboxProvider` interface in `thot-runner`. Keep daemon and portable run storage independently readable during rollout.

## Catalogue and planning

Add `thot-core::native_test` for serde contracts shared by planner, provider, agent and module SDK. Use validated newtypes for identifiers, relative paths and SHA-256. Define:

- `Target { os, arch, libc, abi }`, `Blob { digest, length }`, `Asset { relative_name, blob }`, `Variant { target, executable: Blob, assets: Vec<Asset>, required_tools, required_libraries }`.
- `Operation { reference, parameter_schema, input_roles, required_capabilities, resource_inputs, resource_outputs }`. Alias resolution is case-sensitive and preserves existing references including `VirtualBox/`. Reject duplicate references at catalogue load.
- `Bundle { id, version, process_abi, request_version, result_version, operations, variants }`; `PinnedOperation { reference, manifest_digest, variant, required_capabilities }`. Bundle by test family so four lifecycle actions can reuse one transferred executable. Pin operation-specific tool and capability requirements as well as binary dependencies.
- `Catalogue::load(root: &Path) -> Result<Catalogue, CatalogueError>` reads the installed release inventory and verifies manifests against its hashes. `resolve(reference: &str, target: &Target, caps: &[PlatformCapability]) -> Result<PinnedOperation, ResolveError>` selects one compatible installed variant. Ambiguous, missing and incompatible selections are explicit errors. Agent installation and module releases can evolve separately within negotiated versions.
- `compile_test(def: &ProjectTest, schema: &Operation, ctx: &PlanContext) -> Result<PlannedTest, PlanError>` in the engine normalizes legacy parameter forms, validates types/defaults, separates filters and scheduling fields, and binds logical inputs and earlier result selectors. Add an equivalent compact-profile adapter in Alpine settings for existing positional libvirt argv. Recognize the known example package by identity and digest on explicit migration. Preserve custom packages as authored.
- Extend `sandbox_project` and `sandbox_contracts` with an explicit built-in reference plus parameters and a corresponding planned task variant. Keep existing raw exec, typed legacy tasks and project packages readable. Validation resolves installed descriptions without provisioning. Provider preflight checks target availability before taking a submission. Snapshot authored and effective plans, catalogue version, selected manifests, blob hashes and preparation identity. Reuse those pins on recovery.

## Engine/provider/agent agreement

Extend the framed messages in `thot-core/src/sandbox_protocol.rs`. Use a new protocol major (3) for native plans because v2 peers cannot decode new enum variants. Select a compatible installed agent/baseline during preflight. Existing v2 projects with pinned legacy agents keep their existing handshake. Reject an incompatible native plan with the required agent version before launching tests. Keep current peer/session authentication and frame limits.

| Sequence | Request → reply | Required behavior |
|---|---|---|
| 1 | Handshake → AgentHello | Return session nonce, protocol range, process ABI versions, target, limits and probed versioned capabilities. Confirm prepared tool, service, network and device availability in the clone. |
| 2 | OfferModules(plan_hash, unit, attempt, manifests, selected operations and variants) → ModuleNeed | Agent validates scope, version, bounds, target, tools and capabilities. Reply with accepted plan hash and a set of missing blob digests, or typed Unsupported/InvalidOffer. Engine verifies every requested digest belongs to the offer. |
| 3 | PutBlob(digest, length, offset, bytes) → BlobAck(next_offset) | Use existing chunk framing/hash code with agent-chosen storage paths. Bound individual and total size, verify exact final length and hash, then atomically install immutable bytes. Repeated chunks must match. Reject gaps, conflicting bytes and unoffered content. |
| 4 | SealPlan(plan_hash) → Ready(plan_hash, installed_digests) | Verify all manifests, assets, permissions and hashes, including cache hits. Bind accepted operations to the authenticated session. A new clone negotiates again. |
| 5 | RunNative(attempt_key, plan_hash, op, request) → Progress* / Finished | Launch only the sealed executable. Agent supplies validated paths, limits and task-scoped inputs. Allow independent cancellation/heartbeat while running. Provider spools bounded evidence on disconnect. |
| 6 | AckResult(attempt_key, result_digest) → Ack | Engine acknowledges after durable ingestion. Identical replay returns saved progress/result. A conflicting request with the same key fails. On lost contact reconcile first; an unknown outcome of a mutating action requires cleanup and a fresh attempt, never blind restart. |

Implement `negotiate(session, pins: &[PinnedOperation]) -> Result<SealedPlan, ProviderError>` in the provider, `accept_offer(session, offer, cache) -> Result<ModuleNeed, AgentError>`, `write_chunk(cache, chunk) -> Result<BlobAck, AgentError>` and `seal(session, hash) -> Result<SealedPlan, AgentError>` in a reusable agent library. An agent can decline a binary or request missing bytes. It cannot change the operation, select another release, fetch arbitrary URLs or trigger host execution. A successful negotiation establishes module availability only.

## Executable, CLI and evidence contract

Add a workspace crate `thot-test-sdk` and a package of Rust binary targets under `apps/thot-test-modules`. Give each binary the same entry point, `serve(handler: fn(&TestRequest, &mut TestContext) -> Result<Observation, ModuleError>) -> ExitCode`. Dispatch the validated operation within its family. Use the same handler for agent execution and manual invocation.

- Machine CLI: `thot-test-libvirt run` reads one size-bounded UTF-8 JSON request from stdin, then EOF. Author CLI: `thot-test-libvirt run --context context.json --operation libvirt/import_ova --params-file import.json`. The context file carries common inputs, and the parameters file contains just the operation's JSON object, e.g. `{"name":"lab","max_vcpus":2,"max_memory_mib":2048}`. The OVA is a staged input with role `ova`. Reject mixed input modes and unknown keys. Both modes use `decode_request(reader, limits) -> Result<TestRequest, RequestError>` and the same schema. The agent invokes the binary directly without interpolating shell commands.
- `TestRequest { schema_version, key, operation, parameters, inputs, prior_results, resources, workspace, artifact_dir, limits, secret_refs }`. `AttemptKey { run_id, unit_id, platform_id, test_id, repetition, attempt }`. Map student-specific projections separately when a unit has several students. Inputs are ordered `{role, id, relative_path, size, sha256}`. Prior result references identify selected, ordered observations in this unit and platform. Resource handles refer to registry entries bound to the attempt's unit and clone. Paths are relative to agent-assigned roots. Limits include deadline, CPU, memory, output and artifact quotas. Secret references resolve only for authorized operations via a private descriptor, outside argv, logged JSON and portable evidence.
- `TestContext::input(role, id) -> Result<File, InputError>`, `resource(handle) -> Result<OwnedResource, ResourceError>`, `run_tool(spec: ToolInvocation) -> Result<CapturedProcess, ToolError>`, `progress(stage, completed, total) -> Result<(), EmitError>`. Validate inputs and resolve tools in the prepared sandbox. Keep concurrent drains and process-group termination on timeout/cancel. The agent/provider enforce limits independently of SDK cooperation.
- Stdout is UTF-8 JSON Lines: zero or more `{"kind":"progress","seq":1,"stage":"convert"}` records and exactly one final `{"kind":"result","schema_version":1,"observation":{"exit_code":0,"stdout":"...","stderr":"","artifacts":[],"resources":[]}}` or a typed terminal module error. The agent supplies trusted attempt identity, wall time, process exit, signal, truncation and platform status. The observation's stdout/stderr preserve the original assessment payload for existing filters. Module stderr carries bounded diagnostic logs. Artifact descriptors name relative regular files, media type, length and digest. Validate confinement, count, size and digest before streaming contents into the evidence store.
- A well-formed completed observation may carry a nonzero **test** exit code. The native wrapper exits zero after emitting a valid terminal record, including a handled module error. Missing, duplicate, malformed or oversized terminal data, unexpected wrapper exit, or identity mismatch are protocol/infrastructure failures. Preserve timeout, cancellation, interruption, unsupported capability and resource exhaustion separately. Keep the existing shell ABI and its module exit-75 convention separate. Neither an agent nor a module awards points.
- `ingest(key, events, terminal, blobs) -> Result<EvidenceRef, IngestError>` in the engine checks the planned identity and seq/digest, commits original streams and evidence idempotently, then acknowledges. `project_result(evidence, def, student) -> Result<TestResult, ProjectionError>` preserves expected exit semantics, legacy statuses, original artifacts, filtered stdout, test descriptions and repeat IDs. Adapt `test_result_store`, `sandbox_repository`, `vm_activity` and expedient projection so shared executions reference one observation. Keep infrastructure pending distinct from failed, skipped and not delivered. Run checks, rubric calculations, CSV grade overrides and regrading centrally from committed evidence.

## Porting inventory and operation handlers

The following handler signatures omit the common `ctx: &mut TestContext` and `Result<Observation, ModuleError>` return for readability. Parameter names, defaults, supported formats and output layouts follow the reference tables. Move pure parsing and comparison logic into shared module libraries so the CLI and worker execute the same code.

| Rust target and actions | Source and implementation changes |
|---|---|
| libvirt: `import_ova(ImportOva)`, `start_vm(VmHandle)`, `stop_vm(VmHandle)`, `destroy_vm(VmHandle)` | Port the example entrypoint: bounded safe tar extraction, optional manifest verification, OVF disk order/capacity, BIOS/EFI, fresh NVRAM, CPU/RAM caps, disk-space checks, qemu-img conversion, offline domain XML and guest-local virsh. Persist intent before creating resources, then UUID, owned paths and state. Resolve names to handles and check ownership on every mutation. Preserve ACPI wait/forced stop. Capture launch command and a fresh domstate after start; distinguish launch acceptance, observed running state and any future OS boot probe. The existing Python checks state **before** start and prints running after successful virsh exit. |
| virtualbox: same four actions with VBox parameter structs | Extract reusable VBoxManage logic from engine VirtualBox tests, VirtualBox HTTP agent and thot-runner/vbox. Execute against a sandbox-local VBox installation, per-unit VBox profile, ports and owned disk root. Map legacy vm_path/group/name, preserve machine-readable config, headless start, bounded poweroff and UUID-scoped cleanup. Require working kernel driver and supported nested backend. Unsupported Alpine builds stay unsupported; qualify a suitable guest image separately. |
| libguestfs: `disk_info(DiskSelector)`, `linux_rootfs_info(DiskSelector)`, `linux_tinycore_info(DiskSelector)` | Extract engine tests/libguestfs and tinycore helpers. Resolve disk_path/disk_name to staged files or owned VM disks. Open read-only, preflight appliance/tool support, preserve partition, usage, users/groups and Tiny Core initramfs detection and stderr failure summaries. |
| ssh: `get_host_info(SshParams)` | Move tests/ssh logic, host-key pinning, connection retry and output parsing to guest process. Resolve the authorized unit endpoint and secret; keep known_hosts in the unit workspace. Loopback refers to the sandbox owning the VM forwarding rule. |
| network: `nmap(NmapParams)` | Move tests/network argument validation and output capture. Require sandbox-local nmap and a declared reachable exercise endpoint under provider network policy. Preserve ports/top_ports exclusivity, exclusions and defaults. |
| stats: `regex_extract(RegexStats)`, `yaml_extract(YamlStats)` | Port tests/stats extraction, JSONPath, type conversions, missing samples, frequencies and percentile calculations. Stage only selected earlier result projections, including repetitions, in configured order. Preserve existing YAML stdout. |
| aggr: `select(SelectParams)`, `join(JoinParams)` | Move tests/aggr selection/comparison and process-field forwarding. Use the same prior-result projection the current engine presents. Preserve exactly-one selection errors, joined ordering and exit propagation. |
| import: `csv(CsvParams)` | Split tests/import_csv and csv_import into a read-only parser/row handler and engine-owned scheduling/projection. Stage only necessary headers and rows from the snapshotted CSV. Preserve identity by delivery or external ID, missing-row behavior and per-student overrides. Precompute coverage with the same parser before scheduling an overridden target; suppress a shared run only under the current coverage rule. Apply override to expedient projections, never to original evidence. |
| extern: `execute_custom(CustomProgram)` | A platform Rust adapter stages the professor's pinned program/assets and interprets .py/.sh or launches a compatible executable. Preserve key=value argument behavior, captured process output and guest-local artifact/VBox environment when supported. Professor code retains its language. Classify dependencies on daemon paths, sockets or networks during migration and report unresolved mappings. |

## Delivery sequence and completion gates

1. **Freeze compatibility fixtures.** Capture sanitized reference inputs and expected observations for every row, including shared deliveries, CSV partial coverage, missing submissions, dependencies, repeats, filters and original stream artifacts. Keep checks/rubrics as downstream consumers. Add golden request, event, negotiation and malformed-message fixtures alongside the shared engine/agent contract tests.
2. **Implement shared contracts and packaging.** Add workspace members, lockfile entries, SDK, serde schemas, catalogue generator and release build targets. Generate manifests *after* building target binaries. Ship catalogue, binaries and assets in the release and installer under a versioned Thot share directory. Test clean installation, upgrade and access to older pins. Build and execute on each claimed OS/architecture/libc tuple; link statically where practical. Tool versions, guest firmware, drivers and appliances belong to preparation/preflight.
3. **Implement negotiation and storage first.** Extend agent transport/vsock, executor and provider/client together. Exercise cache hit/miss, wrong target, missing dependency, corrupted chunks, cross-unit handles, lost acknowledgement, cancellation, process death, excess output and cleanup after interruption. Never use agent-reported paths as host destinations. Maintain bounded control responsiveness while transferring files.
4. **Wire both engine entry points.** Factor Alpine planning/task submission out of the application into engine and provider components. Route native plans from local jobs and daemon delivery executor/test_executor through that interface. Keep provider-private provisioning in the provider. Use the portable repository for local runs and an expedient writer for daemon runs. Test actual public CLI entry points and archives from before the migration.
5. **Ship libvirt first.** Replace the compact alpine-ova profile's script pin with catalogue operation references, preserving dependency graph, delivery filter and rubric. Keep baseline preparation distinct from testing; move platform-owned provisioning to the shipped profile, retaining professor preparation hooks. Remove the example Python package from the new template after parity. Validate synthetic, malformed and real OVA lifecycle on a configured nested KVM host. Record UUID consistency, converted disk identity, post-start state, shutdown method and cleanup. A nonbootable disk can pass a lifecycle assessment.
6. **Port remaining families by capability.** Land libguestfs, VirtualBox, SSH/network, then stats/aggr/CSV and the external-program adapter. Qualify VirtualBox on a configured host with a working sandbox-local VirtualBox backend. Validate split outcomes, negative cases and expedient parity before selecting each native route by default. Admit only qualified provider/family combinations; no silent host fallback.
7. **Cutover and rollback.** Add explicit project conversion producing a new directory and mapping report, including unportable absolute paths, credentials and networking. Keep old projects runnable with their pinned ABI while testing the new equivalent project. Roll back future runs using the previous release/profile, retain accepted run pins and never reinterpret archived observations. Remove legacy engine dispatch from new plans only after every reference passes parity, recovery and packaging gates.
8. **Publication gate.** Update CLI/config examples, installation catalogue paths, doctor diagnostics, deployment prerequisites, test reference and example README when each operation ships. Report supported tuples, capability failures, pilot run IDs and remaining gaps. Current documentation links this plan without presenting proposed flags or protocol messages as installed functionality.
