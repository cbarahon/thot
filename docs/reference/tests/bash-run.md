# `bash/run`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/bash.rs)

Native Alpine KVM operation (`thot-test-bash`).

```yaml
- id: divide
  test: bash/run
  requires: [transfer-script]
  parameters:
    script: {delivery: script}
    args: ["12", "3"]
```

## Required parameters

| Key | Value |
| --- | --- |
| `script` | One file binding to a declared delivery. Require the exact earlier [transfer](delivery-transfer.md) node for it. |
| `args` | Optional ordered text list. Omission and `[]` both yield no arguments. Each element follows the shared text limits. |

The engine resolves the file to an absolute, verified guest path. The restricted guest runner invokes `/bin/bash -- SCRIPT ARG...`. The file needs read permission. Each list item becomes one positional argument, including empty values and strings beginning with a dash. Bash receives EOF on stdin and runs with `PATH=/usr/bin:/bin` and `LC_ALL=C`.

For a direct invocation, create an output directory and pass it with the script and arguments.

```sh
out=$(mktemp -d)
thot-test-bash --script ./divide.sh --args 12 --args 0 --output_dir "$out"
cat "$out/child-result.json"
```

## Evidence and termination

The runner returns 0 after observing the submitted process. The versioned `child-result.json` artifact records `schema_version: 1` and exactly one of `exit_code` or `signal`. The agent publishes the artifact after collecting the runner's record through a descriptor reserved for the runner. The submitted program's raw stdout and stderr are captured independently by the agent.

Checks continue to read the submitted process status from `exit_code`. The saved attempt also records `runner_exit_code` and can record separate child and runner signals. The division example expects a child exit of 99 and the diagnostic `Division by 0`. A submitted script exiting 101 also produces a child observation. When the runner returns 101 because Bash itself is missing, dependent checks and grades stay pending.

The agent enforces the attempt deadline, bounds each stream separately and terminates descendants on expiry or completion. A supervisor timeout can preserve partial stdout and stderr. It leaves the child status unavailable. Existing SDK plans retain their historical evidence and launch contract.
