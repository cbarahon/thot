# Sprint plan: student inputs and virtiofs

**Status: Sprints 0–7 implemented; Sprint 8 qualification is in progress.** This plan schedules the [migration design](student-inputs-virtiofs-migration.md) as independently reviewable deliveries. Each sprint closes with merged code, compatibility notes, documentation and acceptance evidence. Retain the existing VSOCK chunk transfer until Sprint 8 passes.

## Sprint rules

- Target one to two weeks per sprint. Split any sprint that cannot be reviewed and validated independently.
- Keep old project schemas, Alpine protocol v2/v3, native ABI v1, reports and archives readable.
- Negotiate every new wire capability. Never silently downgrade a project requiring a capability.
- Feature-gate project-context bindings and virtiofs separately.
- Version the integrated feature as 0.2.1 only after the release gates below pass. Keep virtiofs opt-in if nested OVA qualification is incomplete.

## Sprint 0 — Baseline and compatibility fixtures

**Status: complete (baseline/host capability gate).** See [captured evidence](evidence/student-inputs-virtiofs-sprint-0-20261203.md). User-confirmed VSOCK OVA lifecycle qualification with `no-kvmapf` is the control. Alpine mount, read-only input, writable output, UID/GID, AppArmor-path access and a dedicated 64 MiB tmpfs quota passed the isolated virtiofs probe. Full-run peak-resource and acquisition-to-import timing series remain open as Sprint 8 comparison data; production Thot share lifecycle is not yet qualified.

**Goal:** Capture current behavior and qualify the host prerequisites.

**Scope:** Freeze representative projects, localized CSV, individual/group assignment files, local and Drive deliveries, ABI v1 modules, protocol v2/v3 sessions, reports and archives. Measure the large OVA lifecycle from acquisition through import and cleanup, including transfer time, peak resources and digests. Probe Proxmox Debian, libvirt, QEMU, virtiofsd, Alpine mount support, labels and UID/GID behavior.

**Existing qualification evidence:** The current VSOCK-based path has passed the real OVA lifecycle with multiple real student submissions after adding `no-kvmapf` to the Debian Proxmox guest. Preserve this configuration and its evidence as the control baseline. Sprint 0 should capture exact versions, run IDs, kernel command line, digests and timings if those records are available. Do not treat this evidence as qualification of virtiofs.

**2026-12-03 evidence update:** The report records host versions, compatibility fixtures and tests, the isolated guest probe, and user-confirmed VSOCK lifecycle qualification. One separate live run was interrupted by a host reboot and is not the successful qualification run. Quantified baseline performance remains for Sprint 8.

**Acceptance:** Fixtures replay with documented expectations. A test Alpine VM mounts read-only input and writable output shares. Choose a host-enforced output quota. Record the passed VSOCK baseline and virtiofs capability evidence.

**Dependencies:** None. Evidence-only work.

## Sprint 1 — Preserve optional roster properties

**Status: complete.** Implemented optional roster properties in CSV parsing and project-scoped SQLite persistence/export; added an empty-properties migration for existing databases; created `StudentContext`/`join_student`; and joined roster properties with single/list assignment locators in Alpine's validated roster. Focused tests cover leading-zero CSV values, storage round trips, legacy database migration, YAML properties, assignment locators, property origins, API JSON import/list plus project persistence, and archived CSV roster loading. Legacy clients remain compatible because absent `properties` deserialize as an empty map and empty maps are omitted from responses. Project archives preserve the roster file as-is; the archive extraction-to-roster test verifies the optional values after extraction.

**Goal:** Retain extra CSV columns and join roster plus assignments into one student context.

**Components:** Extend core StudentInput/Student and serialization with a serde-defaulted optional-property map. In thot-engine/student_csv.rs add parse_roster_csv returning canonical headers, untouched string properties and row diagnostics. Keep parse_students_csv as an adapter. Add student_context.rs with StudentContext and join_student. Update assignment models, database migration, student import/export, daemon serialization, and Alpine read_students_file/load_roster/validate_assignments. Preserve group projection, provider identity and source origins.

**Acceptance:** Optional fields round-trip with leading zeros. Existing DB rows and archives decode with empty extensions. Duplicate normalized headers, identity collisions and conflicting roster/assignment values report source locations. Website-only contexts are valid.

**Dependencies:** Sprint 0.

## Sprint 2 — Assignment guessing and named multi-file properties

**Status: implementation complete.** `thot-engine::assignments::guess_properties` now generates lower-case extension properties, sorts by filename and stable locator, promotes a key to lists for all populated students when any one has multiple values, retains stable selectors, and preserves reviewed resources, list order and group rows. Sandbox guess/import/get resolves named resources against inventory and joins them into student context. Daemon guess/import/get expose and retain the same resource rows while preserving the legacy OVA-only one-delivery fields; non-OVA files enter only the resource inventory. External-ID group imports expand for the legacy index and remain grouped in the review file. Directory projects persist reviewed resources in their assignment file; archive projects persist them in project-scoped SQLite state. Matching ambiguity is surfaced for review. The scalar-binding diagnostic acceptance belongs to Sprint 3, which introduces bindings and operation cardinality; Sprint 2 guarantees the list shape required for that validation.

**Goal:** Make automatic file assignment useful for mixed and multi-file submissions.

**Components:** Add guess_properties to thot-engine/assignments.rs and wire review/import/export through thot-cli/assignment_commands.rs and daemon APIs. Preserve stable provider IDs for duplicate display names. Generate lower-case extension keys, using file when absent. If any student has multiple files for a key, represent all populated values for that key as ordered lists, including singleton lists. Sort by filename and stable selector. Preserve manually named keys and reviewed list order.

**Acceptance:** Guesses remain reviewable and repeatable. Ambiguous student matches and duplicate filename candidates are surfaced. Guess/import round trips preserve groups and manual names. Property values are deterministic by filename and stable selector, and singleton values use lists whenever that key is multi-valued for any student. Sprint 3 validates scalar bindings against these lists.

**Dependencies:** Sprint 1.

## Sprint 3 — JSONPath parameter binding and operation manifests

**Status: implemented (native Alpine operation path).** Added shared `InputKind`, `Cardinality`, `ParameterSpec`, `Binding`, `BoundValue`, and `BoundTest` contracts; engine `parse_binding`, `compile_tests`, and `bind_test`; native catalogue parameter declarations for libvirt and stats; preflight selector/type/cardinality checks for v4 eligible students; and an effective test parameter section in `thot config show --effective`. v2/v3 values stay literal. Query-typed inputs stay literal in v4, and `{literal: ...}` escapes a string that would otherwise be a binding. JSONPath selectors must occupy the complete parameter value. Scalar zero/multiple matches and type mismatches are diagnosed before guest VM provisioning. See [the concrete contract](../architecture/test-parameter-bindings.md).

The existing OVA delivery parameter remains the compatibility adapter that provides its guest path. Sprint 3 types and validates resource selections; immutable acquisition and virtiofs file projection remain later sprints.

**Goal:** Resolve test parameter values from $.student with types declared by each operation.

**Components:** Add ParameterSpec, InputKind, Cardinality, Binding, BoundValue, BoundTest and origin data in thot-core. Add parse_binding, compile_tests and bind_test in the engine, using the existing JSONPath parser. Extend native operation manifests/catalogue with parameter types, required/default rules, list cardinality and file limits. Migrate libvirt and stats descriptions. Update project validation and effective-plan output.

**Compatibility:** New schema binds only a complete $.student selector. Existing schemas retain literal strings. Preserve literal JSONPath parameters used by operations such as stats/yaml_extract and define an explicit literal escape. Scalar parameters require exactly one match. Lists preserve selection order.

**Acceptance:** Validate indexed/filtered lists, missing values, scalar ambiguity, operation type mismatch, literal query parameters and unknown selectors before VM startup. No interpolation or arbitrary evaluation.

**Dependencies:** Sprint 1. Sprint 2 enables multi-file examples.

## Sprint 4 — Immutable host intake and leases

**Status: implemented for assignment-driven Alpine and daemon intake.** Added the `thot-delivery` scheme-aware `resolve_locator`, private run-scoped `ArtifactPool`, cloneable `InputLease`, explicit release, content-addressed deduplication and deterministic bounded tree manifests. Local `get_for_execution` now creates a private copy and rejects inventory changes during acquisition; the pool verifies snapshot size/count and digest, adopts it read-only and pins it until the final lease drops. Drive acquisitions retain provider ID/revision and use redacted authorization/remote errors. Alpine assignment deliveries share leases across consumers; the legacy daemon OVA adapter also receives an immutable local snapshot. Current guest staging remains VSOCK. See [the migration design](student-inputs-virtiofs-migration.md) for boundaries and later virtiofs steps.

**Goal:** Freeze selected inputs on the trusted host and pin them through all consumers.

**Components:** Extend thot-delivery with a scheme-aware resolver and run-scoped ArtifactPool/InputLease. Add resolve_locator, acquire and release. Local files are copied or reflinked to private immutable storage and hashed. Drive inputs retain provider ID/revision and are downloaded privately. Directories get bounded deterministic manifests. Deduplicate identical provider revisions/content. Keep credentials host-side and preserve the legacy Drive name adapter.

**Acceptance:** Mutable source changes cannot alter acquired bytes. Changed provider revisions and failed acquisition have infrastructure outcomes. Cancellation and shared consumers cannot prematurely release an input. Credentials and signed URLs never enter test parameters or portable logs.

**Dependencies:** Sprints 1 and 3.

## Sprint 5 — Host virtiofs lifecycle and agent negotiation

**Status: implementation complete; host acceptance is under Sprint 8.** Added a per-unit exchange manager with immutable input exports, a host-mounted tmpfs bounded by byte/inode limits, owner journals, durable journal replacement and reboot recovery. Libvirt launch attaches the two virtiofs devices with shared memfd memory. Protocol 4 is negotiated only when enabled; the guest validates the authenticated unit, mounts fixed tags read-only/writable, verifies the input manifest digest and returns `ExchangeReady`, rolling back mounts on readiness failure. Sprint 6 switched selected input delivery to these shares in opt-in mode. The default remains VSOCK. Enabling this mode currently requires the runner process to have root privileges for per-unit tmpfs mounts.

**Goal:** Expose selected files read-only and bounded output space writable to Alpine.

**Components:** Add apps/thot-alpine-poc/share.rs with probe_exchange, prepare_exchange, attach_exchange, close_exchange and recover_exchanges. Update settings, preflight, baseline identity, student domain creation and cleanup. Create unit-private exports and ownership journals. Enforce input read-only at host boundary and output quota for bytes/files/inodes. Extend sandbox_protocol with a new negotiated Alpine version/capabilities and guest mount-ready response. Keep existing protocol decoders. Update agent to mount fixed tags, validate unit/session identity and report exchange readiness.

**Acceptance:** Guest root cannot change input. Output is writable only for its unit and quota is enforced by host. Two units cannot see each other's shares. Partial startup, reboot and mount failures clean up owned resources or leave an explicit recoverable journal. Feature is opt-in.

The current implementation uses fixed guest mount points `/run/thot/inputs` and `/run/thot/outputs`, guest UID/GID 1001, and defaults to a 64 MiB/1,024-inode tmpfs output cap. Opt-in currently requires the runner process to run as root; this differs from the documented normal unprivileged `thot run` workflow, so use only in a controlled environment and preserve the default VSOCK mode. The production mount, isolation, partial-startup and reboot-recovery gates still need execution on the nested KVM host. Code compilation alone is not Sprint 5 acceptance evidence.

**Dependencies:** Sprints 0 and 4.

## Sprint 6 — Bind test inputs and collect outputs

**Status: implementation complete; qualification is under Sprint 8.** The Alpine runner resolves typed file/directory bindings to selected immutable leases, exports only those inputs, projects legacy `/work` paths read-only, and keeps VSOCK delivery for non-virtiofs compatibility. Native ABI v2 declares per-attempt outputs; the SDK produces a manifest, the agent verifies files independently, and the host streams verified bytes into the run repository before protocol-v5 acknowledgement. Output references and attempt evidence are journaled before acknowledgement. A packaged `thot.test.output-fixture` module now exercises declared-file output collection near the default quota. It is a qualification fixture, not a production assessment operation. The broader negative-path matrix and nested-KVM qualification remain open; keep virtiofs opt-in.

**Goal:** Execute old and new tests using shared input paths, then securely publish declared artifacts.

**Components:** Change execute_project to compile student bindings and acquire required inputs before VM startup. Remove filename-filter decisions as the only VM scheduling signal. In executor.rs/native_plan.rs add project_inputs and build_invocation. Preserve guest path compatibility for current OVA modules. Extend thot-test-sdk with versioned output specs. Add finalize_outputs, collect_outputs and put_artifact_stream in the provider/repository path. Collect files only after test completion using trusted directory-relative, no-symlink access; verify type, size, digest and quota. Commit output manifest and result idempotently before VSOCK acknowledgement. Keep ABI v1 for compatible modules and add ABI v2 only for declared file outputs.

**Acceptance:** Existing OVA tests use the same path from read-only shared input. A module can emit a declared file. Traversal, symlink, special, hard-link, oversized and forged outputs are rejected without publishing partial artifacts. Duplicate identical acknowledgements replay safely; conflicting manifests fail. Cancellation cannot produce a complete grade.

**Dependencies:** Sprints 3–5.

## Sprint 7 — Expedients, reports, daemon and archives

**Status: implementation complete; host acceptance remains to be exercised.** The daemon now has a native run adapter that calls the same `thot-kvm-alpine::run_with_id` path as the CLI, so both modes use the same `StudentContext` join, JSONPath compiler, input leases, native execution and result repository. Daemon run state is persisted in `native_sandbox_runs`; completed results and verified content-addressed artifacts are available through the sandbox run API. JSON, CSV and HTML reports support instructor, student and redacted export projections. Binding errors, missing selected values, and infrastructure failures are distinguished in run state or per-student result data. Run archives retain artifact/evidence references and are verified without a live mount. The full run archive remains instructor-only; student/export views are report projections rather than redacted ZIP archives. Legacy `VMActivityProject` APIs, database rows and reports remain separate and readable. New legacy expedients omit raw `student_context`; historical reports containing that additive field remain readable. Workspace formatting and compilation pass; run-level acceptance on the configured KVM host remains pending.

**Goal:** Make student context and artifact evidence consistent across local and daemon evaluations.

**Components:** Use the same context/compiler in CLI and daemon adapters. Persist origins, selected provider IDs/revisions, digests and per-attempt parameter projections. Add explicit private/student/export projections. Update delivery_run_service/delivery_executor, results APIs, JSON/CSV/HTML reports, archives and documentation. Add redaction rules for raw roster, credentials, private URLs and unused attributes. The daemon's native adapter uses the existing runner library directly and stores lifecycle state independently from legacy VirtualBox expedients.

**Acceptance:** CLI and daemon plans bind the same inputs. Reports distinguish missing values, binding errors and provider infrastructure failures. Archive round trips preserve artifacts and evidence without a live mount. Old archives, DB rows and reports remain readable.

**Dependencies:** Sprints 1–6. Reporting scaffolding can begin after Sprint 1.

## Sprint 8 — Qualification, rollout and legacy retirement

**Status: in progress.** The first full-size attempt on 2026-12-04 selected the exact 11,963,662,848-byte OVA and completed its immutable Drive acquisition. At the last reachable host sample, Thot was copying and hashing the first unit's per-unit virtiofs export; no student VM or output tmpfs was visible in that sample. Host memory showed 11,722,208 KiB available and the root filesystem had 75,117,989,888 bytes free. The host then became unreachable over both IPv4 and IPv6. Its final run state, cleanup state and whether a guest launched after the last sample are unknown. Do not count this as a passed or failed VM lifecycle. A distinct clean-install main-branch run on 2026-12-05 passed the complete lifecycle with an 8,487,809,024-byte local OVA over virtiofs; its lowest sampled `MemAvailable` was about 1.3 GiB, below the defined 2 GiB threshold. See the [new partial qualification evidence](evidence/ova-screening-main-qualification-20261205.md) and [earlier attempt evidence](evidence/student-inputs-virtiofs-sprint-8-20261204.md). Neither run closes the concurrent, cancellation, recovery, paired-transport or threshold gates.

**Goal:** Prove correctness, performance and recovery before changing defaults.

**Qualification thresholds (set before the run):** use identical host, agent, guest baseline and OVA for both transports. Require exact SHA-256 equality at host lease, guest-visible input and import result. For a paired run, require virtiofs input-ready time at least 20% below VSOCK's final staged-file time and full time to completed import no more than 10% slower than VSOCK; otherwise keep VSOCK as the default and investigate. During either run require at least 2 GiB `MemAvailable` and 20 GiB free on the storage filesystem, with no OOM, kernel APF warning or unexpected host restart. Report acquisition separately from per-unit export, guest input-ready, import, start/stop/destroy and cleanup.

**Scope:** Run the real 11,963,662,848-byte OVA through import/start/stop/destroy over the new virtiofs path. Compare full time to completed import, peak resources, SHA-256, disk traffic and cleanup against the already-qualified VSOCK baseline from Sprint 0; a paired VSOCK rerun is needed because the captured Sprint 0 throughput is only a partial interval and uses a different OVA size. Repeat with multiple students, duplicate/shared submissions, near-quota outputs, cancellation and restarts. Keep Debian `no-kvmapf` enabled for the comparison and observe kernel/APF evidence separately. Test supported host/agent version pairs and rollback.

**Acceptance:** Repeated valid OVA runs over virtiofs complete with matching digest, no delivery chunk messages, clean share/domain teardown and no cross-unit access. Demonstrate equivalent grading outcomes to the passed VSOCK baseline. Cancellation/reboot leaves no unowned domain, mounted export or partially committed artifact. Set quantitative performance thresholds before qualification and report achieved values. Document rollback preserving old runs. Remove legacy chunk transport only after its compatibility window closes.

**Dependencies:** Sprints 0–7.

## Integrated release gate

Release 0.2.1 after Sprints 1–7 and the compatibility portion of Sprint 8 pass. Keep virtiofs opt-in unless the real nested OVA qualification passes. If performance or host qualification remains open, release the authoring and binding features separately from the transport default. Every sprint must migrate old persisted data with defaults, version wire changes, and provide idempotent cleanup for host-created filesystems and domains.
