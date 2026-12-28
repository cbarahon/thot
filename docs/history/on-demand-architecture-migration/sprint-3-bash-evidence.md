# Sprint 3 Bash and delivery evidence

The Alpine catalog selects the standalone Bash runner. The SDK adapter remains available for frozen SDK plans. The runner inherits the agent's byte capture and process supervision, passes literal ordered arguments to Bash and publishes a version 1 child result on a dedicated descriptor. The descriptor is closed across the submitted program's exec. The agent publishes the verified record as `child-result.json` after the runner and its process group finish.

The submitted process status remains the value used by existing checks. Attempts and reports also record runner termination and supervisor diagnostics. An assigned infrastructure exit from an internal runner leaves dependent grades pending. Unassigned internal exits are contract violations. An external collision is advisory. If an external reserved value would fail an exit-code check, the check stays pending for review. Checks of independent stream evidence can still resolve.

The transfer path verifies the retained file with a bounded read and stages from the same descriptor. The recipient checks the transmitted length and digest. The Bash binding verifies cached delivery receipts before consuming their current guest paths. Release can close an existing guest or finish after guest loss, and recovery can replay a durable release from its recorded acquisition receipt. Original submissions and committed evidence are retained.

## Local validation

Validation started from `5af37d6` on Linux x86-64. Sprint 3 uses local fixtures and an Alpine-agent simulation. Real KVM and delivery-service qualification remain scheduled for Sprint 12.

| Check | Evidence |
| --- | --- |
| Direct Bash runner | The division fixture produced stdout `4` for `12 3` and child status 99 with stderr `Division by 0` for `12 0`. Another script produced raw binary streams and child status 101. Signal termination and a missing interpreter were checked separately. |
| Alpine-agent simulation | Staged and verified the Bash executable and each script through the agent's chunk receiver. Observed child statuses 0, 99 and 101 while the runner returned 0 for each. Read the child artifact and raw streams through the guest readers and checked the artifact digest. |
| Exit policy and grading | Exhaustive process-code tests covered 0 through 255, external advisory ranges and supervisor precedence. Offline grading covered legacy and standalone evidence, a matching child exit of 99, an observed child exit of 101, an internal missing-tool exit of 101 and a reserved external exit with an independent passing stream check. |
| Delivery and recovery | Workspace cases covered same-length corruption, linked paths, unavailable assignments, shared publication, reacquisition and retry exhaustion, guest detach and release replay. |
| Build and installed replay | `make fmt`, `make lint` and `make test` passed. The workspace passed 215 tests, and the privileged Bash simulation passed separately. The development package built native host and static musl guest executables, installed and uninstalled in an isolated namespace, and ran `thot run checks` on both legacy and standalone saved runs. Offline compatibility compares resolved workflow settings independently of installation paths recorded for provenance. |

Repeat the privileged simulation in a private mount namespace with fresh tmpfs mounts at `/work` and `/run`. Set `THOT_TEST_BASH` to the built runner and `THOT_TEST_DIVIDE` to the student-01 division fixture path. Run `native_plan::tests::staged_bash_division_keeps_runner_and_child_statuses_separate` with `--ignored --exact` in the Alpine agent test executable.
