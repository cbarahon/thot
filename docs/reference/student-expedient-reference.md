# Student expedient reference

A student expedient is the instructor-facing record for one student in an assessment run. It has a YAML summary file named `<student-id>.yaml`. Detailed runtime data and evidence live under a companion directory whose name uses the filesystem-safe encoded student ID. Here, `student-id` means the student's identifier itself; it does not mean an ID prefix followed by the identifier. The summary filename is encoded only when needed to make the name safe. Readers also accept existing expedients that used the earlier `id-<encoded-student-id>.yaml` naming format.

The summary gives the instructor the information needed to review an assessment: student details, assigned deliveries, test outcomes, and evaluation results. The companion directory holds supporting evidence. The summary names the evidence files instead of repeating their content. Instructors can usually review the summary alone and open the evidence when results are unclear or suspicious, or when explaining a grade to a student. Evidence can include captured program output, files produced by tests, screenshots, and other artifacts.

Under [ADR 0017](../decisions/0017-automated-instance-preparation.md), evaluation can select a property from the frozen student record. The summary retains the existing identity fields. Keep unused CSV columns out of the summary and reports. When a required value is unavailable, inspect the dependent item's reason in `runtime.yaml`. A blank cell alone cannot establish non-submission.

## YAML summary

The [approved exit-code contract](tests-reference.md#exit-codes) distinguishes test process failures from the observed status of a submitted program. For future infrastructure warnings, retain the original status and diagnostics and review external code collisions. This distinction adds no fields to existing saved expedients.

The summary structure has these top-level sections in this order:

1. `student`
2. `deliveries`
3. `tests`
4. `evaluation`

The `evaluation` mapping contains four lists, in this order: `checks`, `marks`, `rubrics`, and `grades`.

### `student`

A mapping with identifying information for the student:

- `student_id`: the student's ID.
- `name`: the student's name.
- `email`: the student's email address, when supplied.

The current implementation writes those fields in that order. After a regrading with a corrected name or email, reports show the correction at once. This file is written with the corrected values the next time it is updated, for example by `thot review`. The students used by each regrading are in `evaluation-revisions/<id>/roster.yaml`. Additional roster properties are not currently copied into this summary.

### `deliveries`

A mapping of delivery IDs to the student's assigned delivery information. Its shape follows the assignment and delivery configuration for the assessment. Depending on the delivery, entries can identify a source and locator, a display name, or other configured properties. The exact fields are defined by the project's delivery and instance configuration.

### `tests`

A list containing the latest recorded attempt for each test that has an attempt. Tests follow the order of workflow nodes in the frozen run plan. A test record may contain:

- `id`: the test ID.
- `name`: the configured display name, when present.
- `description`: the configured description, when present.
- `outcome`: execution outcome, such as `completed`, `timed_out`, `cancelled`, or an infrastructure-related outcome.
- `diagnosis`: one short line when execution failed or returned a non-zero exit code; otherwise null. It does not repeat what the test wrote: read `stderr` for that. For `blocked`, this identifies the required test or delivery that did not pass or become available.
- `output_cut`: which outputs were longer than their limit, as a list with `stdout`, `stderr` or both. Only the first part was saved. The field is absent when nothing was cut. `diagnosis` says the same for people, for example `stdout was cut at 16384 bytes; test timed out`.
- `exit_code`: process exit code, or null when a standalone process did not exit normally.
- `signal`: terminating signal number when the observed process was killed by a signal.
- `runner_exit_code` and `runner_signal`: standalone runner termination, when available. Bash checks and the compatibility `exit_code` field use the submitted process status.
- `diagnosis`: a process, supervisor, prerequisite, or infrastructure diagnostic. A blocked test names its unmet prerequisite. Captured stderr remains separate.
- `stdout` and `stderr`: files with the captured output of the last attempt. An empty output has an empty file.
- `stdout_filtered`: file with the part of the output selected by `filter_jsonpath` or `filter_grep`. Present only when the test has one of them.
- `artifacts`: files produced by the test and retained as evidence.

**Paths are relative to the run folder**, so they stay correct when the project is moved. For the example below, open `runs/<run ID>/id-s-1042/id-run_solution/stdout`. The folder names start with `id-` so that no ID can be confused with a file of Thot.

The test list is a readable summary. Raw stdout and stderr bytes, attempt history, timestamps, prerequisites, truncation metadata, and artifact metadata are retained in the evidence directory and runtime records. Consult those files when the summary is insufficient. Filters never change the captured output.

### `evaluation`

A mapping containing the assessment results, grouped by evaluation stage. Its sections are described below and appear in the order `checks`, `marks`, `rubrics`, then `grades`.

#### `evaluation.checks`

A list of configured checks, in the order they were authored. Each record contains:

- `id`: the check ID.
- `name` and `description`: optional labels from the check definition.
- `operation`: the check operation, defaulting to `exit_code` when not specified.
- `result`: the numeric check result (`0` or `1`), or null if no numeric result is available.
- `tests`: the test IDs used as evidence for the check.

The result contains only the numeric value. Evaluation state, reasons, and evidence references are stored in the student's detailed `runtime.yaml` record. A check can have no numeric result while pending instructor review or unresolved because a required submission is missing.

#### `evaluation.marks`

A list of configured marks, in authoring order. A mark calculates a numeric score from test observations by applying a formula to relevant quantities. Its value is between `0` and `1`: `1` represents the desired result, and the score decreases as the observed result moves farther from it. For example, a formula can reduce the score as a disk's real size diverges from its required size, or reduce it as the delay between the required and actual submission dates grows. The mark definition identifies the test inputs and calculation.

Each mark record contains its `id`, optional `name` and `description`, the configured `operation`, the numeric result, and `tests` associated with its inputs. Formula marks read finite numbers from test JSON output using configured JSONPath bindings or numeric constants. Their formula uses arithmetic, parentheses, and the `abs`, `min`, and `max` functions. A missing or invalid observation, invalid arithmetic, or a score outside `0` to `1` leaves the result unresolved. A missing result is represented as null. State, reasons, and evidence are retained in `runtime.yaml`.

#### `evaluation.rubrics`

A list of configured rubrics, in authoring order. Each record contains the rubric `id`, optional `name` and `description`, its `operation` (default `weighted_avg`), the numeric result, and the deduplicated test IDs underlying its criteria. A missing result is represented as null. Rubrics combine their configured criteria and weights and may produce results on a configured scale. State, reasons, and evidence are retained in `runtime.yaml`.

#### `evaluation.grades`

A list of configured final grades, in authoring order. Each record contains the grade `id`, optional `name` and `description`, its `operation` (default `weighted_avg`), the numeric result, and the deduplicated test IDs underlying its referenced rubrics. A missing result is represented as null. Grades combine rubric results according to configured weights and may produce results on a configured scale. State, reasons, and evidence are retained in `runtime.yaml`.

## Example

This abbreviated example shows the summary structure. Values and test IDs are illustrative.

```yaml
student:
  student_id: s-1042
  name: Ada Student
  email: ada@example.edu
deliveries:
  source_code:
    source: submissions
    locator: file:solution.zip
tests:
  - id: run_solution
    name: Run solution
    description: Execute the submitted program
    outcome: completed
    diagnosis: null
    exit_code: 0
    stdout: id-s-1042/id-run_solution/stdout
    stderr: id-s-1042/id-run_solution/stderr
    artifacts: []
evaluation:
  checks:
    - id: runs
      name: Program runs
      operation: exit_code
      result: 1.0
      tests: [run_solution]
  marks: []
  rubrics: []
  grades: []
```
