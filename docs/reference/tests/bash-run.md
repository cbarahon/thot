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
| `args` | Ordered text list. Supply `[]` for no arguments. Each element follows the shared text limits. |

The engine resolves the file to an absolute guest path. The module runs as UID 1001 and invokes `/bin/bash -- SCRIPT ARG...`. The file must be readable. No executable bit is needed. Each element becomes one positional argument, so an argument containing spaces stays intact. The module clears inherited environment variables, sets `PATH=/usr/bin:/bin` and `LC_ALL=C`, and connects stdin to the null device. Install any additional commands during guest preparation.

## Evidence and termination

Under the [approved standalone CLI](../tests-reference.md#standalone-cli-contract), a successful runner that observes a script exit of 101 returns 0 itself. The script’s 101 remains available to checks. The infrastructure code for missing tools applies only to the runner. Node flags target the runner. Pass options intended for the script through `args`. The following describes current capture behavior.

The script's exit status and separate raw stdout and stderr become evidence. For the [division example](../../../examples/bash-hello-world/definition/assessment.yaml), check stdout for 4 and independently test the expected exit status. Nonzero codes can describe valid error handling.

The agent supplies a fresh directory under `/work/.thot/captures/`. The module creates private stream files, drains both concurrently and retains each prefix up to its byte budget. Its internal response carries `stdout_truncated`, `stderr_truncated` and `timed_out`. The engine retrieves the script bytes separately.

The deadline includes draining pipes held by descendants. On timeout the module kills the process group and uses internal exit code 0 with `timed_out: true`. Always check the timeout outcome. Remaining group members are killed even on normal completion. Unexpected signal termination, launch and capture I/O errors are infrastructure failures.
