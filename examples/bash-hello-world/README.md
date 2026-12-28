# Bash hello world use case

The example of the [professor guide](../../docs/guides/professor.md). It asks students to submit `divide.sh`, which divides two numeric arguments and reports the required error statuses and messages. The project keeps assessment criteria in `definition/assessment.yaml`, while the demo roster and local submissions live under `instances/demo/`.

## Requirements

- Thot, [installed](../../docs/guides/professor.md#1-install).

No external delivery service or credentials are required. The demo source is `instances/demo/deliveries/`. Each student keeps the filename `divide.sh`. The instance maps `script` to a source-relative locator such as `file:student-01/divide.sh`. Only `script` appears as the delivery ID in the assessment. Acquisition stages a verified copy under the run. The workflow preserves originals and retains execution evidence under `runs/`. See [local paths](../../docs/configuration.md#instance-data-and-source-identities).

## Run

From the repository root:

```sh
cd examples/bash-hello-world
thot validate
thot run
thot status --watch
thot report
```

`thot run` prints the run ID and directory, then detaches once the engine is running. The report shows completed counts, elapsed time, the six checks, rubric points and final grade. Use `thot report RUN_ID` to inspect a historical run. Reports read the run's stored results and snapshots, so editing the live assessment does not change an earlier report or start execution.

The portable configuration is split across:

- [`project.yaml`](project.yaml): project identity.
- [`instances/demo/instance.yaml`](instances/demo/instance.yaml): five simulated students, local source and assignments.
- [`definition/assessment.yaml`](definition/assessment.yaml): platform, ordered acquisition/transfer/execution tests, checks and grading.

The workflow acquires and transfers each student's `script` delivery. Each of the three Bash invocations (`12 3`, `12 0`, and `twelve 3`) requires only `transfer-script`, so a student exit status cannot block another invocation. A missing submission keeps the grade unset with its missing-work identity. A script that takes too long, or whose output cannot be read, does not meet its checks. Only a problem of the infrastructure leaves results pending.

## Expected results

The rubric awards 5 points for the correct quotient and 1 point each for the normal exit status, the division-by-zero status and message, and the invalid-format status and message. The single final grade is out of 10.

| Student | Normal stdout / exit | Zero stderr / exit | Invalid stderr / exit | Grade |
| --- | --- | --- | --- | ---: |
| student-01 | `4` / 0 | Specified message / 99 | Specified message / 1 | 10/10 |
| student-02 | `4` / 0 | Specified message / 2 | Specified message / 1 | 9/10 |
| student-03 | `36` / 0 | Specified message / 99 | Specified message / 1 | 5/10 |
| student-04 | `4` / 0 | Specified message / 99 | Empty / 2 | 8/10 |
| student-05 | Empty / 2 | Syntax diagnostic / 2 | Syntax diagnostic / 2 | 0/10 |

All submissions are synthetic teaching fixtures. Student 05 also writes a syntax diagnostic to stderr in the normal case. Bash's diagnostic wording may vary. The three invocations sample the contract and cannot establish general numeric correctness.

## Catalog dependencies and limitations

`delivery/acquire`, `delivery/transfer`, and the native `bash/run` module are catalog operations required by this fixture. The assessment uses the built-in `exit_code` and `regex` checks, the `weighted_sum` rubric, and the default `weighted_avg` for the final grade. Bash and awk must be available in the guest. See the [configuration reference](../../docs/configuration.md).

## Activity statement

See [`activity_statement.md`](activity_statement.md) for the student-facing assignment.
