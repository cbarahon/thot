# Case 3 — Complete test migration

**Status:** Local validation is recorded for [Sprint 1 planning](sprint-1-contract-evidence.md), [Sprint 2 process dispatch](sprint-2-process-evidence.md), [Sprint 3 Bash and delivery](sprint-3-bash-evidence.md), [Sprint 4 external execution](sprint-4-external-evidence.md), [Sprint 5 data operations](sprint-5-statistics-evidence.md), [Sprint 6 network observations](sprint-6-network-evidence.md), [Sprint 7 HTTP operations](sprint-7-http-evidence.md), [Sprint 8 REST operations](sprint-8-rest-evidence.md), [Sprint 9 disk inspection](sprint-9-disk-evidence.md), [Sprint 10 libvirt lifecycle](sprint-10-libvirt-evidence.md), and [Sprint 11 VirtualBox safety simulation](sprint-11-virtualbox-evidence.md). Sprints 1–7 passed local validation; Sprints 8–11 have local implementation evidence with full workflow replay and host qualification still open. Real guest and host qualification remain open. This plan covers the [approved standalone CLI](../reference/tests-reference.md#standalone-cli-contract), [ADR 0016](../decisions/0016-standalone-test-cli.md), [assessment configuration](../configuration.md#ordered-workflow-and-test-settings) and all test operations identified below. The previous [Bash](001-bash-hello-world_migration-plan.md) and [OVA](002-ova-screening-kvm-debian_plan.md) cases supply regression workflows.

## Baseline and completion target

Compared local `main` at `45d01b5` (also the local `origin/main` tracking ref) and `handtime-use-case` at `6aa364e` with `on-demand-arch` at `1426065` (runtime baseline `7e8c8fc`). The unit counted is a distinct, case-sensitive assessment operation ID. Count a module and its legacy adapter once. A helper function alone cannot make a test selectable.

| Inventory | Count | Work remaining |
| --- | ---: | --- |
| Packaged on all three branches | 6 | Migrate the current handlers and restore missing input modes |
| Packaged on main, module-only here | 1 | Expose disk inventory in the planner and release |
| Other main operations unavailable here | 15 | Restore two dormant operations and port 13 others |
| Additional HandTime operations absent here | 5 | Port two HTTP and three REST operations |
| Native operation added on this branch | 1 | Migrate Bash and preserve submitted process results |
| Engine operations on this branch | 3 | Retain lifecycle semantics and exercise them with both interfaces |

**Target: 28 executable operation IDs**, including one qualification fixture, plus three engine steps and general project-defined `extern/<id>` support. Today seven native IDs and three engine steps are selectable. Of the 22 IDs on main, **16 lack a selectable equivalent**. All five additional HandTime IDs are absent from this branch, bringing the selectable gap to **21**. No inventory row implies that the new CLI is implemented. Keep the fixture in a qualification catalog if excluded from production.

### Audit method

Compare the `operations` maps in all three revisions of `packaging/native-tests/*.json` with `planner_outputs` on this branch. Check the actual dispatchers in `apps/thot-test-modules/src/` and the fixed contract list in [core planning](../../crates/thot-core/src/sandbox_contracts/planning.rs). On main also review `crates/thot-engine/src/tests/mod.rs` and its adapters, `crates/thot-test-logic/src/`, `apps/thot-virtualbox-agent/src/agent.rs` and `examples/*/extern/`. Use `git show 45d01b5:<path>` for sources absent here. Repeat the comparison before release and record new differences.

The following read-only audit reproduces the package comparison from the repository root. Supply the intended release revision in place of `1426065` for later audits.

```sh
python3 - <<'PY'
import json, subprocess
def ids(rev, field):
    paths = subprocess.check_output(
        ["git", "ls-tree", "-r", "--name-only", rev, "packaging/native-tests"],
        text=True).splitlines()
    return {op for path in paths if path.endswith(".json")
            for op in json.loads(subprocess.check_output(
                ["git", "show", f"{rev}:{path}"])).get(field, {})}
old = ids("45d01b5", "operations")
hand = ids("6aa364e", "operations")
current = ids("1426065", "planner_outputs")
print("shared", sorted(old & current))
print("pending", sorted(old - current))
print("HandTime additions pending", sorted(hand - old - current))
print("branch additions", sorted(current - old - hand))
print("total executable IDs", len(old | hand | current))
PY
```

`aggr/checks` is a check. `libguestfs/linux_livefs_info` appears as a reporting label on main without a dispatched operation. Neither adds a test. Keep `import/csv` **as a test** distinct from the assessment check of the same name. Exclude unit tests, student submissions, preparation scripts and unimplemented examples from the native count.

## Operation backlog

Sprint numbers indicate the first required acceptance milestone. All executable rows also require the common contract and final release gates. Provider assignments below are proposed qualification targets. The current [operation reference](../reference/tests-reference.md) records shipped availability.

### Existing branch operations

| Operation | Sprint | Migration and evidence |
| --- | --- | --- |
| `delivery/acquire` | 3 | Keep engine-owned. Verify local and remote availability, digest, missing assignments, permission failures and read-only shares. |
| `delivery/transfer` | 3 | Keep engine-owned. Verify size and digest before use, isolate each student and reject changed inputs. Preserve format information for disk readers. |
| `delivery/release` | 3 | Keep engine-owned. Verify final-node ordering, durable cleanup after consumers, cancellation and retention of originals and evidence. |
| `bash/run` | 3 | Alpine. Replace SDK capture files and UID/path assumptions. Preserve literal ordered arguments, empty lists, timeout, signal, binary streams and background-child cleanup. |
| `libvirt/import_ova` | 9 | Debian. Retain archive checks, disk order, resource caps, firmware, network isolation and ownership journal. Restore optional caps with explicit defaults. Never unlink a caller's original archive. |
| `ova/inspect_disks` | 9 | Debian. Expose both direct OVA and imported VM inventory. Reject conflicting sources. Preserve disk IDs, partition identity, OS hints and limitations. |
| `libguestfs/linux_rootfs_info` | 9 | Debian. Restore standalone disk, OVA and imported modes including whole-image discovery and partition-specific Btrfs evidence. |
| `libguestfs/windows_system_info` | 9 | Debian. Restore all three sources with required partition selection. Compare offline registry, recovery, encryption and ambiguous-root evidence. |
| `libvirt/boot_capture` | 10 | Debian. Preserve disposable overlays, private EFI state, OCR, partial results and cleanup. Restore detection without selection. Reconcile catalog positions 1–256 with executable 1–32 using the executable limit. Restore up to 56 diagnostic frames from main only with matching declarations and budgets. |
| `libvirt/destroy_vm` | 10 | Debian. Verify UUID, owned paths and NVRAM before deletion. Exercise interrupted imports, stale attempts and repeated cleanup without touching unrelated domains. |

### Pending migration from main

| Operation | Sprint | Source and acceptance target |
| --- | --- | --- |
| `libguestfs/disk_info` | 9 | Existing `disk.rs` handler, absent from the planner. Register standalone disk input, optional matching basename, supported formats, filesystem inventory and optional usage. |
| `libguestfs/linux_tinycore_info` | 9 | Main `disk.rs` and legacy Tiny Core adapter. Restore bounded initramfs discovery, version, architecture, boot partition, users and groups. Cover absent, ambiguous and malformed images and document overlay exclusions. |
| `libvirt/start_vm` | 10 | Dormant `lifecycle` arm here. Restore dispatch, catalog and CLI. Verify ownership, already-running state and actual transition to running. |
| `libvirt/stop_vm` | 10 | Dormant arm here. Restore graceful shutdown, bounded fallback, already-off behavior and final-state evidence. |
| `test/output_fixture` | 2 | Main `output_fixture.rs`. Restore deterministic `fixture.bin` (byte 0xA5, 1–65,011,712 bytes). Verify content, digest, required output, rejected oversize and missing file. |
| `stats/regex_extract` | 5 | Main `stats.rs` and `statistics.rs`. Restore ordered test selectors, property, regex, typed conversions, summaries and missing-match diagnostics. |
| `stats/yaml_extract` | 5 | Same sources. Preserve JSONPath selection, legacy `JSONPath` spelling, typed summaries and malformed structured input handling. |
| `aggr/select` | 5 | Main `aggregation.rs`. Restore selector order, property, comparison and value defaults, no-match handling and selected child outcome. |
| `aggr/join` | 5 | Same source. Preserve filters, stream separation, ordering and nonzero source results. |
| `import/csv` | 5 | Main `csv_import.rs`. Preserve 16 MiB limit, exactly one of `external_id` and `delivery_name`, quoting, missing and duplicate row handling and imported process evidence. |
| `network/nmap` | 6 | Main `network.rs`. Retain validated host, mutually exclusive port selections, exclusion option and bounded structured findings. Qualify against isolated synthetic lab services only. |
| `ssh/get_host_info` | 6 | Main `ssh.rs`. Restore host, port and account selection, host-key verification, bounded hostname, distribution, kernel, memory and disk evidence. Replace context-derived trust paths and plaintext password arguments. |
| `VirtualBox/import_ova` | 11 | Main `virtualbox.rs` and agent. Validate staged appliance, unique owned name, registration, resource and isolation settings. Record identity before dependent work. |
| `VirtualBox/start_vm` | 11 | Verify owned machine identity, headless startup and running state. |
| `VirtualBox/stop_vm` | 11 | Verify shutdown, bounded power-off fallback, already-stopped handling and state evidence. |
| `VirtualBox/destroy_vm` | 11 | Verify ownership before unregistering and deleting owned files. Exercise partial imports, restart cleanup and unrelated machine preservation. |

### Pending migration from handtime-use-case

The HandTime catalog contains all 22 main IDs plus the five below. Inspect `6aa364e:packaging/native-tests/{http,rest}.json` and `6aa364e:apps/thot-test-modules/src/{http,rest,http_session,http_evidence}.rs`. The branch also changes Cargo dependencies, agent capabilities, release automation and installation. The [example](../../examples/handtime/configuration.thot.yaml) is already present here in the older format. Its workflow nodes reuse operations and do not increase the count.

| Operation | Sprint | Source and acceptance target |
| --- | --- | --- |
| `http/request` | 7 | `http.rs::run`. Return status, effective URL, elapsed time, redirect chain, body and header matches, cookie names and truncation. Exercise separately from the example. |
| `http/collect` | 7 | `http.rs` and `http_evidence.rs::collect`. Retain bounded body and metadata artifacts plus a preview. Cover all four website nodes. |
| `rest/request` | 8 | `rest.rs::run`. Return JSON validity, expected status match, selected headers and assertion results. Exercise separately from the example. |
| `rest/collect` | 8 | `rest.rs` and shared collector. Preserve query, body and session semantics and evidence for 14 nodes. |
| `rest/request_from_result` | 8 | `rest.rs` and the on-demand engine binding code. Select a single identifier from earlier evidence and safely apply it to a path segment or body field for eight nodes. |

### External tests and examples

Sprint 4 restores general external execution. Map main's path-based references to IDs under `definition/extern/`. Execute verified guest payloads only. Legacy host execution, daemon control and project module manifests are migration inputs, never implicit trust grants.

| Main example under `examples/` | Sprint | Required disposition |
| --- | --- | --- |
| `kvm-alpine-poc/extern/tests/check-syntax.sh` | 4 | Convert to named input and verify syntax observations and dependency gating. |
| `kvm-alpine-poc/extern/tests/check-sum.sh` | 4 | Preserve arguments, exact output and child status for the three synthetic submissions. |
| `kvm-alpine-poc/extern/modules/sum-check/entrypoint.sh` | 4 | Convert manifest-based entrypoint to a declared external executable and compare evidence. |
| `ova-screening-kvm-debian/extern/modules/libvirt-vm/entrypoint.sh` | 10 | Exercise its import, start, stop and destroy behavior through the corresponding owned native operations. Document the replacement mapping. |
| `vm-activity-poc/extern/tests/vm_start_time.py` | 11 | Migrate the Python interface, HTTP readiness timing and evidence files. Restrict VM actions to the owned fixture and verify cleanup on timeout. |

`examples/sandbox-contracts/project.authoring.yaml` references `extern/tests/binding-fixture.sh` without a tracked executable on main. Supply a synthetic replacement in sprint 4 to verify bindings. Keep the missing source explicit in the parity report.

## Sprint plan

Use the sequence below as delivery order. Dependencies are the minimum prerequisites for starting integration. Each sprint closes only after its operation rows and exit criteria pass. Record the revision, environment, commands, results, open defects and evidence links in the [tracker](tracking.md). No dates or staffing assumptions are required.

### Programmer workflow

Paths below are repository-relative. Module filenames refer to `apps/thot-test-modules/src/`, agent filenames to `apps/thot-alpine-agent/src/` (shared Alpine and Debian targets), and engine filenames to `crates/thot-engine/src/`. Read missing sources with `git show 45d01b5:apps/thot-test-modules/src/stats.rs` or `git show 6aa364e:apps/thot-test-modules/src/http.rs`. Port the measurement logic and fixtures, keeping retired crates outside the active dependency graph.

For every operation, register its binary in `apps/thot-test-modules/Cargo.toml` (automatic discovery is disabled), add the operation, parameters, flags, provider and planner outputs to `packaging/native-tests/`, and update artifact declarations where applicable. Test the parser and measurement separately, then invoke the compiled binary from `apps/thot-test-modules/tests/` with synthetic inputs. Compare exact arguments, stream bytes, status, redactions and artifacts. Add a planner acceptance case and a rejection case in `planning/tests.rs`. Document the operation and its compatibility in `docs/reference/tests/`.

**Keep hardware off the early critical path.** Sprints 1–8 use direct processes, fake agent channels, temporary workspaces and isolated synthetic services. Queue actual guest runs for sprint 12. Sprints 9–11 contain all disk, OVA and VM implementation work. Use recorded or simulated provider responses before testing those sprints on hardware. Track host qualification separately from local completion.

### Sprint 1 — Freeze the contract and compile plans

**Scope:** All 28 executable contracts, `extern/<id>` and three delivery nodes. Use `bash/run`, `libvirt/boot_capture` and `rest/request_from_result` as schema-only fixtures for repeated values, artifacts and dependent inputs.

1. In `planning/mod.rs::compile_resolved` and `validate_operation_requirements`, select the contract before building nodes. Extend `planning/workflow.rs::compile`, `bind` and `bind_result` to retain ordered switches and typed bindings. Keep the existing paired disk selector rule scoped to disk identity.
2. Keep the serialized binding separate from the final argv. Implement a shared encoder called after `execution.rs::native_parameters` resolves guest paths. Add round-trip vectors to `planning/tests.rs` and digest sensitivity checks around `recovery.rs::execution_digest`.

Start from the inventory. Defer disk and VM fixtures to sprints 9–11. Capture synthetic reference observations from the three baselines before replacing handlers. Record differences in names, optional parameters, field types, diagnostics and failure semantics. Preserve legacy fixtures for comparison.

- Extend `crates/thot-core/src/on_demand/`, `native_test.rs`, `sandbox_contracts/planning.rs` and `crates/thot-engine/src/planning/`. Version the new process interface separately from existing process ABI 3, request schemas 1/2, catalog metadata and assessment schemas. Declare single versus multi-operation entrypoints, allowed switches, parameter types, output limits, provider capabilities and risk requirements. Replace fixed operation and boot-only artifact restrictions with validated per-operation contracts. Maintain a trusted internal registry.
- Parse node `flags` and external declarations. Reject unknown, repeated, bundled, prefixed or non-letter switches, invalid paths, NUL, conflicting sources, reserved `output_dir` and missing values. Resolve requiredness, defaults, ranges, ordered lists, file and directory staging, same-platform dependencies and paired `from_result` selectors. Preserve skipped and unavailable outcomes.
- Build an argument vector without a shell. Emit the operation selector only for multi-operation binaries, then short switches in user order, then `--parameter_name value` pairs sorted by ASCII name. Preserve underscores, UTF-8, empty values, spaces and leading dashes. Repeat list options in order, omit empty lists, encode booleans explicitly and structured values as compact JSON. Append `--output_dir PATH` only for declared artifacts. Bound argument sizes before spawn.
- Freeze the selected interface, executable bytes or immutable verified reference, hashes, bindings, flags, resource settings and outputs in the execution plan. Include them in digest and recovery validation. Resolve attempt-local paths at dispatch. Never put secrets in arguments or snapshots.

**Exit:** Golden vectors reproduce the [reference example](../reference/tests-reference.md#from-assessment-yaml-to-command-line-arguments) exactly. Invalid plans fail before guest allocation. Changing a flag, executable or interface changes the execution digest. Old plans select their original interface without trial execution.

### Sprint 2 — Run ordinary processes and collect evidence

**Scope:** `test/output_fixture` and the common execution path for internal and external processes.

1. Add the interface discriminator to `crates/thot-core/src/sandbox_protocol.rs` and propagate it from `execution.rs::native_module_offer` through `native_plan.rs::offer`, `seal` and `check_task`. Bind the verified operation to the announced attempt before launching it.
2. In `executor.rs::execute_task`, branch before decoding an SDK request. For standalone launches use the frozen argv, concurrent pipe readers and a deadline covering descendants. Reuse `capture.rs` for stream storage and `output.rs` for verified reads. Connect the resulting manifest to `execution.rs::pull_native_outputs` and `sandbox_repository/on_demand.rs::validate_artifact_commits`.
3. Port main's `output_fixture.rs::run` to accept `--size_bytes` and `--output_dir`. Generate chunks without allocating the whole file. Compare returned hashes to a separately generated reference.

Depends on 1. Update `crates/thot-engine/src/execution.rs`, guest `native_plan.rs`, `executor.rs` and output handling for both KVM agents. Keep legacy decoding separate. Verify offers, identity, capabilities, digest, path containment and quotas before launch. The agent retains execution identity. Provide EOF on stdin and an optional bounded progress descriptor. Never parse ordinary stdout as SDK events.

- Move concurrent byte capture, independent truncation flags, wall deadlines, cancellation, process-group cleanup and reaping into the agent. Preserve binary data. Distinguish spawn errors, signals, agent disconnects, test exits and inner deadlines.
- Provision fresh output roots. Enforce storage limits during execution. Validate required and optional files and directories, file counts, aggregate sizes, type, containment, link rejection and overlapping paths. Hash, transfer, verify and commit manifests atomically. Reject tampered or incomplete evidence. Port the output fixture and exercise interruption during transfer.
- Add optional Rust CLI helpers in `crates/thot-test-sdk` for parsing, standard statuses, YAML diagnostics, progress and output handling. Keep direct execution possible without the SDK. Build development releases with the new catalog generator and installer path now so later sprints test installed artifacts.

**Exit:** A plain executable, a Rust helper-based executable and the output fixture run from a shell and through each simulated agent. Cover 0, 1, maximum and maximum-plus-one fixture sizes, missing files, malicious paths, simultaneous oversized streams, closed progress channel, timeouts and orphan processes. Verify byte and digest equality for accepted evidence.

### Sprint 3 — Preserve outcome semantics and migrate Bash

**Scope:** `delivery/acquire`, `delivery/transfer`, `delivery/release`, `bash/run` and downstream consumers of exit codes.

1. Trace the delivery branches of `execution.rs::execute`, `stage_delivery`, `publish_acquired_delivery` and `close_guest_for_release`. Pass the selected guest path to the executable. Verify the delivery digest once more before consuming a retained file.
2. Refactor `bash.rs::run` and `invoke` to accept `--script` and repeated `--args`. Keep `bash -- SCRIPT ARG...` semantics. Move the current `drain` and timeout responsibilities into the shared supervisor. On the new path replace Bash-specific SDK result decoding and `pull_capture` assumptions.
3. Extend `AttemptCommit`, `Attempt` and `commit_attempt` in `sandbox_repository/on_demand.rs`. Default new fields for historical data. Adapt `execution.rs::prerequisite_failure`, `grading.rs::evaluate`, `crates/thot-reporting/src/{saved,projection,statistics,grades}.rs` and their tests to distinguish runner failure from a child observation. Add regressions in `execution/scheduler_tests.rs` and `grading/tests.rs`.

Depends on 2. Integrate all three delivery steps and `bash/run` on Alpine. Replace hardcoded capture paths, UID and SDK metadata requirements. Keep isolation enforced by the agent. Separate runner completion from the submitted program's raw streams, exit and signal. Specify a versioned child-result record in an agent-verified declared output for wrappers that need both statuses. Preserve the observed child status in existing check bindings.

Implement the [exit-code table](../reference/tests-reference.md#exit-codes) across execution, persistence, grading, reporting and CLI diagnostics. Require assigned internal statuses 0–10 and 101–114, leaving 115–119 unused. Flag unknown internal codes as contract violations. Show probable infrastructure cause, test, attempt, original code and available stderr. Leave dependent grades pending for infrastructure failures. Treat external code collisions as review hints. Never retry or penalize solely from an advisory number. Give supervisor evidence precedence.

**Exit:** Reproduce the Bash division assessment, including expected child status 99. A submitted script exiting 101 remains a student observation. An internal missing-tool exit 101 leaves the grade pending. Test all assigned codes, reserved and unknown values, timeout, cancellation, transfer corruption, retry exhaustion, release and offline `thot run checks` against old and new saved runs.

### Sprint 4 — Project-defined external programs

**Scope:** `extern/<id>`, the three Alpine scripts and synthetic binding fixture listed above. Leave VM-dependent examples for sprints 10–11.

1. Read main's `crates/thot-engine/src/tests/extern.rs::resolve_external_script_path` for containment rules. Reuse the digest and project-root validation patterns in `planning/mod.rs::resolve_scripts` while keeping per-attempt test payloads separate from preparation. Resolve an external ID before the installed-catalog lookup in `planning/workflow.rs::compile`.
2. Extend `execution.rs::native_module_offer` and `native_plan.rs::check_chunk` to stage only the declared payload. Verify it again when sealing. Bind the prepared interpreter or executable to the operation, pass arguments individually and reject missing executable permissions. Check `recovery.rs::verify_tools` against frozen bytes after editing the project.
3. Convert the syntax and sum fixtures from positional arguments. Move expected-value comparisons to assessment checks. Use the binding fixture to echo argument boundaries and compare them to the sprint 1 vectors.

Depends on 3. Implement `extern.<id>` discovery, type and flag declarations, optional SHA-256 pinning, executable permissions and immutable payload staging under the project boundary. Reject traversal, symlinks, changed bytes, undeclared inputs and unsupported interpreters. Prepare dependencies in the guest. Keep the executable protected from modification and separate from student data. Support scripts and compiled programs without requiring the native ELF manifest or a Rust wrapper.

**Exit:** Convert the Alpine examples and binding fixture above. Exercise a Python and a compiled example, flags, repeated arguments, staged directories, declared artifacts, missing dependencies and cancellation. An external exit 101 preserves raw evidence and produces a review hint. Demonstrate that host project executables never run on the host during validation.

### Sprint 5 — Statistics, aggregation and CSV

**Scope:** `stats/regex_extract`, `stats/yaml_extract`, `aggr/select`, `aggr/join` and `import/csv`.

1. Start with main's `apps/thot-test-modules/src/stats.rs::run` and `crates/thot-test-logic/src/{statistics,properties,aggregation,csv_import}.rs`. Extract pure functions and their tests into active modules. Replace selector string concatenation with validated repeated `--tests` options. Keep `property`, `data_type`, `regex` and `JSONPath` conversions at the CLI boundary.
2. Use `execution.rs::committed_observations` and `read_verified_stream` to build a versioned `--results_file` fixture containing ordered test IDs, observed status and selected properties. Reject uncommitted inputs and define behavior for binary streams before evaluation. Route to `summarize_results` or `aggregation::run`. Propagate a selected source's nonzero exit as observed data.
3. Split CSV file validation from `parse_process_result`. Bind `--filepath` to staged content. Exercise quoted delimiters, line breaks, missing columns and the 16 MiB boundary without consulting the assessment check implementation.

Depends on 3. Port the five data operations and the relevant main `thot-test-logic` routines into active workspace crates. Keep product dependencies outside retired code. Replace SDK `prior_results` with an explicit bounded read-only input file containing only the selected committed observations. Declare its CLI parameter and schema, preserve source order and provenance, and reject future, cross-student or cross-platform references. Handle missing, skipped, truncated and failed sources explicitly. Keep imported or selected exit statuses separate from process status.

**Exit:** Compare each operation with synthetic main fixtures for multiple selectors, number/text/date/datetime conversions, regex and JSONPath failures, comparison operators, ordering, CSV size and duplicate keys. Verify an imported 101 cannot become a runner infrastructure error. Confirm deterministic replay and no disclosure of unrelated students' rows.

### Sprint 6 — Network-dependent observations

**Scope:** `network/nmap` and `ssh/get_host_info`. These operations need controlled service fixtures, independent of VM import and startup.

1. Port main's `network.rs::{validate,validate_ports,parse_open_ports}` as separately tested functions. Replace the SDK boundary with typed CLI inputs. Validate selection conflicts before starting a helper and map its bounded output to facts. Use recorded helper responses for success, failure and truncation tests.
2. Port `ssh.rs::{collect_host_info,verify_host_key,read_stream_limited}`. Replace `known_hosts_path(run_id, unit_id)` with caller-supplied protected storage. Keep connection and read deadlines. Compare hostname, distribution, kernel, memory and disk fields with synthetic responses.
3. Check platform policy in `planning/mod.rs::validate_operation_requirements` and advertised capabilities in `executor.rs::capabilities`. Confirm that registration alone never enables guest networking.

Depends on 4. Qualify the two network-dependent operations only in an explicitly permitted, isolated lab profile. Keep default restrictions intact. Declare preparation packages and policy checks before allocation. Resolve legacy `exclude-ports` spelling during conversion. Replace SSH `pass` arguments with a protected credential reference and supply an isolated trust store without exposing student or run identity. Document migration of existing projects and refuse insecure credential transfer.

**Exit:** Use controlled fixtures for policy denial, unavailable network, missing tools, changed host key, authentication failure, timeout and successful bounded observations. Distinguish a measured negative finding from an unavailable prerequisite. Confirm no secrets in argument vectors, plans, progress, evidence or reports.

### Sprint 7 — HTTP requests, shared client and collection

Depends on 2, 3 and 6. Port `http/request` and `http/collect` from HandTime. Build reusable components for all five web operations before adding REST.

1. Compare `git diff 45d01b5 6aa364e -- Cargo.toml apps/thot-test-modules/Cargo.toml`. Bring over compatible blocking HTTP, TLS and cookie dependencies. Register `thot-test-http` with the `network.http-request` capability. Check `executor.rs::capabilities` and provider declarations together. Network denial must fail preflight for these tests.
2. Extract typed options from `http.rs::run` and `http_evidence.rs::{url,allowed_hosts}`. Accept either `url` or `base_url` plus an origin-relative `path`. Reject credentials, conflicting inputs and forbidden origins. Preserve approved hosts, validated `host_header`, HTTP(S) port restrictions, address checks and connection pinning on every hop. Keep redirect count 0–5 (default 3), timeout 1–30,000 ms (default 10,000) and preview 1–1,048,576 bytes (default 65,536). Use an injectable transport for local fixtures. The existing loopback fixture on port 8080 conflicts with production address and port restrictions. Keep those restrictions intact.
3. Replace `http_session.rs::Session::open` dependence on `request.key` with an explicit private session directory supplied by the caller. Scope it per student and platform, outside artifacts. Lock and atomically update each named jar, retain the 1–64 character name rule, 128-entry and 65,536-byte limits, and clear state on teardown. Check that two invocations can share a jar while different sessions and students cannot. Report names without cookie values.
4. For `http/request`, preserve `contains` and `header_contains` facts. Move success predicates out of the donor's exit-code calculation. A received 404 or content mismatch is measurable. Keep timeout and transport errors distinct. For `http/collect`, replace `request.output_dir` with `--output_dir`. Emit `response.body` (8 MiB maximum) and `response.json` (1 MiB maximum). Bound the preview independently, flag truncation, redact sensitive headers and remove query strings from reported URLs. Reject unsafe evidence before publication.

**Exit:** Test both commands using the [fixture](../../examples/handtime/fixture/server.py) through the test transport. Cover success, redirect rejection, timeout, oversized preview, artifact overflow, missing text, cookies, redaction and a malformed response. Verify all four website nodes with synthetic pages.

### Sprint 8 — REST requests, deferred values and HandTime assessment

Depends on 4, 5 and 7. Port `rest/request`, `rest/collect` and `rest/request_from_result` from `6aa364e`. Reuse the HTTP policy, session store and collector.

1. Register `thot-test-rest` and split `rest.rs::run` into request construction, bounded transport and observation formatting. Accept GET, HEAD, POST, PATCH and DELETE. Encode `query` as an object. Require `body` and `body_format` together only on POST or PATCH. Support JSON or scalar-valued form fields and enforce the 65,536-byte serialized limit after substitutions. Preserve the REST redirect policy.
2. For `rest/request`, expose `expected_status`, `assert_json` path/type/equality results, JSON validity and allowed response `headers` as facts. Preserve HEAD and session privacy behavior. For both collection operations, emit the sprint 7 artifact pair. Keep malformed JSON, an application error response and a failed connection distinguishable.
3. Replace `prior_results.first()` with a checked dependency in `planning/workflow.rs` and `execution.rs::resolve_result_bindings`. Map `source_test` and `value_selector` to exactly one nonempty string from committed same-student, same-platform stdout. Pass only that resolved identifier to the standalone command. Reject missing, ambiguous, truncated or dot-segment values before dispatch. Append one encoded path segment or assign `value_body_field` in an object. Test `$.json.items[0].id` and `$.json.order.id` including empty arrays.
4. Convert `examples/handtime/configuration.thot.yaml` from v4 `builtin` nodes to a v1 assessment and synthetic instance. Add validated per-student URL binding in `planning/inputs.rs::students` and `workflow.rs::bind` for `$.student.handtime_url`. Keep instructor paths and allowed origins fixed. Support a URL-only activity without inventing a file submission. Port the 26 checks and compare their points in `planning/evaluation.rs` and `grading.rs`.
5. Extend the synthetic server beyond its smoke routes. Cover pagination, search, product detail, two independent sessions, cart mutations, invalid quantity, order retrieval and isolation, clearing the cart and contact submission. Record committed responses. For requests that change state, require idempotent fixture semantics or stop for reconciliation after ambiguous interruption. Never repeat an order or contact submission blindly.

**Exit:** Run all 26 nodes (4 HTTP collections, 14 REST collections, 8 derived requests) against disposable synthetic data. Add separate direct request tests for the two operations absent from the workflow. Verify request counts, evidence paths, session isolation, negative checks, recovery after a write and offline regrading with no new requests.

### Sprint 9 — Debian import and offline inspection

**Scope:** `libvirt/import_ova`, `ova/inspect_disks`, `libguestfs/disk_info`, `libguestfs/linux_tinycore_info`, `libguestfs/linux_rootfs_info` and `libguestfs/windows_system_info`.

1. In `libvirt.rs::import`, separate extraction, conversion and definition from ownership cleanup. Compare `ova.rs` and `disk/ova.rs` before sharing validation. Retain the stricter checks from both, including standalone VMDK validation and firmware handling. Keep `ovf_units.rs` and `vmdk.rs` regression fixtures.
2. In `disk.rs::resolve_disk`, `SystemParameters::input` and `inspect_system`, accept explicit source alternatives. Teach `disk/inventory.rs::inspect_ova` to reject two sources. Preserve `linux_partition_info` and `disk/windows.rs::windows_system_info` output fields. Port main's `tinycore_info`, `tinycore_initrd` and `inspect_tinycore` and enforce bounded decompression.
3. Update `packaging/native-tests/{ova-disk,ova-libvirt}.json` and `planning/workflow.rs::validate_result_pairs`. Compare reconstructed disk IDs and source digests in `execution.rs::verify_rebuilt_import` and `recovery.rs::resume_steps`. Add synthetic archive and disk tests before the host run.

Depends on 3 and 8. Port the import, inventory and four disk inspection rows in `apps/thot-test-modules/src/{libvirt,disk,ova}.rs` and supporting modules. Make paths and storage roots caller-supplied where necessary. Replace private guest path and filename assumptions with explicit validated inputs. Define mutually exclusive disk, archive and imported VM bindings. Record stable disk identity across conversions and replay. Prepare Debian tools and bound extraction, temporary allocation and inspection.

**Exit:** Run direct and simulated guest fixtures for each input mode, valid and corrupted archives, disk formats, multiple disks, absent partitions, encrypted images, Tiny Core and Linux/Windows ambiguity. Compare input digests before and after probes. Verify deferred inventory selections and missing-value policies. Reconstruct interrupted imports in a fresh guest and reject identity drift.

### Sprint 10 — VM lifecycle and boot artifacts

**Scope:** `libvirt/start_vm`, `libvirt/stop_vm`, `libvirt/boot_capture`, `libvirt/destroy_vm` and the former external libvirt entrypoint.

1. Add both start and stop to `libvirt.rs::run` and `ova-libvirt.json`. Route through `load_owned_vm` and `lifecycle`. Inject a fake `virsh` command runner to cover state transitions, UUID mismatch and shutdown fallback deterministically.
2. In `libvirt/boot.rs`, replace `output_root` and `artifact_paths` request dependencies with CLI paths and agent manifest collection. Keep `prepare_attempt`, `run_attempt`, `cleanup_attempt` and `reap_attempts` paired on error and cancellation paths. Check frame numbering, declared JPEG limits, OCR failure and disabled capture.
3. Convert the four legacy entrypoint actions to workflow nodes in a regression project based on `examples/ova-screening-kvm-debian/definition/assessment.yaml`. Check start and stop ordering separately from cold-boot capture. Simulate restart after each lifecycle transition.

Depends on 4 and 9. Register the dormant start and stop handlers. Port boot capture and destruction, replace context-based output discovery, and document standalone workspace and domain ownership. Restore optional boot controls with matching module, planner and package limits. Keep the baseline off for capture. Use isolated overlays and private firmware variables. Preserve diagnostic trace, screenshots, partial outcomes, failure cleanup and the external lifecycle example's behavior.

**Exit:** Pass simulated lifecycle and cleanup tests. For sprint 12 qualification, run the full OVA screening workflow on a configured nested KVM Debian host with cold and warm templates. Test BIOS and EFI, absent OCR, detection only, valid and unavailable selections, cleanup after interruption and mismatched ownership. Compare evidence, checks and offline reports with the earlier case. Verify no leaked domains or files.

### Sprint 11 — VirtualBox lifecycle and VM activity

**Scope:** `VirtualBox/import_ova`, `VirtualBox/start_vm`, `VirtualBox/stop_vm`, `VirtualBox/destroy_vm` and `vm_start_time.py`.

1. Compare main's `virtualbox.rs::run` with `apps/thot-virtualbox-agent/src/agent.rs`. Extract state and ownership checks into the new CLI implementation. Replace the request-key hash with a verified workspace-to-UUID record. Normalize tool status into the approved process codes and retain tool diagnostics separately.
2. Extend `crates/thot-engine/src/providers.rs`, `sandbox_requirements.rs`, provider declarations and deployment profiles only for the chosen isolated environment. Validate capabilities before allocation. Mock the management commands and prove that no command targets an unowned UUID.
3. Replace `name=value` parsing in `examples/vm-activity-poc/extern/tests/vm_start_time.py` with named pairs, use `--output_dir` for evidence, and move unconditional shutdown into a separately gated lifecycle step. Verify the readiness timer with a synthetic HTTP endpoint.

Depends on 4 and 10. The current distribution has no VirtualBox provider. Establish a qualified isolated execution environment and record its trust boundary before enabling these operations. Require a compatible Linux host, VirtualBox installation and working virtualization support. Keep the case-sensitive operation IDs. Replace the legacy daemon dependency and run/student-derived names with a caller-supplied isolated workspace, stable opaque identity and ownership manifest. Never grant general host hypervisor access to submitted programs.

**Exit:** Pass simulated ownership and state tests. For sprint 12 qualification, exercise all four operations and the VM readiness example on a configured host. Record OS, kernel, VirtualBox version, isolation configuration and cleanup logs. Cover concurrent name collisions, malformed imports, failed starts, interruption during each transition and refusal to delete unrelated VMs. If no safe environment qualifies, keep all four rows open and unavailable. A libvirt substitute does not establish parity.

### Sprint 12 — Distribution, recovery and release

**Scope:** All 28 executable IDs, three delivery nodes and all external example dispositions. This sprint closes hardware-dependent evidence for earlier sprints.

1. Audit `packaging/native-tests/catalogue.py::{distribution,plan_catalogs}`, package contents, installer allowlists, manifests, capability/version checks and uninstall lists. Compare the installed catalog against the inventory, accounting explicitly for the qualification-only fixture.
2. On Alpine and Debian rerun the process, artifact, delivery and negative-policy suites from sprints 1–8 on compatible profiles. Run HandTime only against controlled disposable services. Then qualify the disk, OVA, libvirt and VirtualBox cases from sprints 9–11. Attach logs and exact provider versions to separate tracker entries.
3. Use `recovery.rs::{resume_steps,verify_tools,reconcile}` and `sandbox_repository/on_demand.rs::commit_attempt` to test upgrades and interruption between execution, transfer and commit. Compare reports generated from saved attempts before and after the upgrade.

Depends on sprints 1–11. Reconcile `packaging/native-tests/`, `packaging/package.sh`, `deploy/install.sh`, provider profiles, release automation and install, upgrade and removal lists. Verify generated manifests and binary identities for each supported provider. Re-run the inventory and fail release on omissions, duplicate registrations, unreachable dispatch or inconsistent parameters. Publish a migration mapping for legacy names, flags, inputs and outputs, per-test references, example assessments and compatibility notes.

**Exit:** Complete the release checklist below. Keep the prior SDK launch path while supported frozen plans still depend on it. Remove it only after recovery and rollback compatibility have been demonstrated. Maintain read support for historical evidence.

## Release checklist

- [ ] Every operation row has a named implementation, provider or engine owner, contract, documented dependencies, fixture and recorded result. All five external examples have verified dispositions. Account separately for the qualification fixture.
- [ ] Every executable runs directly without Thot metadata and through its registered provider. Compare exit semantics, stdout, stderr and artifact digests, documenting any intentional schema differences. Confirm unsupported combinations fail at planning.
- [ ] Run `make fmt`, `make lint`, `make test`, `make build`, static guest builds and staged catalog verification. Install a clean package, upgrade a supported installation and check removal. Record actual commands and versions.
- [ ] Exercise the two KVM providers and the qualified VirtualBox environment on real hosts. Test cancellation, crash recovery, disk exhaustion, cross-student isolation and cleanup. Unit tests alone cannot close a VM gate.
- [ ] Compare grade reports, persisted attempts, pending infrastructure outcomes and offline reassessment across both interfaces. Verify that rollback chooses the previous compatible release and frozen plan without rewriting evidence or running a test twice.
- [ ] Update the tracker and documentation with qualification evidence. Keep unverified capabilities disabled and report remaining work explicitly.
