# Case 3 — Complete test migration

**Status: planned.** No sprint below has passed qualification. This plan covers the [approved standalone CLI](../reference/tests-reference.md#standalone-cli-contract), [ADR 0016](../decisions/0016-standalone-test-cli.md), [assessment configuration](../configuration.md#ordered-workflow-and-test-settings) and all test operations identified below. The previous [Bash](001-bash-hello-world_migration-plan.md) and [OVA](002-ova-screening-kvm-debian_plan.md) cases supply regression workflows.

## Baseline and completion target

Compared local `main` at `45d01b5` (also the local `origin/main` tracking ref) with `on-demand-arch` at `cda9a31` (runtime baseline `7e8c8fc`). The unit counted is a distinct, case-sensitive assessment operation ID. Count a module and its legacy adapter once. A helper function alone cannot make a test selectable.

| Inventory | Count | Work remaining |
| --- | ---: | --- |
| Packaged on both branches | 6 | Migrate the current handlers and restore missing input modes |
| Packaged on main, module-only here | 1 | Expose disk inventory in the planner and release |
| Other main operations unavailable here | 15 | Restore two dormant operations and port 13 others |
| Native operation added on this branch | 1 | Migrate Bash and preserve submitted process results |
| Engine operations on this branch | 3 | Retain lifecycle semantics and exercise them with both interfaces |

**Target: 23 executable operation IDs**, including one qualification fixture, plus three engine steps and general project-defined `extern/<id>` support. Today seven native IDs and three engine steps are selectable. Of the 22 IDs on main, **16 lack a selectable equivalent**. No inventory row implies that the new CLI is implemented. Keep the fixture in a qualification catalog if excluded from production.

### Audit method

Compare the `operations` maps in both revisions of `packaging/native-tests/*.json` with `planner_outputs` on this branch. Check the actual dispatchers in `apps/thot-test-modules/src/` and the fixed contract list in [core planning](../../crates/thot-core/src/sandbox_contracts/planning.rs). On main also review `crates/thot-engine/src/tests/mod.rs` and its adapters, `crates/thot-test-logic/src/`, `apps/thot-virtualbox-agent/src/agent.rs` and `examples/*/extern/`. Use `git show 45d01b5:<path>` for sources absent here. Repeat the comparison before release and record new differences.

The following read-only audit reproduces the package comparison from the repository root. Supply the intended release revision in place of `cda9a31` for later audits.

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
current = ids("cda9a31", "planner_outputs")
print("shared", sorted(old & current))
print("pending", sorted(old - current))
print("branch additions", sorted(current - old))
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
| `libvirt/import_ova` | 5 | Debian. Retain archive checks, disk order, resource caps, firmware, network isolation and ownership journal. Restore optional caps with explicit defaults. Never unlink a caller's original archive. |
| `ova/inspect_disks` | 5 | Debian. Expose both direct OVA and imported VM inventory. Reject conflicting sources. Preserve disk IDs, partition identity, OS hints and limitations. |
| `libguestfs/linux_rootfs_info` | 5 | Debian. Restore standalone disk, OVA and imported modes including whole-image discovery and partition-specific Btrfs evidence. |
| `libguestfs/windows_system_info` | 5 | Debian. Restore all three sources with required partition selection. Compare offline registry, recovery, encryption and ambiguous-root evidence. |
| `libvirt/boot_capture` | 6 | Debian. Preserve disposable overlays, private EFI state, OCR, partial results and cleanup. Restore detection without selection. Reconcile catalog positions 1–256 with executable 1–32 using the executable limit. Restore up to 56 diagnostic frames from main only with matching declarations and budgets. |
| `libvirt/destroy_vm` | 6 | Debian. Verify UUID, owned paths and NVRAM before deletion. Exercise interrupted imports, stale attempts and repeated cleanup without touching unrelated domains. |

### Pending migration from main

| Operation | Sprint | Source and acceptance target |
| --- | --- | --- |
| `libguestfs/disk_info` | 5 | Existing `disk.rs` handler, absent from the planner. Register standalone disk input, optional matching basename, supported formats, filesystem inventory and optional usage. |
| `libguestfs/linux_tinycore_info` | 5 | Main `disk.rs` and legacy Tiny Core adapter. Restore bounded initramfs discovery, version, architecture, boot partition, users and groups. Cover absent, ambiguous and malformed images and document overlay exclusions. |
| `libvirt/start_vm` | 6 | Dormant `lifecycle` arm here. Restore dispatch, catalog and CLI. Verify ownership, already-running state and actual transition to running. |
| `libvirt/stop_vm` | 6 | Dormant arm here. Restore graceful shutdown, bounded fallback, already-off behavior and final-state evidence. |
| `test/output_fixture` | 2 | Main `output_fixture.rs`. Restore deterministic `fixture.bin` (byte 0xA5, 1–65,011,712 bytes). Verify content, digest, required output, rejected oversize and missing file. |
| `stats/regex_extract` | 7 | Main `stats.rs` and `statistics.rs`. Restore ordered test selectors, property, regex, typed conversions, summaries and missing-match diagnostics. |
| `stats/yaml_extract` | 7 | Same sources. Preserve JSONPath selection, legacy `JSONPath` spelling, typed summaries and malformed structured input handling. |
| `aggr/select` | 7 | Main `aggregation.rs`. Restore selector order, property, comparison and value defaults, no-match handling and selected child outcome. |
| `aggr/join` | 7 | Same source. Preserve filters, stream separation, ordering and nonzero source results. |
| `import/csv` | 7 | Main `csv_import.rs`. Preserve 16 MiB limit, exactly one of `external_id` and `delivery_name`, quoting, missing and duplicate row handling and imported process evidence. |
| `network/nmap` | 8 | Main `network.rs`. Retain validated host, mutually exclusive port selections, exclusion option and bounded structured findings. Qualify against isolated synthetic lab services only. |
| `ssh/get_host_info` | 8 | Main `ssh.rs`. Restore host, port and account selection, host-key verification, bounded hostname, distribution, kernel, memory and disk evidence. Replace context-derived trust paths and plaintext password arguments. |
| `VirtualBox/import_ova` | 9 | Main `virtualbox.rs` and agent. Validate staged appliance, unique owned name, registration, resource and isolation settings. Record identity before dependent work. |
| `VirtualBox/start_vm` | 9 | Verify owned machine identity, headless startup and running state. |
| `VirtualBox/stop_vm` | 9 | Verify shutdown, bounded power-off fallback, already-stopped handling and state evidence. |
| `VirtualBox/destroy_vm` | 9 | Verify ownership before unregistering and deleting owned files. Exercise partial imports, restart cleanup and unrelated machine preservation. |

### External tests and examples

Sprint 4 restores general external execution. Map main's path-based references to IDs under `definition/extern/`. Execute verified guest payloads only. Legacy host execution, daemon control and project module manifests are migration inputs, never implicit trust grants.

| Main example under `examples/` | Sprint | Required disposition |
| --- | --- | --- |
| `kvm-alpine-poc/extern/tests/check-syntax.sh` | 4 | Convert to named input and verify syntax observations and dependency gating. |
| `kvm-alpine-poc/extern/tests/check-sum.sh` | 4 | Preserve arguments, exact output and child status for the three synthetic submissions. |
| `kvm-alpine-poc/extern/modules/sum-check/entrypoint.sh` | 4 | Convert manifest-based entrypoint to a declared external executable and compare evidence. |
| `ova-screening-kvm-debian/extern/modules/libvirt-vm/entrypoint.sh` | 6 | Exercise its import, start, stop and destroy behavior through the corresponding owned native operations. Document the replacement mapping. |
| `vm-activity-poc/extern/tests/vm_start_time.py` | 9 | Migrate the Python interface, HTTP readiness timing and evidence files. Restrict VM actions to the owned fixture and verify cleanup on timeout. |

`examples/sandbox-contracts/project.authoring.yaml` references `extern/tests/binding-fixture.sh` without a tracked executable on main. Supply a synthetic replacement in sprint 4 to verify bindings. Keep the missing source explicit in the parity report.

## Sprint plan

Use the sequence below as delivery order. Dependencies are the minimum prerequisites for starting integration. Each sprint closes only after its operation rows and exit criteria pass. Record the revision, environment, commands, results, open defects and evidence links in the [tracker](tracking.md). No dates or staffing assumptions are required.

### Sprint 1 — Freeze the contract and compile plans

Start from the inventory. Capture synthetic reference observations from both baselines before replacing handlers. Record differences in names, optional parameters, field types, diagnostics and failure semantics. Preserve legacy fixtures for comparison.

- Extend `crates/thot-core/src/on_demand/`, `native_test.rs`, `sandbox_contracts/planning.rs` and `crates/thot-engine/src/planning/`. Version the new process interface separately from existing process ABI 3, request schemas 1/2, catalog metadata and assessment schemas. Declare single versus multi-operation entrypoints, allowed switches, parameter types, output limits, provider capabilities and risk requirements. Replace fixed operation and boot-only artifact restrictions with validated per-operation contracts. Maintain a trusted internal registry.
- Parse node `flags` and external declarations. Reject unknown, repeated, bundled, prefixed or non-letter switches, invalid paths, NUL, conflicting sources, reserved `output_dir` and missing values. Resolve requiredness, defaults, ranges, ordered lists, file and directory staging, same-platform dependencies and paired `from_result` selectors. Preserve skipped and unavailable outcomes.
- Build an argument vector without a shell. Emit the operation selector only for multi-operation binaries, then short switches in user order, then `--parameter_name value` pairs sorted by ASCII name. Preserve underscores, UTF-8, empty values, spaces and leading dashes. Repeat list options in order, omit empty lists, encode booleans explicitly and structured values as compact JSON. Append `--output_dir PATH` only for declared artifacts. Bound argument sizes before spawn.
- Freeze the selected interface, executable bytes or immutable verified reference, hashes, bindings, flags, resource settings and outputs in the execution plan. Include them in digest and recovery validation. Resolve attempt-local paths at dispatch. Never put secrets in arguments or snapshots.

**Exit:** Golden vectors reproduce the [reference example](../reference/tests-reference.md#from-assessment-yaml-to-command-line-arguments) exactly. Invalid plans fail before guest allocation. Changing a flag, executable or interface changes the execution digest. Old plans select their original interface without trial execution.

### Sprint 2 — Run ordinary processes and collect evidence

Depends on 1. Update `crates/thot-engine/src/execution.rs`, guest `native_plan.rs`, `executor.rs` and output handling for both KVM agents. Keep legacy decoding separate. Verify offers, identity, capabilities, digest, path containment and quotas before launch. The agent retains execution identity. Provide EOF on stdin and an optional bounded progress descriptor. Never parse ordinary stdout as SDK events.

- Move concurrent byte capture, independent truncation flags, wall deadlines, cancellation, process-group cleanup and reaping into the agent. Preserve binary data. Distinguish spawn errors, signals, agent disconnects, test exits and inner deadlines.
- Provision fresh output roots. Enforce storage limits during execution. Validate required and optional files and directories, file counts, aggregate sizes, type, containment, link rejection and overlapping paths. Hash, transfer, verify and commit manifests atomically. Reject tampered or incomplete evidence. Port the output fixture and exercise interruption during transfer.
- Add optional Rust CLI helpers in `crates/thot-test-sdk` for parsing, standard statuses, YAML diagnostics, progress and output handling. Keep direct execution possible without the SDK. Build development releases with the new catalog generator and installer path now so later sprints test installed artifacts.

**Exit:** A plain executable, a Rust helper-based executable and the output fixture run from a shell and through each agent. Cover 0, 1, maximum and maximum-plus-one fixture sizes, missing files, malicious paths, simultaneous oversized streams, closed progress channel, timeouts and orphan processes. Verify byte and digest equality for accepted evidence.

### Sprint 3 — Preserve outcome semantics and migrate Bash

Depends on 2. Integrate all three delivery steps and `bash/run` on Alpine. Replace hardcoded capture paths, UID and SDK metadata requirements. Keep isolation enforced by the agent. Separate runner completion from the submitted program's raw streams, exit and signal. Specify a versioned child-result record in an agent-verified declared output for wrappers that need both statuses. Preserve the observed child status in existing check bindings.

Implement the [exit-code table](../reference/tests-reference.md#exit-codes) across execution, persistence, grading, reporting and CLI diagnostics. Require assigned internal statuses 0–10 and 101–114, leaving 115–119 unused. Flag unknown internal codes as contract violations. Show probable infrastructure cause, test, attempt, original code and available stderr. Leave dependent grades pending for infrastructure failures. Treat external code collisions as review hints. Never retry or penalize solely from an advisory number. Give supervisor evidence precedence.

**Exit:** Reproduce the Bash division assessment, including expected child status 99. A submitted script exiting 101 remains a student observation. An internal missing-tool exit 101 leaves the grade pending. Test all assigned codes, reserved and unknown values, timeout, cancellation, transfer corruption, retry exhaustion, release and offline `thot run checks` against old and new saved runs.

### Sprint 4 — Project-defined external programs

Depends on 3. Implement `extern.<id>` discovery, type and flag declarations, optional SHA-256 pinning, executable permissions and immutable payload staging under the project boundary. Reject traversal, symlinks, changed bytes, undeclared inputs and unsupported interpreters. Prepare dependencies in the guest. Keep the executable protected from modification and separate from student data. Support scripts and compiled programs without requiring the native ELF manifest or a Rust wrapper.

**Exit:** Convert the Alpine examples and binding fixture above. Exercise a Python and a compiled example, flags, repeated arguments, staged directories, declared artifacts, missing dependencies and cancellation. An external exit 101 preserves raw evidence and produces a review hint. Demonstrate that host project executables never run on the host during validation.

### Sprint 5 — Debian import and offline inspection

Depends on 3. Port the import, inventory and four disk inspection rows in `apps/thot-test-modules/src/{libvirt,disk,ova}.rs` and supporting modules. Make paths and storage roots caller-supplied where necessary. Replace private guest path and filename assumptions with explicit validated inputs. Define mutually exclusive disk, archive and imported VM bindings. Record stable disk identity across conversions and replay. Prepare Debian tools and bound extraction, temporary allocation and inspection.

**Exit:** Run direct and guest fixtures for each input mode, valid and corrupted archives, disk formats, multiple disks, absent partitions, encrypted images, Tiny Core and Linux/Windows ambiguity. Compare input digests before and after probes. Verify deferred inventory selections and missing-value policies. Reconstruct interrupted imports in a fresh guest and reject identity drift.

### Sprint 6 — VM lifecycle and boot artifacts

Depends on 4 and 5. Register the dormant start and stop handlers. Port boot capture and destruction, replace context-based output discovery, and document standalone workspace and domain ownership. Restore optional boot controls with matching module, planner and package limits. Keep the baseline off for capture. Use isolated overlays and private firmware variables. Preserve diagnostic trace, screenshots, partial outcomes, failure cleanup and the external lifecycle example's behavior.

**Exit:** Run the full OVA screening workflow on a configured nested KVM Debian host with cold and warm templates. Test BIOS and EFI, absent OCR, detection only, valid and unavailable selections, cleanup after interruption and mismatched ownership. Compare evidence, checks and offline reports with the earlier case. Verify no leaked domains or files.

### Sprint 7 — Statistics, aggregation and CSV

Depends on 3. Port the five data operations and the relevant main `thot-test-logic` routines into active workspace crates. Keep product dependencies outside retired code. Replace SDK `prior_results` with an explicit bounded read-only input file containing only the selected committed observations. Declare its CLI parameter and schema, preserve source order and provenance, and reject future, cross-student or cross-platform references. Handle missing, skipped, truncated and failed sources explicitly. Keep imported or selected exit statuses separate from process status.

**Exit:** Compare each operation with synthetic main fixtures for multiple selectors, number/text/date/datetime conversions, regex and JSONPath failures, comparison operators, ordering, CSV size and duplicate keys. Verify an imported 101 cannot become a runner infrastructure error. Confirm deterministic replay and no disclosure of unrelated students' rows.

### Sprint 8 — Network-dependent observations

Depends on 4. Qualify the two network-dependent operations only in an explicitly permitted, isolated lab profile. Keep default restrictions intact. Declare preparation packages and policy checks before allocation. Resolve legacy `exclude-ports` spelling during conversion. Replace SSH `pass` arguments with a protected credential reference and supply an isolated trust store without exposing student or run identity. Document migration of existing projects and refuse insecure credential transfer.

**Exit:** Use controlled fixtures for policy denial, unavailable network, missing tools, changed host key, authentication failure, timeout and successful bounded observations. Distinguish a measured negative finding from an unavailable prerequisite. Confirm no secrets in argument vectors, plans, progress, evidence or reports.

### Sprint 9 — VirtualBox lifecycle and VM activity

Depends on 4 and 6. The current distribution has no VirtualBox provider. Establish a qualified isolated execution environment and record its trust boundary before enabling these operations. Require a compatible Linux host, VirtualBox installation and working virtualization support. Keep the case-sensitive operation IDs. Replace the legacy daemon dependency and run/student-derived names with a caller-supplied isolated workspace, stable opaque identity and ownership manifest. Never grant general host hypervisor access to submitted programs.

**Exit:** Exercise all four operations and the VM readiness example on a configured host. Record OS, kernel, VirtualBox version, isolation configuration and cleanup logs. Cover concurrent name collisions, malformed imports, failed starts, interruption during each transition and refusal to delete unrelated VMs. If no safe environment qualifies, keep all four rows open and unavailable. A libvirt substitute does not establish parity.

### Sprint 10 — Distribution, recovery and release

Depends on all earlier sprints. Reconcile `packaging/native-tests/`, `packaging/package.sh`, `deploy/install.sh`, provider profiles, release automation and install, upgrade and removal lists. Verify generated manifests and binary identities for each supported provider. Re-run the inventory and fail release on omissions, duplicate registrations, unreachable dispatch or inconsistent parameters. Publish a migration mapping for legacy names, flags, inputs and outputs, per-test references, example assessments and compatibility notes.

**Exit:** Complete the release checklist below. Keep the prior SDK launch path while supported frozen plans still depend on it. Remove it only after recovery and rollback compatibility have been demonstrated. Maintain read support for historical evidence.

## Release checklist

- [ ] Every operation row has a named implementation, provider or engine owner, contract, documented dependencies, fixture and recorded result. All five external examples have verified dispositions. Account separately for the qualification fixture.
- [ ] Every executable runs directly without Thot metadata and through its registered provider. Compare exit semantics, stdout, stderr and artifact digests, documenting any intentional schema differences. Confirm unsupported combinations fail at planning.
- [ ] Run `make fmt`, `make lint`, `make test`, `make build`, static guest builds and staged catalog verification. Install a clean package, upgrade a supported installation and check removal. Record actual commands and versions.
- [ ] Exercise the two KVM providers and the qualified VirtualBox environment on real hosts. Test cancellation, crash recovery, disk exhaustion, cross-student isolation and cleanup. Unit tests alone cannot close a VM gate.
- [ ] Compare grade reports, persisted attempts, pending infrastructure outcomes and offline reassessment across both interfaces. Verify that rollback chooses the previous compatible release and frozen plan without rewriting evidence or running a test twice.
- [ ] Update the tracker and documentation with qualification evidence. Keep unverified capabilities disabled and report remaining work explicitly.
