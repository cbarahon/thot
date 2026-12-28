# Professor guide

## Preparing and reviewing a class from CSV

Place `students.csv` in `instances/<instance-id>/`. Include only information you intend to retain in the project and run history. All columns beyond identity become student properties with their original names. For RoomBook use `web_ip` and `api_ip`. For file assessments add local originals under `deliveries/` or configure a Drive source.

```sh
thot validate --instance IABD2026
thot instance prepare --instance IABD2026 --dry-run
thot instance prepare --instance IABD2026
thot instance show --instance IABD2026
thot instance review --instance IABD2026
thot validate --instance IABD2026
thot run --instance IABD2026
```

Review missing values and uncertain assignments. Correct the CSV or save exceptions with `instance set` and `instance assign`; these commands persist corrections in `overrides.yaml`. Preparation previews student changes with `--dry-run`, backs up generated output on refresh, and stops when it detects manual edits or stale corrections. A normal new `thot run` automatically prepares a selected or unique CSV-backed instance before freezing its plan. `thot validate` and `thot run --plan` are read-only. Use [plan 006](../on-demand-architecture-migration/006-instance-flow-plan.md) for details and current qualification limits.

For RoomBook, review the counts and any repeated write destination before
launch. A blank API cell leaves the frontend eligible. Missing input reasons
appear in `thot report --instance IABD2026 --json`. Correct the CSV or save
a property exception and start a fresh run to collect new evidence. If a
student disappears from the CSV, automatic launch stops so you can review
the removal with `--dry-run` and prepare explicitly.

## Current workflows

See the [tests reference](../reference/tests-reference.md) for current operation support. Under the [approved infrastructure codes](../reference/tests-reference.md#reserved-infrastructure-codes), a probable infrastructure warning calls for reviewing stderr and the guest environment before grading. The same codes apply to external programs.

> **On-demand v1.** Keep originals in `instances/<group-id>/deliveries/`. Assign nested paths such as `file:student-01/divide.sh` in the instance and use only logical delivery IDs in the assessment. Staging and evidence belong to the run. See the [v1 source rules](../configuration.md#instance-data-and-source-identities). The released workflows below use their existing intake rules.

## Install

On x86-64 Debian with systemd, hardware virtualization and administrative
access, install the host tools and Thot:

```sh
sudo apt update
sudo apt install curl git qemu-system-x86 libvirt-daemon-system libvirt-clients virtinst libguestfs-tools cloud-image-utils
sudo systemctl enable --now libvirtd
sudo virsh net-start default || true
sudo virsh net-autostart default
sudo usermod -aG kvm,libvirt,libvirt-qemu "$USER"
sudo install -d -o "$USER" -g libvirt-qemu -m 2770 /var/lib/libvirt/images/thot-kvm-debian
version=v0.2.1   # replace with the version you want
curl -fLO "https://github.com/cbarahon/thot/releases/download/$version/thot-install.sh"
sudo THOT_VERSION="$version" bash thot-install.sh
```

Choose the version on the [releases page](https://github.com/cbarahon/thot/releases).
Versions `v0.x` are test releases. Always give the version when you install one:
without `THOT_VERSION`, the installer does not find test releases.

Log out and in to apply group membership. Check `/dev/kvm`, `virsh -c
qemu:///system list --all`, network availability and free disk space. The
installer prints the version, also stored in `/usr/local/share/thot/VERSION`.
The installer verifies the release archive checksum. It does not install
VirtualBox or the KVM host dependencies.

## Guest network access

For an assessment that checks a deployed public service, set the platform policy in `definition/assessment.yaml`:

```yaml
platform:
  network:
    student_tests: internet
```

This requests outbound networking for the outer KVM guest and requires approval when the run starts. The host can disable this capability with `host.allow_internet: false` in `/etc/thot/system.yaml`. Internet mode may reach private and VPN-accessible destinations through the workstation. Built-in HTTP and REST operations restrict requests to public addresses. Network scanning and SSH observation operations continue to use an explicitly configured isolated lab with `student_tests: allow`.

## Create a project

Copy the example from the same tag as the installed release:

```sh
git clone https://github.com/cbarahon/thot.git "$HOME/thot-source"
git -C "$HOME/thot-source" checkout "$(cat /usr/local/share/thot/VERSION)"
cp -a "$HOME/thot-source/examples/ova-screening-kvm-debian" "$HOME/ova-screening"
cd "$HOME/ova-screening"
thot validate
```

Edit `students.yaml` and `assignments.yaml`: each assignment's `student_id`
must match the roster, and its `deliverable` must match a file in `deliveries`.
The example accepts an OVA named `ArchLinux_Dualboot.ova`; place your test file
there or change the assignment. In `configuration.thot.yaml`, configure the
sandbox resources, ordered tests, checks and rubric. The example creates a
Debian sandbox, inspects the OVA, imports it, captures boot evidence, and
removes its VM. See
[the example](../../examples/ova-screening-kvm-debian/README.md) for the full
walkthrough, including Google Drive consent and assignment examples.

Local deliveries are the default. To use Google Drive, configure
`delivery_agent` with `kind: gdrive` and your folder URL, then use
`thot deliveries list` to authorize and inspect files. A revoked or expired
refresh token requires renewed consent. See [delivery setup](delivery-agents.md).

## Run and inspect

```sh
thot validate
thot deliveries list .
thot run
thot status --watch
thot log
thot report
```

`thot run` starts a background job and prints a run ID. `thot status` and
`thot log` show progress; `thot report` is available after completion. Results
are stored in the project's `results` directory. A missing submission or an
infrastructure failure needs review; it is not automatically a student zero.

### Run only some students

```sh
thot run --student ana
thot run --student ana --student bo
```

Use the IDs of the roster. An unknown or repeated ID is refused before a run is
created. The new run contains only these students, and `thot run checks` keeps
the same selection.

### Read what a test printed

Each student has a file in the run folder, for example
`runs/<run ID>/ana.yaml`. It gives the result of each test and names the files
with its output:

```yaml
- id: compile
  outcome: completed
  diagnosis: test exited with code 1
  exit_code: 1
  stdout: id-ana/id-compile/stdout
  stderr: id-ana/id-compile/stderr
```

Paths start in the run folder. The student PDF from `thot report grades --all`
includes the output, so you do not have to open the files one by one.
[See all the fields](../reference/student-expedient-reference.md).

### Correct a mistake after a run

A finished run can be graded again without running the tests. Correct the
project, for example a check or a student's email, and use:

```sh
thot run checks
thot report grades --all
```

Thot lists the changes it accepts. If a change makes the saved results invalid,
such as different test parameters, it lists every reason and changes nothing.
[See what is accepted](../configuration.md#regrade-a-saved-run).

### Complete a run

Suppose that the disk was full during Ana's last test, Bo delivered late, and you
have added a test. You do not have to repeat the class:

```sh
thot run retry --plan     # show what would be executed, and why
thot run retry            # execute it and grade the run again
```

Only the missing tests are executed, with the tests that they require. A long
test that has finished is not repeated.

| You want to | Use |
| --- | --- |
| Start again, or use another instance or platform | `thot run` |
| Finish a run, or add students, tests or late submissions | `thot run retry` |
| Apply new checks, marks or emails, without executing tests | `thot run checks` |

If a student's program failed because of a problem of the computer, Thot may not
notice, because the program ended normally. Repeat that test yourself:

```sh
thot run retry --student ana --test compile
```

Each retry uses a new VM, so list in `requires` every test that another one
needs. [See all the rules](../configuration.md#complete-a-saved-run).

You can move or copy the project when no run is active. Its finished runs keep
working in the new folder.

`thot run --plan` runs nothing. It prints the plan and the longest possible time
per student, counting the VM start, the tests and their retries. There is no
total time limit per student: each test has its own `timeout_seconds`. If a
project still has `student_timeout_seconds`, Thot shows where it is; delete that
line.

### How a run ends

| State | Meaning | Exit code |
| --- | --- | --- |
| `completed` | Every student was processed | 0 |
| `completed`, with attention | Some results are missing because of a technical problem | 3 |
| `failed` | The class could not be processed, for example because the project is not valid or the VM image could not be prepared | 1 |
| `cancelled` | You stopped the run or refused its authorization | 1 |

`thot run retry` completes any of them, unless the run ended before Thot saved its
plan, for example because the project was not valid.

For example, if Ana's VM does not start, the other students are still assessed
and the run ends as `completed` with this message:

```text
1 student needs attention: ana
```

A wrong answer or a missing submission does not need attention. `thot status`
lists the affected tests under `attention`, with the reason.

`thot run` returns 0 as soon as the run continues in the background. A script
that needs the final result should use the exit code of `thot status --watch`.

### What gives a mark and what stays pending

A student's failure gives a mark. For example, if Ana's program does not compile,
the checks of the test that runs it are not met. A result stays pending only
after a technical problem, such as a VM that disconnects. The
[full table](../configuration.md#checks-and-marks) lists every case.

To give a point only for a correct answer in less than 3 seconds, set
`timeout_seconds: 3` in the test and combine two checks, exit code 0 and the
expected output, in a rubric with `calculation: min`. See the
[complete example](../configuration.md#time-limits-and-cut-output). Two
recommendations:

- Compile in a separate test, so that compilation does not count.
- Try a reference solution first, because speed depends on the computer.

### Files and disk space

The optional `runtime.virtiofs_enabled: true` transport uses a normal writable
host directory and does not require root. Thot checks declared and collected
outputs against the configured byte and file-count limits, but these checks
happen after guest writes; they do not stop a test from filling the host
filesystem. If output size is a concern, place Thot's exchange and run storage
on a filesystem with project or user quotas, or monitor free space and keep
untrusted workloads on a dedicated volume. Configure and verify such quotas
using your host operating system's filesystem tools before running students'
work. The default transport does not need this option. Large OVA runs require
substantial free disk and memory. The
8.49 GB example OVA completed on the test host, but available memory fell below
2 GiB and the guest OS boot was not verified.

For a smaller example using instructor shell tests, see
[the KVM Alpine sample](../../examples/kvm-alpine-poc/README.md). For operation
parameters and scoring, see [project guide](creating_project.md).
