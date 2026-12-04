# Test modules and execution requirements

**Accepted design for the first release.** This is the authority for project test definitions, scheduling, and the executable interface. The [migration backlog](../planning/native-test-migration.md) tracks implementation. Replace pre-release definitions and protocols in place, rewrite the examples, and ship the runner, agent, catalogue and SDK together.

## Project format

```yaml
tests:
  - id: import
    test: VirtualBox/import_ova
    parameters:
      ova: $.student.lab_vm
      name: archlinux-dualboot
      max_vcpus: 2
      max_memory_mib: 2048
    timeout_seconds: 3600
  - id: start
    test: VirtualBox/start_vm
    parameters: {name: archlinux-dualboot}
    requires: [import]
  - id: inspect
    test: extern/tests/inspect.sh
    requires:
      - import
      - test: start
        JSONPath: '$[?(@.exit_code == 0 && search(@.stdout, "running"))]'
```

An invocation has a unique platform-local ID and one case-sensitive operation reference. Allow optional named parameters, prerequisites and a bounded timeout (the platform default applies when omitted). The catalogue maps a platform operation to its family executable, accepted parameter names, kinds, cardinality, defaults, required capabilities and any prior-result inputs. For extern, the portion following the first slash names an executable relative to the professor's extern directory. Its project-owned operation declaration supplies the same parameter specs as a catalogue entry when it accepts parameters. Resolve and pin this file inside the project, require a runnable binary or a script with an available interpreter, and stage it in the sandbox. Never resolve a student value as the executable.

Declare extern parameter specs on the platform, keyed by the exact path suffix used by `test`:

```yaml
sandbox_platforms:
  - id: alpine
    extern:
      tests/inspect.sh:
        parameter_specs:
          report: {kind: file, cardinality: one, required: true}
```

Bind complete student selectors using the [typed binding rules](test-parameter-bindings.md). File parameters resolve to verified guest paths. Plan scalar-only tasks even for a student with zero assigned files. A missing required student resource blocks that invocation with a recorded missing-input reason. Invalid selectors, ambiguous scalar bindings and acquisition failures have distinct diagnostics. Run each configured invocation per student unit. A list is an ordered parameter and does not imply repetition. A downstream VM operation can reuse clone-local state without receiving the OVA again.

For `import/csv`, declare the project file under the platform's instructor inputs and bind its relative source path as the operation's `filepath`; the runner stages it and passes the verified guest path. Bind exactly one of `external_id` or `delivery_name` for the row key. Stats and aggregation operations declare `tests` as a many-valued prior-result selector; the agent receives only those earlier observations from the same unit.

The Alpine nested-VM module advertises the four case-sensitive `VirtualBox/import_ova`, `VirtualBox/start_vm`, `VirtualBox/stop_vm` and `VirtualBox/destroy_vm` operations alongside its `libvirt/*` spellings. Both names use the same staged OVA and clone-owned libvirt domain implementation. The compatibility namespace does not invoke VirtualBox on the host. The module checks its `libvirt.system@1` capability before launch.

The Alpine disk module advertises `libguestfs/disk_info`, `libguestfs/linux_rootfs_info` and `libguestfs/linux_tinycore_info`. Its `disk_path` is a staged guest-local file under `/work`, not a host path or imported VM manifest reference; `disk_name`, when supplied, must match that file's basename. The module checks for its required libguestfs executable at invocation time and reports an unavailable executable as infrastructure failure. The target image must include the tools required by the selected operation.

The network modules advertise `network/nmap` and `ssh/get_host_info`. Their catalogues require `network.tcp-connect@1`, with `network.nmap@1` for the Nmap executable and `network.ssh-password-auth@1` for password-based SSH. A provider must advertise these capabilities only when its network policy permits the requested route; an absent capability rejects the offer before tests start. The current Alpine provider denies student network access and does not advertise them. Nmap writes a YAML observation to stdout with parsed `open_ports` and the bounded original scan report in `nmap_output`. SSH writes a YAML host observation and uses a fixed remote probe, pins the first host key per student unit, and never includes the password in returned stdout, stderr or diagnostics. Password parameters still travel in the native operation argv and should only be configured where the provider's protected task channel is trusted.

## Prerequisites and checks

All listed requirements must hold. Reference an earlier invocation in the same unit and platform. A string requires normal completion and observed exit code zero. A mapping names the invocation with `test` and supplies the entire value predicate with `JSONPath`. Evaluate the expression against a singleton array containing its completed result. Any selected node satisfies the predicate. Inside the example filter, @ denotes the record, including numeric exit_code, stdout, stderr and duration_ms. search() does substring regex matching, match() matches the whole string, and && combines predicates. Stdout remains a string even when its contents encode JSON. An explicit predicate can select exit code 2 for a recovery step. For repeated invocations apply the predicate separately to every repetition and require all to match. Reject empty, unknown or forward references and malformed paths during planning.

A skipped, timed out, or interrupted invocation cannot satisfy a completion prerequisite. Preserve the upstream cause, including infrastructure pending, on the dependent skip. The shared engine decides whether to run or skip from execution records, before launching a dependent; it does not use grades for scheduling. Provider-owned cleanup still runs after partial failure or cancellation.

Tests report observations. A check names one or more test IDs and can declare a JSONPath `predicate`; the expression is evaluated independently against each completed observation. Without a predicate, the check requires completed execution with exit code zero. An explicit predicate can accept a nonzero exit or combine exit, output, regex and other observation fields. Checks own academic pass/fail, aggregation and rubric inputs; they never consume a test's own assessment. Infrastructure-unavailable evidence keeps a check pending, while an empty predicate match fails it. An unmet scheduling condition produces evidence about why a task was skipped. It does not itself assign a grade.

For example, one recovery observation can fail the default check and pass a separately configured check:

```yaml
evaluation:
  normal_exit:
    tests: [recover]
  recovered_after_error:
    tests: [recover]
    predicate: '$[?(@.exit_code == 2 && search(@.stdout, "recovered"))]'
```

## Executable and evidence contract

For platform tests invoke the pinned family binary directly. The operation suffix is argv[1], followed by one name=value argument per supplied or defaulted parameter. For example, the argument vector after the executable is:

```
["import_ova", "max_memory_mib=2048", "max_vcpus=2",
 "name=archlinux-dualboot", "ova=/work/inputs/lab.ova"]
```

Sort parameter names for reproducible invocations. Decode using the operation spec. Text and paths pass literally, integers use decimal, booleans use true/false, lists and arbitrary JSON use compact JSON. Split on the first equals sign. Spaces, quotes and further equals signs are literal data. Reject duplicate/unknown keys, embedded NUL, invalid encodings and excess argument size before launch. The sealed agent offer pins each extern operation to its resolved file digest and launch kind. The task carries only the operation reference and named arguments; the guest selects the pinned executable from the sealed offer. ELF programs run directly and shell scripts use the declared shell interpreter. No shell command string is constructed.

The host pins needed executables and manifests. The authenticated sandbox agent accepts an offer scoped to the unit and target, requests missing digests once, verifies staged bytes and seals the allowed invocations before execution. Student file exchange has its own lifecycle. Guest-local privilege and tool requirements belong to the operation capability, including libvirt authority inside the disposable clone.

Keep a bounded stdin context for platform invocation identity, selected prior observations (statistics/aggregation) and declared artifact roles. Parameters travel once, in argv. Platform modules use SDK stdout events for progress and exactly one terminal observation or explicit platform error. The agent unwraps these events, preserving module diagnostics and distinguishing process/protocol failure from the reported observation code. Ordinary extern programs use process stdout, stderr and exit status directly. In both cases the agent measures duration and captures bounded stdout/stderr with truncation indicators. Record nullable exit code when unavailable, status, diagnostics, unit/attempt identity and module/input provenance. The run store saves each attempt as an immutable record with digest-verified stream references; checks and later regrading consume those observations.

Remove deliverable_filter, action, capture, expect_exit_code, expected_stdout, comparison, builtin, project-supplied argv and test-level package/manifest selection. Reject obsolete keys with a diagnostic. Replace the former process request and wire launch routes, including shell-specific reserved exit codes. A protocol mismatch identifies the components to update before a run. Archived design records describe implementation history only.
