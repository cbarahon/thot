# Bash hello world use case

A small end-to-end project fixture for the proposed on-demand architecture. It asks students to submit `divide.sh`, which divides two numeric arguments and reports the required error statuses and messages. The project keeps assessment criteria in `definition/assessment.yaml`, while the demo roster and local submissions live under `instances/demo/`.

## Requirements

- A Thot build that implements the on-demand `thot.project/v1`, `thot.instance/v1`, and `thot.assessment/v1` configuration described in [`docs/configuration.md`](../../docs/configuration.md).
- An installed `kvm-alpine` provider and `alpine` profile, plus a Linux host with working KVM/libvirt as required by that provider.
- The guest must provide Bash and `awk` (or the provider must install them during preparation).
- The proposed `bash/run` test module must accept a delivered script and an `args` list, execute the script with those positional arguments, and capture stdout, stderr, and exit status. It is not present in the current test catalog; this example specifies its expected interface.

No external delivery service or credentials are required. The demo source is `instances/demo/deliveries/`. Each student keeps the filename `divide.sh`. The instance maps `script` to a source-relative locator such as `file:student-01/divide.sh`. Only `script` appears as the delivery ID in the assessment. Acquisition stages a verified copy under the run. Cleanup preserves originals and execution evidence. See [local paths](../../docs/configuration.md#instance-data-and-source-identities).

## Run

From a Thot build that supports the new project architecture, select this project and the `demo` instance using that build's project/group selection interface. The portable configuration is split across:

- [`project.yaml`](project.yaml): project identity.
- [`instances/demo/instance.yaml`](instances/demo/instance.yaml): five simulated students, local source and assignments.
- [`definition/assessment.yaml`](definition/assessment.yaml): platform, ordered acquisition/transfer/execution tests, checks and grading.

The workflow acquires and transfers each student's `script` delivery. Each of the three Bash invocations (`12 3`, `12 0`, and `twelve 3`) requires only `transfer-script`, so a student exit status cannot block another invocation. Use the project's validation command once the v1 resolver and catalog are available.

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
