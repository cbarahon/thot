# External tests (`extern/<id>`)

[Tests reference](../tests-reference.md) · [Develop an external program](develop-extern.md)

**Status:** The [approved external CLI design](../../configuration.md#assessment-inputs-and-external-operations) reserves this namespace for instructor-supplied executables. Neither Alpine nor Debian currently supports registering a project test this way. The [workflow compiler](../../../crates/thot-engine/src/planning/workflow.rs) resolves operations against the installed catalog. The [catalog validator](../../../crates/thot-core/src/sandbox_contracts/planning.rs) accepts a fixed set of IDs.

The [guest agent](../../../apps/thot-alpine-agent/src/native_plan.rs) recognizes a shell capability for external module offers. That check alone cannot discover, package or dispatch a project script. A preparation script in `definition/extern/preparation/` sets up the guest before tests. It produces no per-student test observation. [Bash execution](bash-run.md) runs a transferred delivery, so it cannot load a project-local test by path.

## Approved assessment syntax

This fragment illustrates the design only. It will not validate with the current release. The declaration key `count` identifies the executable and `count-lines` identifies one invocation. The preceding `copy` node must transfer the acquired `answer` file.

```yaml
deliveries:
  answer: {kind: file}
extern:
  count:
    path: definition/extern/count-lines
    parameters:
      input: {kind: file, required: true}
platforms:
  - id: lab
    profile: alpine
    tests:
      - id: fetch
        test: delivery/acquire
        parameters: {delivery: answer}
      - id: copy
        test: delivery/transfer
        requires: [{delivery: answer}]
        parameters: {delivery: answer}
      - id: count-lines
        test: extern/count
        requires: [copy]
        parameters: {input: {delivery: answer}}
        timeout_seconds: 15
```

## Approved declaration fields

Under `extern.<id>`, supply a project-relative executable `path` inside `definition/extern/`. An optional `sha256` pins expected content. Otherwise the design computes a digest when freezing the plan. Both `parameters` and `outputs` default to empty maps.

| Parameter property | Meaning and limits |
| --- | --- |
| `kind` | Required. One of `any`, `text`, `url`, `account`, `query`, `integer`, `boolean`, `file`, `directory` |
| `cardinality` | `one` (default) or `many` (ordered list) |
| `required` | Boolean, default false |
| `default` | Optional value parameters only. Match the declared type and cardinality. |
| `max_bytes` | Positive integer per item. Defaults to 65,536 for scalar values or the delivery limit for files and directories. Provider limits also apply. |

| Output property | Meaning and limits |
| --- | --- |
| `kind` | `file` (default) or `directory` |
| `path` | Required relative path inside the attempt output root. No symlinks, overlapping outputs or escapes. |
| `required` | Boolean, default true. A missing required output produces a diagnostic and an unavailable artifact. |
| `max_bytes` | 1–2,147,483,648 per output, default 67,108,864, subject to provider limits |
| `max_files` | Directories only, 1–100,000 regular files, default 1,024 |

## Evidence and requirements

The intended evidence consists of exit status, separate stdout and stderr, and declared artifacts. A program can print a scalar for a regex check or structured data for field selection. Plan for bounded capture and interruption. Prepare the interpreter, libraries and tools in the target guest. Keep credentials and host paths out of arguments and logs.

## Invocation contract

The example resolves to `./count-lines --input /work/answer` if the agent stages the delivery at `/work/answer`. No operation ID or SDK context is passed to this dedicated executable. To support short switches, declare `flags: [h, c]` alongside `path` on `extern.count` and select `flags: [c]` alongside `test` on the node. The resulting command starts with `./count-lines -c --input`. An omitted declaration permits no switches.

Use the [parameter and flag rules](../tests-reference.md#from-assessment-yaml-to-command-line-arguments) and the [recommended exit codes](../tests-reference.md#exit-codes). A reserved status from an external program is a diagnostic hint. Document any different meanings for instructors. The [developer guide](develop-extern.md) also explains the adapter needed with the current release.
