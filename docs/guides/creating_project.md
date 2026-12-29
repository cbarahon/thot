# Creating a project

This page explains how to write the assessment of an activity. Read the [professor guide](professor.md) first: it runs a complete example. The [configuration reference](../configuration.md) has every option.

The complete example is [Bash division](../../examples/bash-hello-world/README.md). Copy it and change it.

## The folder

```text
project/
├── project.yaml                  identity of the project
├── sources.yaml                  optional: where submissions come from
├── definition/
│   ├── assessment.yaml           tests, checks and grades
│   └── extern/                   optional: your own test programs
├── instances/
│   └── autumn/                   one class
│       ├── students.csv          list of students, written by you
│       ├── deliveries/           submissions; Thot never changes them
│       ├── instance.yaml         written by Thot from the list and the files
│       └── overrides.yaml        written by Thot with your corrections
└── runs/                         results, written by Thot
```

The assessment never names a student or a file. The instance does. This is why another class can use the same assessment.

`project.yaml` needs two lines:

```yaml
schema_version: thot.project/v1
project_id: bash-division
```

## How an assessment works

```mermaid
flowchart LR
  T["Test<br/>runs something and saves what it produced"] --> C["Check<br/>met or not met"]
  C --> R["Rubric<br/>adds the points"]
  R --> G["Grade"]
```

A test never says if the student is right; a check does. You can therefore change the checks after a run, and grade again without running anything.

This small assessment gives 10 points if the script prints 4:

```yaml
schema_version: thot.assessment/v1
name: Bash division
deliveries:
  script: {kind: file}
platforms:
  - id: alpine
    profile: alpine
    platform:
      network: {student_tests: deny}
    tests:
      - id: acquire
        test: delivery/acquire
        parameters: {delivery: script}
      - id: transfer
        test: delivery/transfer
        requires: [{delivery: script}]
        parameters: {delivery: script}
      - id: divide
        test: bash/run
        requires: [transfer]
        parameters:
          script: {delivery: script}
          args: ["12", "3"]
checks:
  quotient:
    tests: [divide]
    operation: regex
    parameters: {pattern: '^4\n?$'}
rubrics:
  correctness:
    criteria: [{input: quotient}]
grades:
  final: {rubrics: [correctness]}
```

## Submissions

`deliveries` names what each student must submit. Here it is one file with the ID `script`. Use `kind: directory` for a folder. See [where submissions come from](delivery-agents.md).

Two steps bring the file to the VM: `delivery/acquire` makes a verified copy, and `delivery/transfer` takes it into the VM. An optional last step, `delivery/release`, deletes the copy early, which is useful for very large files.

Omit `deliveries` if the students publish a service instead of submitting files. The [RoomBook example](../../examples/roombook/README.md) does this.

## The VM

| Profile | System | Use it for |
| --- | --- | --- |
| `alpine` | Alpine Linux | Scripts, programs and web services. It is small and fast |
| `debian-libvirt` | Debian | Submitted virtual machines (OVA) and disk inspection |
| `local` | Your computer, without a virtual machine | Tests that only read files, such as PDF. **Not for running student programs.** See [local platform](../configuration.md#local-platform) |

`alpine` is the only one available in a new installation. To use another one, the administrator adds it to `/etc/thot/system.yaml`:

```yaml
schema_version: thot.system/v1
host: {providers: [kvm-alpine, kvm-debian, local]}
```

Set the size and the packages of the VM under `platform`:

```yaml
platform:
  resources: {cpus: 2, memory_mib: 1024, disk_gib: 10}
  preparation: {packages: [python3]}
  network: {student_tests: deny}
```

Thot adds the packages that its own tests need. List only the ones for your programs. `network: {student_tests: internet}` allows Internet access, after your approval in each run.

An assessment has exactly one platform.

## Tests

Tests run in the order in which you write them.

| Property | Use |
| --- | --- |
| `id` | Your name for the test |
| `test` | The operation, from the [list of tests](../reference/tests-reference.md) |
| `parameters` | Values for the operation |
| `requires` | Earlier tests that must end with exit code 0 |
| `timeout_seconds` | Longest time for the test. The default is 60 seconds, or 90 in the supplied profiles |
| `retries` | Extra attempts after a lost connection. The default is 0 |

List in `requires` everything that a test needs, such as the test that compiles the program. `thot run retry` repeats only the tests in that list, in a new VM.

**If a required test fails,** the next test does not run and its checks are not met. To run it anyway, leave the failed test out of `requires`.

A parameter can be:

| Value | Example |
| --- | --- |
| Fixed | `args: ["12", "3"]` |
| The submitted file | `script: {delivery: script}` |
| A column of `students.csv` | `base_url: $.student.properties.web_ip` |
| Something found by an earlier test | `partition_number: {from_result: {test: inventory, field: $.stdout, jsonpath: "$.root"}}` |

Use the exact header of the column. If it has spaces or symbols, write `"$.student.properties['Web address']"`. [All the rules](../configuration.md#parameter-bindings).

## Your own test programs

Any program can be a test. Put it in `definition/extern/` and declare it:

```yaml
extern:
  count:
    path: definition/extern/count-lines
    parameters:
      input: {kind: file, required: true}
```

Then use `test: extern/count`. The program runs in the VM and receives `--input PATH`. It prints what it finds and ends with one of these codes:

| Exit code | Meaning |
| --- | --- |
| 0 | It could measure, even if the student's answer is wrong |
| 1–100, 120–255 | Another result, for example 4 if the file cannot be read. The checks judge it |
| 101–119 | The computer or the VM had a problem: the result stays pending |

**You are responsible for your programs.** Thot does not examine them. They must also give the same result if they are repeated. The [guide for external tests](../reference/tests/develop-extern.md) has a complete example.

## Checks and grades

| Check | It is met when |
| --- | --- |
| `exit_code` | The program ends with the code in `equals` (0 by default) |
| `regex` | The output matches `pattern` |
| `jsonpath` | A value of a JSON output meets a condition |
| `timed_out` | The test reached its time limit |
| `output_cut` | The output was longer than the limit |
| `review` | You decide, with `thot review` |
| `import/csv` | A CSV file in `definition/` says so |

The rubric combines them:

| `calculation` | Result |
| --- | --- |
| `weighted_avg` (default) | Average, using `weight` |
| `weighted_sum` | Sum of points; `weight` is the points of each check |
| `min` | Points only if every check is met |

To give points for partial success, such as a size close to the right one, use a [mark](../configuration.md#checks-and-marks).

A missing submission leaves the grade pending. Thot doesn't turn it into a zero.

## Test the assessment

1. `thot validate` finds mistakes in the files.
2. Add an invented student with a perfect submission and another with an empty one. Run them with `--student` before the class.
3. Correct the checks with `thot run checks`, which takes seconds.

## Older projects

Projects with `configuration.thot.yaml`, `students.yaml` or `assignments.yaml` belong to earlier versions, and Thot does not read them. Copy the example, move your list of students to `students.csv`, and write the tests again.
