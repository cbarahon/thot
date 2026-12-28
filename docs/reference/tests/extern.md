# External tests (`extern/<id>`)

[Tests reference](../tests-reference.md) · [Develop an external program](develop-extern.md)

The planner validates each declaration and freezes the executable bytes and SHA-256. The agent checks the sealed offer before starting the process under the restricted guest account. Use `thot validate` to check a declaration, its argument bindings and its dependencies. The payload may be a shebang script whose interpreter is installed during platform preparation, or a compiled Linux x86-64 executable. It is not executed during host validation. External file and directory inputs use the transfer input mode. Directory assignments use a local `file:` locator that names a directory; the host snapshots its regular files into a bounded deterministic archive, and the guest verifies and extracts it into a read-only attempt input directory. Symbolic links and special files are rejected. Drive directory assignments and artifact-to-input bindings are not supported. Both KVM agent builds have passed local process simulation. Real guest qualification is tracked in the migration plan.

## Assessment syntax

This fragment runs a standalone executable on a compatible provider. The declaration key `count` identifies the executable and `count-lines` identifies one invocation. The preceding `copy` node must transfer the acquired `answer` file.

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

## Declaration fields

Under `extern.<id>`, supply a project-relative executable `path` inside `definition/extern/`. An optional `sha256` pins expected content. The planner always computes a digest when freezing the plan. Use a regular executable of 1 byte to 32 MiB; all the programs used by the tests can have 128 MiB in total. Each run keeps its own copy in `files/extern/<id>`, so changing the program later does not affect it. Every component of the path must be free of symbolic links. Both `parameters` and `outputs` default to empty maps.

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

Directories declared as outputs are transferred as uncompressed `.tar` files, one artifact per declared role. The byte limit includes archive headers and padding. File and directory output limits share a 64 MiB ceiling per attempt on these providers. The agent uses a size- and inode-bounded filesystem and verifies the tree before transfer. Artifact-to-input bindings remain pending.

## Evidence and requirements

The intended evidence consists of exit status, separate stdout and stderr, and declared artifacts. A program can print a scalar for a regex check or structured data for field selection. Plan for bounded capture and interruption. Prepare the interpreter, libraries and tools in the target guest. Keep credentials and host paths out of arguments and logs.

## Invocation contract

The example resolves to `./count-lines --input /work/answer` if the agent stages the delivery at `/work/answer`. No operation ID or SDK context is passed to this dedicated executable. To support short switches, declare `flags: [h, c]` alongside `path` on `extern.count` and select `flags: [c]` alongside `test` on the node. The resulting command starts with `./count-lines -c --input`. An omitted declaration permits no switches.

Use the [parameter and flag rules](../tests-reference.md#from-assessment-yaml-to-command-line-arguments) and the [recommended exit codes](../tests-reference.md#exit-codes). A reserved status from an external program is a diagnostic hint. Document any different meanings for instructors. The [developer guide](develop-extern.md) shows a standalone implementation and explains the legacy adapter.
