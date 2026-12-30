# Professor guide

This guide goes from an empty computer to a list of grades. It uses an example with five invented students who submit a Bash script that divides two numbers. Follow sections 1 to 9 in order the first time. Then use [your own class](#10-use-your-own-class).

| Word | Meaning |
| --- | --- |
| Project | A folder with everything about one activity |
| Assessment | The tests, checks and grades of the activity, in `definition/assessment.yaml` |
| Instance | One class that does the activity, in `instances/<name>/` |
| Run | One execution for a class, saved in `runs/<run ID>/` |
| VM | A virtual machine. Each student's work runs in a new one, which is then deleted |

<!-- dev/check_walkthrough.sh runs the blocks that follow a "walkthrough" comment. -->

## 1. Install

You need a computer with x86-64 Linux, systemd, hardware virtualization and administrator access. This guide has been tested with Debian 13.

Install the programs that Thot uses, and give your account access to virtual machines:

```sh
sudo apt update
sudo apt install curl git python3 qemu-system-x86 qemu-utils libvirt-daemon-system libvirt-clients virtinst libguestfs-tools cloud-image-utils
sudo usermod -aG kvm "$USER"
```

**Restart the computer.** Thot works in the background with your account, and only a new session has the new permission.

Download the installer of the version you want from the [releases page](https://github.com/cbarahon/thot/releases) and run it:

```sh
version=v0.3.2   # replace with the version you want
curl -fLO "https://github.com/cbarahon/thot/releases/download/$version/thot-install.sh"
sudo THOT_VERSION="$version" bash thot-install.sh
```

- This guide is for version `v0.3.2` and later. If that version is not on the releases page yet, [build it from the source](../development-and-operations.md#install-a-local-build). Versions `v0.1.x` are a different, older product.
- Versions `v0.x` are test releases. Always give the version: without `THOT_VERSION`, the installer does not find them.
- Before you install another version, export the reports you need and let any run finish. Thot may not read runs saved by an earlier test release.

Use `sudo` only to install. Run every other command with your normal account.

## 2. Check the computer

<!-- walkthrough: kvm -->
```sh
thot --version
test -w /dev/kvm && test -w /dev/vhost-vsock && echo "virtual machines: ready"
virsh -c qemu:///session list --all
df -h ~
```

The second command must print `virtual machines: ready`, and the third an empty list. If not, see [problems](#problems). Keep at least 10 GB free for this example. Large submissions, such as whole virtual machines, need much more.

## 3. Create a project

Work in your home folder. Thot does not save runs in `/tmp` if the system keeps it in memory, as Debian 13 does.

The easiest way is to copy an example. Get the examples of your version:

```sh
git clone https://github.com/cbarahon/thot.git thot-source
git -C thot-source checkout "v$(thot --version | cut -d' ' -f2)"
```

If you built Thot from the source, you already have the examples in that folder. Copy one and enter it:

<!-- walkthrough: check -->
```sh
cp -r thot-source/examples/bash-hello-world division
cd division
```

The folder contains:

```text
division/
├── project.yaml                  name of the project
├── definition/assessment.yaml    tests, checks and grades
└── instances/demo/
    ├── instance.yaml             students and their files
    └── deliveries/               submitted files; Thot never changes them
```

Open `definition/assessment.yaml`. A test runs the submitted script and saves what it prints. A check decides if that is right. For example, the test `divide` calculates 12 / 3, and the check `division` expects a 4. [Creating a project](creating_project.md) explains each part.

## 4. Validate

<!-- walkthrough: check -->
```sh
thot validate
thot run --plan
```

`thot validate` finds mistakes in the project. It starts no VM and changes nothing. A correct project gives:

```text
Bash hello world / demo: 5 students, 5 workflow nodes. Plan e636cc6a…
```

`thot run --plan` shows the complete plan. At the end it gives the system that the VMs will use and the longest possible time per student.

## 5. Run

<!-- walkthrough: kvm -->
```sh
thot run
thot status --watch
```

`thot run` prints the run ID and continues in the background: when it returns, the run has not stopped. `thot status --watch` shows the progress until the end; you can use it at any time:

```text
Run run_20261230_095824_629 of demo: running, 8 of 25 tests ended

Student    acquire-script transfer-script divide divide-by-zero invalid-format Min
──────────────────────────────────────────────────────────────────────────────────
student-01       ✔               ✔          ✔          ✘              ✘        0.3
student-02       ✔               ✔          ✔          ▶              ·        0.2
student-03       ·               ·          ·          ·              ·          -
```

A `✘` only means an exit code other than 0, which can be the right answer. `!` is an infrastructure error. `Min` is the time used by the tests of the student. Without a UTF-8 terminal, the symbols are `Ok`, `Ko`, `!`, `R` (running) and `P` (pending).

You can close the terminal while you stay logged in to the computer. If you connect with SSH, closing the connection logs you out and [the run stops until you log in again](#continue-after-a-restart).

The first run takes longer, because Thot downloads and prepares the system of the VMs.

`thot cancel` stops a run. To finish it later, use `thot run retry`.

If an assessment gives the VMs access to a network, Thot explains the risk and asks `Approve this run? [y/n]`. This example does not need it.

## 6. Review the results

<!-- walkthrough: kvm -->
```sh
thot report
thot report test_stats
```

The grades of the example must be 10, 9, 5, 8 and 0.

In the first table, `X` only means that the program ended with an exit code other than 0. That can be the right answer: dividing by zero must end with code 2, so every student has an `X` there. The second table shows if each answer is right.

To see why a student has a grade, open `runs/<run ID>/<student ID>.yaml`. It lists the result of each test and check, with what the program printed:

```yaml
- id: divide-by-zero
  outcome: completed
  diagnosis: test exited with code 2
  exit_code: 2
  stdout: ''
  stderr: Division by 0
```

Only the first 1 KiB of each output is shown. The complete output is in `runs/<run ID>/<student ID>/`. [All the fields](../reference/student-expedient-reference.md) are in the reference, with the filters that choose what is shown.

### What gives a mark and what stays pending

**A student's failure gives a mark.** If a program does not work, its checks are not met and cost points.

**A technical problem leaves the result pending.** If a VM disconnects, the student gets no grade until you repeat the test. A missing submission is also pending: Thot doesn't turn it into a zero. The [full table](../configuration.md#checks-and-marks) lists every case.

### How a run ends

| State | Meaning | Exit code |
| --- | --- | --- |
| `completed` | Every student was processed | 0 |
| `completed`, with attention | Some results are missing because of a technical problem | 3 |
| `failed` | The class could not be processed, for example because the VM image could not be prepared | 1 |
| `cancelled` | You stopped the run or refused its authorization | 1 |

`thot status` lists the students who need attention, with the reason. `thot run retry` completes any of these runs, unless the run ended before Thot saved its plan.

`thot run` returns 0 as soon as the run continues in the background. In a script, use the exit code of `thot status --watch`.

## 7. Correct and repeat

You never have to repeat the whole class:

| You want to | Use |
| --- | --- |
| Apply new checks, points or emails, without running programs | `thot run checks` |
| Finish a run, or add students, tests or late submissions | `thot run retry` |
| Start again, or use another class or type of VM | `thot run` |

### Change the grading

Suppose the right quotient must be worth 4 points and the division-by-zero message 2. In `definition/assessment.yaml`, change the weights:

```yaml
      - {input: division, weight: 4}
      - {input: zero-status}
      - {input: zero-text, weight: 2}
```

<!-- walkthrough edit: kvm
sed -i 's/{input: division, weight: 5}/{input: division, weight: 4}/; s/{input: zero-text}/{input: zero-text, weight: 2}/' definition/assessment.yaml
-->
<!-- walkthrough: kvm -->
```sh
thot run checks
thot report
```

Now `student-03` has 6 points instead of 5. If a change makes the saved results invalid, such as different arguments for a test, Thot gives every reason and changes nothing. [See what is accepted](../configuration.md#regrade-a-saved-run).

### Complete a run

Suppose that `student-02` submits a corrected script. Replace the file in `instances/demo/deliveries/student-02/` and use:

<!-- walkthrough edit: kvm
cp instances/demo/deliveries/student-01/divide.sh instances/demo/deliveries/student-02/divide.sh
-->
<!-- walkthrough: kvm -->
```sh
thot run retry --plan     # show what would be executed, and why
thot run retry            # execute it and grade the run again
thot status --watch
```

Only `student-02` is executed. The same command adds a new student, a new test or a result lost because of a technical problem.

Sometimes a program fails because of the computer, but it ends normally, so Thot cannot notice. Repeat that test yourself:

<!-- walkthrough: kvm -->
```sh
thot run retry --student student-04 --test divide
thot status --watch
```

Each retry uses a new VM, so list in `requires` every test that another one needs. [See all the rules](../configuration.md#complete-a-saved-run).

### Try only some students

Before running a large class, try one or two students. This starts a new run with only them:

<!-- walkthrough: kvm -->
```sh
thot run --student student-01 --student student-03
thot status --watch
```

Reports use the latest run. To choose another one, find its ID with `thot report runs` and add it to the command, for example `thot report RUN_ID`.

### Grade something by hand

Some things need your judgement, such as the clarity of the code. Add a check with `operation: review`, and give it a point:

```yaml
checks:
  clarity:
    tests: [divide]
    operation: review
    parameters: {prompt: "Is the code clear?"}
```

```yaml
      - {input: division, weight: 3}
      - {input: clarity}
```

<!-- walkthrough edit: kvm
sed -i 's/{input: division, weight: 4}/{input: division, weight: 3}\n      - {input: clarity}/; s/^checks:$/checks:\n  clarity:\n    tests: [divide]\n    operation: review\n    parameters: {prompt: "Is the code clear?"}/' definition/assessment.yaml
-->
The grades stay pending until you answer for each student:

<!-- walkthrough: kvm -->
```sh
thot run checks
thot review RUN_ID student-01 clarity pass "Short and clear"
thot review RUN_ID student-03 clarity fail "The names do not help"
thot report
```

Each answer is saved with your account and the date, and cannot be changed.

## 8. Export the grades

<!-- walkthrough: kvm -->
```sh
thot report grades --all
```

This creates the folder `grades/<run ID>/` with:

| File | Content |
| --- | --- |
| `professor_grades.pdf` | The grades of the class |
| `moodle_grades.csv` | The grades in a format that Moodle imports. A pending grade is empty |
| `students/` | One PDF per student with the tests and what the program printed. Keep the folders beside the PDFs, because they contain the linked files |

The other reports accept `--csv`, `--yaml` or `--json`. `thot report --help` lists them.

## 9. Keep or delete

A project is an ordinary folder. When no run is active you can copy, move or archive it, and its finished runs keep working.

`thot cleanup` deletes the temporary files of a run, such as its copies of the submissions. It keeps the results and the original files:

<!-- walkthrough: kvm -->
```sh
thot cleanup RUN_ID
```

To delete a run completely, remove its two folders afterwards. **This cannot be undone:**

<!-- walkthrough: kvm -->
```sh
rm -rf runs/RUN_ID grades/RUN_ID
thot cache
```

`thot cache` lists the prepared systems, which can take several gigabytes. Thot does not delete them. You can delete the folder of any of them when no run is active; Thot prepares it again if necessary.

**Student data is your responsibility.** Runs, reports and copies of the project contain names, emails, submissions and every extra column of the class list. Follow the rules of your institution about where to keep them and for how long.

## 10. Use your own class

Each class is a folder in `instances/`, and all of them use the same assessment. Create one with its list of students and their files:

<!-- walkthrough: check -->
```sh
mkdir -p instances/autumn/deliveries/bo
cat > instances/autumn/students.csv <<'END'
student_id,name,email
ana,Ana Example,ana@example.org
bo,Bo Example,bo@example.org
eva,Eva Example,eva@example.org
END
cp instances/demo/deliveries/student-01/divide.sh instances/autumn/deliveries/ana_divide.sh
cp instances/demo/deliveries/student-02/divide.sh instances/autumn/deliveries/bo/divide.sh
cp instances/demo/deliveries/student-04/divide.sh instances/autumn/deliveries/work.sh
```

The list can be a file exported from Moodle or a spreadsheet, with headers in English, Spanish or Catalan. Remove columns with private data that you do not need: Thot saves all of them.

Prepare the class. Thot looks for the ID, name or email of each student in the names of the files and folders:

<!-- walkthrough: check -->
```sh
thot instance prepare --instance autumn
thot instance review --instance autumn
```

Here Thot finds the files of Ana and Bo, but `work.sh` could belong to anybody, so it leaves it without a student. Assign it yourself:

<!-- walkthrough: check -->
```sh
thot instance assign --instance autumn --student eva --delivery script --file work.sh
thot instance review --instance autumn
thot validate --instance autumn
```

The project now has two classes, so say which one you want: `thot run --instance autumn`.

- Correct the list in `students.csv`, or one value with `thot instance set`. Do not edit the generated `instance.yaml`.
- `thot run` prepares the class again if the list or the files have changed.
- To read the submissions from Google Drive, see [where submissions come from](delivery-agents.md).

## Common tasks

### Test a published web service

If the students publish a website or an API, put its address in a column of `students.csv` and allow the VMs to use the Internet:

```yaml
# In platforms[0] of definition/assessment.yaml
platform:
  network: {student_tests: internet}
```

Thot asks for your approval at the start of each run. **A program in the VM can then also reach other computers that yours can reach**, for example in your home or through a VPN. The built-in HTTP and REST tests only use public addresses. An administrator can forbid this with `host.allow_internet: false` in `/etc/thot/system.yaml`. See the [RoomBook example](../../examples/roombook/README.md).

### Assess speed

To give a point only for a correct answer in less than 3 seconds, set `timeout_seconds: 3` in the test and require both the exit code 0 and the right output. See the [complete example](../configuration.md#time-limits-and-cut-output).

- Compile in a separate test, so that compilation does not count.
- Try a reference solution first, because speed depends on the computer.

### Use the same system for two classes

Thot uses the latest Alpine or Debian image for each new run, so two classes examined on different days can get different versions. To avoid it, [fix the image](../configuration.md#choosing-the-image) in the project.

### Examine without Internet access

Run the assessment once with Internet access before the exam. Thot then uses the system that it prepared, and says so.

### Continue after a restart

A run also stops when you log out, for example when you close an SSH connection. An interrupted run continues when you log in again. To let it continue without logging in, enable *lingering* for your account: `loginctl enable-linger "$USER"`. Thot never changes this setting. [More about interrupted runs](../../deploy/ON_DEMAND.md#interrupted-runs).

## Problems

| You see | Do this |
| --- | --- |
| `/dev/kvm` does not exist | Enable virtualization (VT-x or AMD-V) in the settings of the computer. In a virtual machine, enable nested virtualization |
| `/dev/kvm` or `/dev/vhost-vsock` exists, but section 2 does not print `ready` | Check that `groups` contains `kvm`. If not, repeat `usermod` in section 1 and restart |
| `guest agent did not connect over VSOCK within 180 seconds`, for every student | The VMs start too slowly. This happens if the computer is a virtual machine inside another one: use a physical computer. If they are only a little slow, increase [`runtime.guest_boot_timeout_seconds`](../configuration.md#shared-settings) |
| `select an instance with --instance` | The project has several classes: add `--instance <name>`, or run the command inside `instances/<name>/` |
| `no project.yaml found` | Enter the folder of the project |
| A run is already active | Thot executes one run at a time per account. Wait, or stop it with `thot cancel` |
| The run does not advance after the disk was full | Free some space. Use `thot cancel` and then `thot run retry` |
| A virtual machine was not removed | Use `thot cleanup RUN_ID` and repeat the command |
| Anything else | `thot status` gives the reason. The details are in `journalctl --user -u thot-local-agent` |
