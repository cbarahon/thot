# Thot tests reference

Tests collect evidence for a student. Checks interpret that evidence, so a successful probe can report an absent operating system and a nonzero script exit can be the expected answer. Use the operation name in `test` and choose a unique node `id` for each invocation.

| Operation | Provider | Purpose and principal result |
| --- | --- | --- |
| [`delivery/acquire`](tests/delivery-acquire.md) | Both | Resolve an assignment and record availability |
| [`delivery/transfer`](tests/delivery-transfer.md) | Both | Verify and copy the acquired file into the guest |
| [`bash/run`](tests/bash-run.md) | Alpine | Run a script with positional arguments and capture both streams |
| [`libvirt/import_ova`](tests/libvirt-import_ova.md) | Debian | Convert an appliance into an owned, powered-off VM |
| [`ova/inspect_disks`](tests/ova-inspect_disks.md) | Debian | Enumerate disks, partitions and possible OS roots |
| [`libguestfs/linux_rootfs_info`](tests/libguestfs-linux_rootfs_info.md) | Debian | Identify a Linux root and read release and mount information |
| [`libguestfs/windows_system_info`](tests/libguestfs-windows_system_info.md) | Debian | Identify Windows installations and read offline version data |
| [`libvirt/boot_capture`](tests/libvirt-boot_capture.md) | Debian | Cold-boot a disposable copy and record menu and screen evidence |
| [`libvirt/start_vm`](tests/libvirt-vm-lifecycle.md#libvirtstart_vm) | Debian | Start an imported, owned VM and verify its running state |
| [`libvirt/stop_vm`](tests/libvirt-vm-lifecycle.md#libvirtstop_vm) | Debian | Gracefully stop an owned VM with a bounded force fallback |
| [`libvirt/destroy_vm`](tests/libvirt-destroy_vm.md) | Debian | Remove an imported VM and its owned files |
| [`VirtualBox/import_ova`](tests/virtualbox-vm-lifecycle.md#virtualboximport_ova) | Unavailable | Contract retained for migration; no provider is shipped |
| [`VirtualBox/start_vm`](tests/virtualbox-vm-lifecycle.md#virtualboxstart_vm) | Unavailable | Contract retained for migration; no provider is shipped |
| [`VirtualBox/stop_vm`](tests/virtualbox-vm-lifecycle.md#virtualboxstop_vm) | Unavailable | Contract retained for migration; no provider is shipped |
| [`VirtualBox/destroy_vm`](tests/virtualbox-vm-lifecycle.md#virtualboxdestroy_vm) | Unavailable | Contract retained for migration; no provider is shipped |
| [`delivery/release`](tests/delivery-release.md) | Both | Close the guest and release the acquired copy |
| [`libguestfs/disk_info`](tests/libguestfs-disk_info.md) | Debian | Inventory a standalone disk and estimate usage |
| [`libguestfs/linux_tinycore_info`](tests/libguestfs-linux_tinycore_info.md) | Debian | Identify Tiny Core from its bounded base initramfs |
| [`test/output_fixture`](tests/test-output_fixture.md) | Both | Generate deterministic bytes for artifact qualification |
| [`stats/regex_extract`](tests/data-operations.md#statsregex_extract) | Both | Summarize values captured from selected committed results |
| [`stats/yaml_extract`](tests/data-operations.md#statsyaml_extract) | Both | Summarize scalar values selected from JSON or YAML results |
| [`aggr/select`](tests/data-operations.md#aggrselect) | Both | Return one selected earlier observation |
| [`aggr/join`](tests/data-operations.md#aggrjoin) | Both | Join selected earlier stdout and stderr streams |
| [`import/csv`](tests/data-operations.md#importcsv) | Both | Import one bounded CSV observation row |
| [`network/nmap`](tests/network-nmap.md) | Alpine and Debian, isolated lab only | Measure TCP port and service observations on a permitted target |
| [`ssh/get_host_info`](tests/ssh-get_host_info.md) | Alpine and Debian, isolated lab only | Read host, OS, kernel, memory and disk observations over verified SSH |
| [`http/request`](tests/http-request.md#httprequest) | Alpine and Debian, approved network only | Measure an HTTP(S) response and selected body/header facts |
| [`http/collect`](tests/http-request.md#httpcollect) | Alpine and Debian, approved network only | Capture a bounded HTTP(S) response body and redacted metadata |
| [`rest/request`](tests/rest-request.md#restrequest) | Alpine and Debian, approved network only | Measure a REST response, JSON assertions and selected headers |
| [`rest/collect`](tests/rest-request.md#restcollect) | Alpine and Debian, approved network only | Capture a bounded REST response body and redacted metadata |
| [`rest/request_from_result`](tests/rest-request.md#restrequest_from_result) | Alpine and Debian, approved network only | Safely use one committed result value in a REST request |
| [`extern/<id>`](tests/extern.md) | Both | Run a frozen project-supplied executable in the guest |

The [package declarations](../../packaging/native-tests/) and [engine workflow compiler](../../crates/thot-engine/src/planning/workflow.rs) define the project interface. The standalone registry records 28 test-operation contracts: 24 executable operations ship in the current package set, while the four VirtualBox contracts remain unavailable. The generated release catalog contains those 24 operations and three engine-owned delivery nodes. `extern/<id>` is project-defined and is not a fixed catalog entry. Alpine means `kvm-alpine` and Debian means `kvm-debian`. The installed provider must be allowed by host policy. Compatibility here means a declared implementation, without a guarantee of host qualification. See the [legacy migration map](tests/migration-map.md) for old names, argument changes, evidence and example dispositions.

## Global guidelines for tests

### Standalone CLI contract

The planner validates standalone declarations and freezes the interface, executable identity and typed bindings. The [standalone contract registry](../../packaging/native-tests/contracts/standalone-v1.json) covers the 28 executable IDs in the migration inventory. Bash, disk inspection, libvirt tests, the output fixture and project executables use standalone dispatch. The disk and libvirt executables retain their SDK request path when launched without an operation selector for older callers. See [ADR 0016](../decisions/0016-standalone-test-cli.md) for compatibility.

Internal and external tests are independent executables. They must run from a shell with their documented inputs and dependencies, without a Thot agent, SDK request, fixed user ID or private workspace layout. A test may still require an imported VM, libvirt or other resources. Document how to supply them outside Thot. Engine-owned `delivery/*` workflow steps have no CLI.

Rust is preferred for internal tests. The SDK is optional. Its role under this contract is to simplify CLI parsing, diagnostics, exit codes and artifact handling. Any language can implement the same interface directly.

### From assessment YAML to command-line arguments

This example uses an illustrative project executable registered as `extern/summary` at `definition/extern/summary`. Its short switches select headers (`h`) and counts (`c`). The preceding `copy` node transfers the `answer` delivery.

```yaml
- id: count-lines
  test: extern/summary
  requires: [copy]
  flags: [h, c]
  parameters:
    input: {delivery: answer}
    min_lines: 2
    label: ["Part A", "-draft"]
    strict: false
  timeout_seconds: 15
```

With the illustrative guest path below, the equivalent shell command is

```sh
./summary -h -c --input '/work/answer file' --label 'Part A' --label '-draft' --min_lines 2 --strict false
```

The agent passes an argument vector directly. Shell quotes above show argument boundaries. No shell expansion, word splitting, interpolation or globbing occurs.

1. Resolve the executable from the installed catalog or project declaration. A binary serving multiple operations receives the operation ID as its first positional argument, e.g. `thot-test-disk libguestfs/linux_rootfs_info --disk_id disk1 --imported_vm lab --partition_number 2`. A dedicated executable receives no implicit operation or node ID.
2. Emit optional node-level `flags` first in list order. Each item must be a distinct, case-sensitive, single ASCII letter declared by the operation. `[h, c]` produces two tokens `-h -c`. Omission or `[]` emits none. Reject `-h`, `hc`, duplicates, undeclared switches and non-string values at validation. Flags take no values. Their meanings are local to the executable. Do not assign `-h` to help if the operation already uses it.
3. Validate `parameters` against the operation schema. Resolve defaults, staged file or directory paths and `from_result` values before launch. Emit each name in ascending ASCII order as **`--parameter_name value`**, preserving underscores. The option and its value are two separate arguments. The parser must consume the next argument as data even if empty or beginning with `-`. Reject NUL, missing values and unknown options. Node settings such as `requires`, `flags` and `timeout_seconds` are never emitted as named parameters.
4. Send strings and paths verbatim, integers in decimal and booleans as `true` or `false`. A Boolean parameter always takes a value. Repeat the option for each list element in order. An empty list emits nothing, so the parser must treat absence as empty for list inputs without defaults. Apply defaults only during binding. For a declared structured value use one compact JSON argument. Keep large payloads in files and secrets out of process arguments.
5. For operations declaring artifacts, the agent appends `--output_dir PATH` pointing to a fresh writable directory. Reserve `output_dir` for this purpose. Outside Thot the caller supplies the path. Write only declared relative files there. The agent enforces limits, validates paths and types, computes digests and creates the manifest.

### Streams and execution ownership

The engine retains run, student, platform, test, repetition and attempt identities. The agent supervises deadlines, child processes, stream capture and resource limits. **Stdin receives EOF by default** and is reserved for future explicit input data. No SDK context, prompts or hidden control messages are required. The agent provides a nonblocking datagram descriptor in `THOT_PROGRESS_FD`. Send short UTF-8 messages of at most 1,024 bytes. The agent can relay the latest message with its heartbeat. Execution must succeed without that channel.

Thot captures the process exit status, stdout and stderr separately, including truncation information. Keep the original bytes. Tests that execute submitted programs must distinguish the child's outcome from the test executable's own status. For example, a successful Bash runner can observe a child exit of 99 or 101. Preserve that value as the child observation for checks and retain the runner status separately. Never classify student-controlled exit codes as infrastructure reports.

### Output and diagnostics

Whenever practical, use **one UTF-8 YAML document per nonempty observation stream**. This is a recommendation. Existing tests also return JSON, plain text or raw bytes. Preserve raw output when its exact contents are the subject of the test. Keep ordinary results on stdout and actionable diagnostics on stderr. Leave stderr empty when there is nothing to report.

For example, a probe that completed its search and found no matching files could return exit code 0 with this stdout.

```yaml
schema_version: 1
status: complete
matching_files: 0
```

A check can then decide whether zero matches is acceptable. For a recoverable limitation, use a stable diagnostic identifier and a human-readable explanation on stderr, for example `{code: metadata_unavailable, message: "File timestamps could not be read"}`. Document missing fields and partial results. Check stream truncation before parsing a document.

### Exit codes

These codes describe the test process and have the same effect for internal and external tests:

- **Ordinary codes (0–100 and 120–255)** are results. Checks judge them, so an error caused by the submission can cost points.
- **Reserved codes (101–119)** say that the environment prevented the measurement. The results stay pending and the student needs attention.

The table below is mandatory for internal tests and recommended for external ones. A test must use a reserved code when the environment is the cause; otherwise the student is blamed. A successful measurement returns 0 even when it discovers an unexpected result, because checks decide academic correctness. For example, a format validator that can establish that a document is malformed returns 0 with that finding. A probe that needs to parse the document and cannot proceed returns 4.

| Exit | Meaning |
| ---: | --- |
| 0 | Measurement completed and produced an observation |
| 1 | General measurement failure with no more specific code |
| 2 | Invalid invocation, missing required argument or invalid parameter value |
| 3 | Supplied input cannot be read |
| 4 | Unsupported or malformed input prevents measurement |
| 6 | The measurement reached the test's own deadline, for example an HTTP request. For internal tests, Thot records it as `timed_out` |

Internal tests no longer use 5, 7, 8, 9 and 10, because they did not say who was responsible. Use instead 101 for a missing dependency, 106 for permissions, 107 or 108 for resources, 114 for output that cannot be stored and 115 when the test itself crashed.

### Reserved infrastructure codes

Use a specific code below when a known environment problem prevents the measurement. A network probe that successfully observes an unreachable target reports the finding with 0. An HTTP or REST endpoint that does not answer in time ends with code 6. Code 113 remains for infrastructure operations. Use 102 if missing guest networking prevents a different measurement.

| Exit | Probable infrastructure problem | Suggested first check |
| ---: | --- | --- |
| 101 | Missing required executable, interpreter or library | Guest preparation packages and search path |
| 102 | Network unavailable or no route | Network policy, interface and routing |
| 103 | DNS resolution failed | Guest resolver and configured hostname |
| 104 | Required service unavailable | Service status and endpoint |
| 105 | Authentication or authorization failed | Credential validity and service access |
| 106 | Sandbox permission or isolation restriction | Guest identity, groups and mount permissions |
| 107 | Storage exhausted or quota exceeded | Free blocks, inodes and output quota |
| 108 | Memory or process capacity exhausted | Guest sizing and process limits |
| 109 | Required virtualization or hardware feature unavailable | KVM access and nested virtualization |
| 110 | Incompatible runtime, tool version or platform | Installed versions and architecture |
| 111 | Verified input missing or corrupted during staging | Transfer logs, size and digest |
| 112 | Infrastructure I/O failure | Filesystem, device and share health |
| 113 | Required infrastructure operation timed out | Service health and operation deadline |
| 114 | Required artifact storage unavailable | Attempt output mount and writability |
| 115 | The test crashed | Correct the test, or report the defect with its stderr |
| 116–119 | Reserved for future assignments | Leave unused |

Internal tests must use assigned codes only. External programs must avoid 101–119 unless they mean an infrastructure problem.

**Crashes.** A test that crashes is a defect of the test, not of the student, so the result stays pending with the reason `test_crash`. Internal tests turn every crash into code 115. Thot cannot do this for external tests, because each language has its own code:

- A crash in Rust returns 101. Thot reads it as a missing program: the result stays pending, but the explanation is wrong.
- A crash in Python and most other languages returns 1. Thot reads it as an ordinary result, so the student can lose points.

Catch unexpected errors in your main function and return 115. The [external test guide](tests/develop-extern.md#report-a-crash) has an example.

A test stopped by a signal has crashed and is treated as code 115. Thot records launch failures and time limits separately, without inventing an exit code.

These rules apply to the test, not to a program that the test runs. `bash/run` ends with 0 and reports the code or signal of the submitted program as an observation, so a student's program can return 101 and be judged normally.

When a workflow test is blocked, its diagnosis names the required earlier test that did not complete successfully or the required delivery that is unavailable. A blocked test was not launched. Its checks are not met if a result of the student blocked it, and pending if the infrastructure did.

For a reserved code, the instructor sees **probable infrastructure error** (**the test crashed** for 115), the original exit code, its meaning, the affected test and attempt, and available stderr. All checks on that test stay pending, except an `exit_code` check that expects exactly that number.

### Reliability and repeatability

- Treat submitted files as read-only. Write temporary data in an attempt-specific location and publish only declared artifacts.
- Make reruns safe after interruption. Avoid relying on prior working-directory contents, interactive input, host paths or undeclared tools.
- Bound execution time, memory, output and child processes. Report incomplete measurements explicitly and keep credentials and unnecessary personal data out of evidence.
- Document units, field types, status values, dependencies and platform requirements. Test expected and unexpected findings separately from malformed requests and infrastructure failures.

## Develop a test

- [Internal Rust modules](tests/develop-rust.md) covers the SDK, a complete handler, catalog registration, packaging and end-to-end verification.
- [External programs in any language](tests/develop-extern.md) covers a standalone program, a guest adapter and the proposed project integration. See the [external test reference](tests/extern.md) for configuration and current limitations.

## Build a workflow

Place the YAML list items from these pages under `platforms[].tests` in `definition/assessment.yaml` (`thot.assessment/v1`). Declare file IDs in `deliveries` and assign sources in the instance. Use the full examples for platform setup and checks.

- [Bash division](../../examples/bash-hello-world/definition/assessment.yaml) acquires and transfers one file, then calls it repeatedly with different arguments.
- [OVA screening](../../examples/ova-screening-kvm-debian/definition/assessment.yaml) shares the acquired input read-only, imports it once, inventories and probes selected partitions, exercises explicit start and stop operations, captures boot attempts, destroys the import and releases staging. Enable sharing on the host for this configuration. Size guest storage separately from the delivery limit.

## Shared node settings

Supply `id`, `test` and a `parameters` map. Standalone contracts can declare allowed short switches. Select them in order using the node’s optional `flags` list. Unknown parameters fail planning. Optional `name` and `description` describe the node. In `requires`, list distinct earlier test IDs on the same platform or availability gates such as `{delivery: ova}`. A result source must appear earlier in the list; add it to `requires` only if the test needs it to succeed. Optional `filter_grep` takes a Rust regex and `filter_jsonpath` must begin with `$.`. Keep the original streams for diagnosis.

Override these integers directly on the node or set inherited values under `test` at platform level. Values below are [built-in fallbacks](../../crates/thot-core/src/on_demand/settings.rs) before profile and project overrides. All ranges are inclusive.

| Setting | Fallback | Range and meaning |
| --- | ---: | --- |
| `timeout_seconds` | 60 | 1–86,400 seconds that the test may run on each attempt. See [time limits](../configuration.md#time-limits-and-cut-output) |
| `retries` | 0 | 0–10 additional attempts for retryable failures. Must be 0 while an [imported VM](../configuration.md#retries) is needed |
| `stdout_bytes` | 16,384 | 1–67,108,864 bytes of standard output |
| `stderr_bytes` | 16,384 | 1–67,108,864 bytes of standard error |

Text literals accept strings, booleans and finite numbers converted to text, up to 65,536 UTF-8 bytes each with no NUL. Quote numbers to preserve leading zeroes. Wrap text starting with `$.student` in `{literal: ...}` to pass it literally. Use actual integers and booleans for typed parameters.

Native results include `exit_code`, `stdout` and `stderr`. Thot marks tests that reached their time limit and output that was cut. Increase stream limits for large inventories. Invalid requests and infrastructure failures can prevent an observation entirely. See the [student expedient reference](student-expedient-reference.md) for persisted evidence. Run `thot validate` before dispatch and `thot report test_stats` after execution.
