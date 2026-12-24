# Bash hello world use case

A small end-to-end project fixture for the first on-demand architecture migration. It asks students to submit `divide.sh`, which divides two numeric arguments and reports the required error statuses and messages. The project keeps assessment criteria in `definition/assessment.yaml`, while the demo roster and local submissions live under `instances/demo/`.

## Requirements

- A Thot build that implements the on-demand `thot.project/v1`, `thot.instance/v1`, and `thot.assessment/v1` configuration described in [`docs/configuration.md`](../../docs/configuration.md).
- An installed `kvm-alpine` provider and `alpine` profile, plus a Linux host with working KVM/libvirt as required by that provider.
- The guest must provide Bash and `awk` (or the provider must install them during preparation).
- The installed catalog must include `delivery/acquire`, `delivery/transfer` and the native `bash/run` module from the same build. The module accepts a delivered script and ordered `args`, retaining raw stdout, stderr and the child exit status.

No external delivery service or credentials are required. The demo source is `instances/demo/deliveries/`. Each student keeps the filename `divide.sh`. The instance maps `script` to a source-relative locator such as `file:student-01/divide.sh`. Only `script` appears as the delivery ID in the assessment. Acquisition stages a verified copy under the run. The workflow preserves originals and retains execution evidence under `runs/`. See [local paths](../../docs/configuration.md#instance-data-and-source-identities).

## Run

With the matching on-demand binaries, catalogs and Alpine profile installed, run from the repository root:

```sh
cd examples/bash-hello-world
thot validate --group demo
thot run --group demo
thot status --watch
thot report
```

`thot run` prints the run ID and directory, then detaches once the engine is running. The report shows completed counts, elapsed time, the six checks, rubric points and final grade. Use `thot report RUN_ID` to inspect a historical run. Reports read the run's stored results and snapshots, so editing the live assessment does not change an earlier report or start execution.

The portable configuration is split across:

- [`project.yaml`](project.yaml): project identity.
- [`instances/demo/instance.yaml`](instances/demo/instance.yaml): five simulated students, local source and assignments.
- [`definition/assessment.yaml`](definition/assessment.yaml): platform, ordered acquisition/transfer/execution tests, checks and grading.

The workflow acquires and transfers each student's `script` delivery. Each of the three Bash invocations (`12 3`, `12 0`, and `twelve 3`) requires only `transfer-script`, so a student exit status cannot block another invocation. A missing submission keeps the grade unset with its missing-work identity. Timeouts, inaccessible sources, undecodable required text and relevant truncation leave affected results pending with a reason; complete independent checks still resolve.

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

`delivery/acquire`, `delivery/transfer`, and the native `bash/run` module are catalog operations required by this fixture. The assessment uses the built-in `exit_code` and `regex` checks, the `weighted_sum` rubric, and the default `weighted_avg` for the final grade. Bash and awk must be available in the guest. This use case supports the terminal instructor report; other report formats are deferred. Recovery, distribution retirement and the final cold/warm release gate are qualified for this use case; see the [recorded evidence](../../docs/on-demand-architecture-migration/recovery-qualification-evidence.md). See the [configuration reference](../../docs/configuration.md).

## Activity statement

See [`activity_statement.md`](activity_statement.md) for the student-facing assignment.
