# Thot architecture

This page describes the system as it works now. Parts that do not exist yet are marked **planned**. The reasons for each decision are in the [ADRs](decisions/README.md), and the work that remains is in the [sprint plan](v1.0.0-sprint-plan.md).

## 1. Principles

- **The project folder is the only source of truth.** It can be read, copied and backed up with ordinary tools. There is no database.
- **Thot runs only when requested.** One command starts an assessment, and everything stops when it ends.
- **No administrator rights.** All programs run with the professor's account or inside a virtual machine (VM). Only the installer needs `sudo`.
- **Student programs never run on the computer itself.** Each student gets a new VM, which is deleted afterwards.
- **Tests collect facts; checks judge them.** Changing a grading rule does not require running the tests again.
- **A technical problem is never a zero.** The result stays pending until the test is repeated.
- **Every result can be explained.** A run keeps its plan, the digests of its inputs, the output of each test and later changes. It does not promise that a second run gives the same result.

## 2. Parts

```mermaid
flowchart LR
  P[Professor] --> CLI["thot<br/>(command line)"]
  CLI -->|starts| AGENT["Local agent<br/>(systemd user service)"]
  AGENT -->|starts and supervises| ENGINE["thot-engine<br/>(one per run)"]
  CLI <-->|status, approval, cancel| ENGINE
  ENGINE -->|requests to save| AGENT
  AGENT --> RUN["runs/&lt;run ID&gt;/"]
  ENGINE --> PROVIDER["Platform<br/>kvm-alpine, kvm-debian or local"]
  PROVIDER --> VM["VM of one student<br/>(local: a private folder)"]
  ENGINE <-->|tests and results| GUEST["Guest agent<br/>inside the VM"]
  CLI -->|reads| RUN
```

| Part | Code | What it does |
| --- | --- | --- |
| Command line, `thot` | `apps/thot-cli` | Checks projects, prepares instances, starts and follows runs, and shows reports |
| Local agent | `apps/thot-cli`, service `thot-local-agent.service` | Starts the engine, restarts it if it fails, downloads submissions and writes the files of the run |
| Engine, `thot-engine` | `crates/thot-engine` | Creates the plan, runs the tests in order, calculates grades and deletes the VMs. It lives only during a run |
| Project model | `crates/thot-core` | Reads and checks configuration, and defines the data shared by all parts |
| Submissions | `crates/thot-delivery` | Reads local folders and Google Drive, and matches files to students |
| Platforms | `crates/thot-provider-kvm`, `-alpine`, `-debian` | Prepare the system image, and create and delete the VMs |
| Local platform | `crates/thot-provider-local` | Creates and deletes the folder of each student, limits and stops its processes, and installs missing packages |
| Guest agent | `apps/thot-alpine-agent` | Runs inside the VM, starts the test programs and returns their output. Debian uses the same program with the name `thot-debian-agent`. On the platform `local` it runs on the computer, as a normal user |
| Internal tests | `apps/thot-test-modules` | Programs for the [tests included in Thot](reference/tests-reference.md) |
| Reports | `crates/thot-reporting` | Reads saved runs and creates tables, CSV, YAML, JSON and PDF. It needs neither the engine nor the project definition |

**Inside the engine**

The order of the tests is separate from the work of each one:

| Module of `crates/thot-engine/src` | What it does |
| --- | --- |
| `planning/` | Checks the project and writes the plan. The type of a saved plan is `FrozenPlan`, in `thot-core` |
| `execution.rs` | Prepares the platform, goes through the students and finishes |
| `execution/scheduler.rs` | Chooses the next test: order, `requires`, retries, and what to repeat after an interruption |
| `execution/handlers/` | Does each kind of operation: submissions, Bash and test programs |
| `execution/session.rs`, `transfer.rs` | Start, replace and delete the VM of a student, and copy files to it |
| `execution/observation.rs`, `values.rs` | Turn what happened into the saved result, and pass values from one test to another |
| `sandbox_repository/on_demand/` | Writes the files of a run |
| `grading.rs`, `recovery.rs`, `retry.rs` | Calculate grades, continue an interrupted run and complete a finished one |

The engine does not know how a platform works. It only uses the contracts `SandboxProvider`, `Guest` and `Channel` of `thot-core`. Each platform keeps its own data, such as the paths of its disks, and checks it before it is saved.

**Platforms**

| Platform | Situation |
| --- | --- |
| `kvm-alpine` | Works. Small and fast; for scripts and most programs |
| `kvm-debian` | Works. For submitted VMs in OVA format, which run inside the student's VM |
| `local` | Works. Tests directly on the computer, with a warning on each use. Only for tests that do not run student programs, or when Thot is inside a VM. See [ADR 0019](decisions/0019-local-platform.md) |
| `container` | Planned |
| `kvm-custom` | Planned: a VM prepared by the professor |

The VirtualBox tests and the web interface are also planned. The four VirtualBox operations are documented, but no program for them is included.

## 3. Files

| Place | Content |
| --- | --- |
| `project.yaml` | Name of the project and shared settings |
| `definition/` | The assessment: tests, checks, rubrics, grades and the professor's own programs. Reused with every group |
| `instances/<id>/` | One group: student list, submissions and which file belongs to whom |
| `instances/<id>/deliveries/` | Original submissions. Thot only reads them |
| `runs/<run ID>/` | Everything about one run: plan, results of each student, output of each test and grades |
| `runs/<run ID>/runtime/` | Disks and temporary files of the VMs, removed by `thot cleanup` |
| `~/.cache/thot/` | Prepared system images, shared by all projects. `thot cache` lists them |
| `$XDG_RUNTIME_DIR` | Sockets, locks and the access key of the active run |
| `~/.local/state/thot/` | Which run to resume after a restart |
| `/etc/thot/`, `/usr/local/share/thot/` | Installed settings, platform profiles, tests and their digests |

Paths saved in a run are relative, so a finished run still works after its project is moved. A run never depends on another run. The files are described in the [configuration](configuration.md) and in the [student file reference](reference/student-expedient-reference.md).

Keep projects on a local disk. Thot refuses to run on network folders and removable disks, because it cannot save results safely there. Do not run a project inside a synchronized folder either: Thot cannot always detect it.

## 4. A run, step by step

```mermaid
sequenceDiagram
  actor P as Professor
  participant C as thot
  participant A as Local agent
  participant E as Engine
  participant V as VM of the student
  participant R as Run folder
  P->>C: thot run
  C->>C: Prepare the instance and check the project
  C->>A: Start
  A->>E: Start
  E->>A: Save the plan
  A->>R: Plan
  opt The tests need approval
    E-->>C: Risks
    C->>P: Approve this run? [y/n]
    P->>E: Yes
  end
  E->>E: Prepare the system image, if it is not in the cache
  loop Each student
    E->>V: Create, copy the submission
    loop Each test
      E->>V: Run
      V-->>E: Output and exit code
      E->>A: Save
      A->>R: Results
    end
    E->>V: Delete
  end
  E->>R: Grades, through the agent
  E-->>A: Finished
```

1. **Prepare.** `thot run` updates `instance.yaml` from the student list and the submissions. See [ADR 0017](decisions/0017-automated-instance-preparation.md).
2. **Plan.** The engine checks the whole project and saves a plan: tests, settings, students, system image and the digest of every program. The plan does not change during the run, so edits to the project affect only later runs.
3. **Approve.** If the plan contains a risk, such as Internet access for student programs, the professor must accept it for this run. See [ADR 0013](decisions/0013-acquisition-boundary-and-risk-authorization.md).
4. **Prepare the platform.** The engine takes the prepared image from the cache or builds it. This happens once, before the first student, and is not part of the time of any test.
5. **Test.** Students are assessed one after another. A test runs when the tests in its `requires` have passed. Every result is saved before the next test starts.
6. **Grade.** Checks and marks read the saved results; rubrics and grades combine them.
7. **Clean.** The VM of each student is deleted when their tests end. The copies of the submissions stay until `thot cleanup`, unless the assessment releases them.

After step 3 the terminal can be closed. `thot status` finds the run again.

**States of a run**

| State | Meaning |
| --- | --- |
| `starting`, `validating` | Creating the plan |
| `awaiting_authorization` | Waiting for the professor's answer |
| `running` | Preparing the platform or testing |
| `completed` | All students were processed. The status lists those who need attention |
| `failed` | The class could not be processed, for example because the image could not be prepared, or nobody answered the question in time |
| `cancelled` | Stopped or refused by the professor |

**After a run:** `thot run checks` grades the saved results again with the current rules. `thot run retry` executes only what has no result. Both work on the same run; see [regrade](configuration.md#regrade-a-saved-run) and [complete](configuration.md#complete-a-saved-run).

## 5. Tests and evaluation

A test is a program that receives arguments and returns output, an exit code and, optionally, files. Internal tests and the professor's own programs use the [same interface](reference/tests-reference.md#standalone-cli-contract), so both can also be run by hand. See [ADR 0016](decisions/0016-standalone-test-cli.md).

Collecting a submission, copying it to the VM and releasing it are also steps of the assessment: `delivery/acquire`, `delivery/transfer` and `delivery/release`. See [ADR 0011](decisions/0011-deliverable-lifecycle-as-workflow-tests.md).

| Level | Result | Reads |
| --- | --- | --- |
| Check | 0 or 1 | Results of tests, or the professor's opinion (`review`) |
| Mark | 0 to 1 | A formula with values from tests |
| Rubric | Points | Checks and marks |
| Grade | Final grade | Rubrics |

| What happened | Effect on the grade |
| --- | --- |
| The student's program is wrong, fails or takes too long | The check is judged normally |
| The submission is missing | Pending |
| The VM, the network or the test itself failed | Pending, and the student needs attention |

The [full table](configuration.md#checks-and-marks) lists every case.

## 6. Reliability

- **Saving.** The local agent writes each result to a temporary file and then renames it, so an interruption never leaves half a file. Each step writes only the files of that test, so large classes do not slow it down.
- **Interruptions.** If the engine stops, the agent starts it again, up to 5 times by default. Saved results are kept, and the interrupted test starts again in a new VM. After a restart of the computer, the run continues when the professor logs in, or at once if systemd *lingering* is enabled. Thot never changes that setting. See [ADR 0014](decisions/0014-detached-run-supervision-and-recovery.md).
- **One run at a time** for each account. A lock prevents a second one.
- **Deleting.** Thot deletes a VM or a disk only if its identity matches the record saved when it was created. Anything else is kept and reported.
- **Several versions of the rules.** Each regrading is saved as a complete new version, and one file says which is active. Reports never mix two of them.

## 7. Security

| Element | Trusted? | Protection |
| --- | --- | --- |
| Submissions and the programs in them | No | They run only in the VM of that student, as a normal user of the VM |
| Tests written by the professor | Yes | They also run in the VM |
| Programs included in Thot | Yes | Their SHA-256 digest is checked before each use |
| System images | Yes | SHA-512 digest published by Alpine or Debian, or the one set in the project |
| Other programs of the same account | Yes | None: they can read the project and the access key of the run |

- **Network.** The VMs have no network card unless a test needs one. With `student_tests: internet`, student programs can reach everything that the computer can reach, including private networks and VPNs. This always needs approval, and an administrator can forbid it.
- **Google Drive.** The access token stays in a private file of the professor's account and is never copied to a VM or a run. Its permission is read-only, but covers every file that the account can see.
- **Engine and guest agent** talk through VSOCK, a direct channel between the computer and the VM. A single-use key identifies each VM.
- **Command line and engine** talk through HTTP on `127.0.0.1`, with a random key for each run. The local agent uses a private socket.
- **Student data.** Runs, instances and their copies contain names, emails and submissions. Thot does not encrypt or delete them: protect the project folder and delete it when it is no longer needed.

## 8. Known limits

| Limit | Consequence |
| --- | --- |
| Students are assessed one after another | The run takes longer as the class grows |
| The installer checks digests, not signatures | It trusts GitHub and HTTPS. Signed releases are planned for `v1.0.0` |
| Test programs can lose data written outside the declared files | Everything else in the VM disappears with it |
| If the computer's disk fills up, the VM is paused | The run stops advancing. Free some space, cancel and [complete the run](configuration.md#complete-a-saved-run) |
| Google Drive: expired access and interrupted downloads have not been tested | Try your folder before the exam |
| HTTP and REST tests have been tested only with simulated services | Try them with the real one first |

Questions without a decision are in [another page](architecture-questions.md), and ideas not planned for `v1.0.0` in [future ideas](future-ideas.md).
