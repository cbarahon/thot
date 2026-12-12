# `thot` command-line client

Start in the project directory. Use the same commands for a KVM project or a daemon evaluation.

```sh
thot run
thot validate
thot status --watch
thot log --follow
thot report
```

The configuration selects the backend. The launch command returns a run ID and releases the terminal. For sandbox projects, status and log select the last launch in the current project. Specify a run ID to inspect an earlier launch. A worker that exits unexpectedly shows as interrupted. The technical log is under `results/.jobs/<job-id>/worker.log`; verified evidence is under `results/run_<date>-<time>/`. Read an older or imported run directly with `thot sandbox report RUN_DIR`. Daemon status selects the latest run for the current project and daemon logs include its expedients. Use `--host` and `--port` before the command to select a daemon endpoint.

The worker updates its heartbeat every ten seconds. A separate five-second heartbeat comes from the guest during a test. The KVM defaults are in `/etc/thot/sandbox-defaults.yaml` or `${XDG_CONFIG_HOME:-~/.config}/thot/sandbox-defaults.yaml`. Override individual keys in the project. For working paths and timeouts the precedence from lowest to highest is installed defaults, project `runtime`, project `.env`, process environment. Supported keys are `THOT_KVM_ALPINE_ROOT`, `THOT_KVM_DEBIAN_ROOT`, `TMPDIR`, `THOT_HOST_COMMAND_TIMEOUT_SECONDS`, `THOT_AGENT_IDLE_SECONDS`, `THOT_GUEST_BOOT_TIMEOUT_SECONDS` and `THOT_TRANSFER_TIMEOUT_SECONDS`. The project can override CPU, RAM and disk once under `sandbox_platforms[].lifecycle.template_vm`. Limits govern execution times and output sizes. [OVA example](../../examples/ova-screening-kvm-debian/configuration.thot.yaml)

## Command reference

```text
thot [-h HOST] [-p PORT] import students <file.csv>
thot [-h HOST] [-p PORT] get students [csv]
thot [-h HOST] [-p PORT] assignments guess [--json]
thot [-h HOST] [-p PORT] assignments get [--json]
thot [-h HOST] [-p PORT] assignments import <FILE.yaml|json> [--json]
thot run [PROJECT] [--deliveries DIR] [--agent PATH]
thot status [RUN_ID] [--watch]
thot log [RUN_ID] [--follow]
thot validate [PROJECT]
thot config show [PROJECT] --effective
thot report [RUN_ID] [--json|--csv|--html FILE]  # sandbox
thot archive export RUN_DIR ARCHIVE.zip | import ARCHIVE.zip DEST_DIR
thot run list
thot [-h HOST] [-p PORT] run create <PROJECT_PATH> [--deliveries DIR]
thot [-h HOST] [-p PORT] run create --project <PROJECT_PATH> [--deliveries DIR]
thot [-h HOST] [-p PORT] run status [RUN_ID]
thot [-h HOST] [-p PORT] run checks [RUN_ID]
thot [-h HOST] [-p PORT] run delete RUN_ID
thot [-h HOST] [-p PORT] run expedient EXPEDIENT_ID
thot [-h HOST] [-p PORT] run cancel RUN_ID
thot [-h HOST] [-p PORT] run cleanup EXPEDIENT_ID
thot sandbox run [PROJECT_DIR] [--agent PATH]
thot sandbox report <RUN_DIR> [--view instructor|student|export] [--json|--csv|--html FILE]
thot sandbox export <RUN_DIR> <ARCHIVE.zip>
thot sandbox import <ARCHIVE.zip> <DEST_DIR>
thot deliveries list [PROJECT_DIR]
thot deliveries get <NAME> [PROJECT_DIR] [--output PATH]
thot [-h HOST] [-p PORT] report runs [--csv|--yaml|--json]
thot [-h HOST] [-p PORT] report deliveries [RUN_ID] [--csv|--yaml|--json]
thot [-h HOST] [-p PORT] report deliveries tests [RUN_ID] [--csv|--yaml|--json]
thot [-h HOST] [-p PORT] report deliveries checks [RUN_ID] [--csv|--yaml|--json]
thot [-h HOST] [-p PORT] report test_stats [RUN_ID] [--csv|--yaml|--json]
thot [-h HOST] [-p PORT] report checks_stats [RUN_ID] [--csv|--yaml|--json]
thot [-h HOST] [-p PORT] report rubric_stats [RUN_ID] [--csv|--yaml|--json]
thot [-h HOST] [-p PORT] report expedients [RUN_ID] [--csv|--yaml|--json]
thot [-h HOST] [-p PORT] clean
thot [-h HOST] [-p PORT] prune
thot [-h HOST] [-p PORT] reset
```

`thot sandbox run` is a compatibility alias for `thot run`. The local Linux KVM workflow supports `kind: kvm-alpine` and `kind: kvm-debian`. It
loads `configuration.thot.yaml`, the configured student and assignment files,
the selected delivery agent, and instructor tests from the project directory. It does not need
`thotd`; it launches disposable KVM guests and delegates test and rubric
evaluation to `thot-engine`. Results are written under
`PROJECT_DIR/results/run_<YYYY-MM-DD-HH-MM-SS>/<student_id>/<test_id>/`,
preserving earlier evaluations. Each student folder also contains
`expedient.json`; test output and evidence files sit directly in the test
folder (for example, `capture001.png`).
After a run, `thot report` in the project directory verifies the
committed run journal and evidence hashes before displaying a compact
student/item summary. Use `--json` or `--csv` for spreadsheet/import workflows,
or `--html report.html` to write a self-contained offline report. The HTML
export is presentation output; the verified run folder remains the source of
truth. `thot sandbox report --view` selects a report privacy projection before table, JSON, CSV or HTML rendering. The default is `instructor`; `student` omits operational evidence, and `export` redacts URLs, credentials and raw contexts. `thot sandbox export` remains an instructor archive and creates a stored (no recompression) ZIP only from
a complete integrity-verified run. `thot sandbox import` rejects unsafe paths,
links, duplicates, and oversized archives, then verifies the run before
accepting it. Imported evidence can be reported with the same command; it does
not restore a VM or replay tests.

Run it from the project directory with `thot run` after the one-time [host setup](../../deploy/README.md). The KVM host
needs `/dev/kvm`, libvirt/QEMU, `virt-install`, `qemu-img`, `cloud-localds`,
`guestfish`, and `curl`. Install the static `thot-alpine-agent` beside `thot`,
or pass its path with `--agent`. The runner checks its configured version and
protocol before creating guests. A starter project and configuration are in
[`examples/kvm-alpine-poc`](../../examples/kvm-alpine-poc/).

The current local provider supports one KVM platform per project. Student
guests have no virtual network device. The preparation guest uses the
libvirt `default` network to install configured platform packages; professor
preparation scripts run with guest root access. Treat project configuration
and those scripts as trusted instructor input. Ensure the network is active
with `sudo virsh net-start default` and enabled at boot with
`sudo virsh net-autostart default`. Infrastructure failures stop the worker and
do not create a student grade.

`thot deliveries list PROJECT_DIR` previews the configured source and reports
deliverable names, sizes, and available dates. `thot deliveries get NAME
PROJECT_DIR --output PATH` retrieves one item for inspection and refuses to
overwrite an existing path. Without `delivery_agent` in project YAML, Thot
uses local `delivery_folder`; if omitted, it derives the folder from the
student-deliverable path template or defaults to `delivery`. Assignments in
the KVM sandbox project refer to exact names from this inventory.

For Google Drive, configure `delivery_agent.kind: gdrive` and a folder URL.
The developer registers the OAuth Desktop app and can bundle its client credentials in the release; professors consent individually. See the [professor instructions](../../docs/guides/delivery-agents.md#google-drive-professor-setup)
and [developer setup](../../docs/guides/google-drive-developer.md).

Bare `thot run` searches the current directory for exactly one supported
`.thot` archive or a root `configuration.thot.yaml` / legacy
`configuration.yaml` project source and starts it. A configuration file selects its containing directory. It reports an error
if no source or multiple sources are found. Use `thot run list` to list saved
runs. The `create` forms accept an archive path or project directory;
`--project` is an explicit spelling of the project path. Without
`--deliveries`, the engine uses `delivery_folder` from
`configuration.thot.yaml` (or legacy `configuration.yaml`); relative paths resolve from the archive's containing directory or the project
directory, and absolute paths are accepted. A delivery override can point
anywhere the daemon can read. Assignment commands index the project's direct
`.ova` children before a run begins. Deliveries without assigned students are
skipped. Every imported project student gets an expedient, including students
without a delivery; those expedients have empty test, check, and rubric sections.
Set `not_delivered_mark` to a number to use it for every evaluation item on such
an expedient, or leave it `null` (the default) for a blank mark. If no student
has a delivery, the run still creates and finishes their expedients without
running tests.

`thot run checks [RUN_ID]` reevaluates configured checks against saved test
results, recalculates configured rubrics and evaluation items, then updates each
student's `checks`, `rubrics`, and `evaluation.results` sections. It also applies
configured CSV imports. Expedients without a delivery retain blank checks and
rubrics and receive `not_delivered_mark` for each evaluation item. Without an ID,
it selects the most recently created finished run. It always reads the
configuration and supporting files from the run snapshot, so later project edits
do not change a previous run's regrade.
It does not start or repeat tests. Check results replace the previous `checks`
section, rubric results and final evaluation marks replace their previous sections.

`rubrics_multiplier` and `evaluation_multiplier` in `configuration.thot.yaml` default
to 1 and must be positive finite numbers. The first scales check values before
rubric calculations; the second scales each final evaluation item. If both are
set to values other than 1, run creation returns a warning because the scales
compound.

Successful run and expedient responses are printed as human-readable YAML,
with stdout/stderr shown as literal blocks and test, check, rubric, and evaluation fields
ordered for scanning. Expedients show general run/delivery details, student
data, tests, checks, rubric results, then final evaluation marks. Visible `\n` and `\t` sequences in these output fields
are rendered as line breaks and tabs. The HTTP API continues to use JSON.
Student commands also print structured output as YAML. The explicit
`get students csv` form remains CSV.

`thot run status` without an ID requires exactly one queued, running, or
cancelling run; otherwise specify `RUN_ID`. Status output includes one
expedient per student, its assigned delivery, and lifecycle state (`pending`,
`running`, or `finished`). Cleanup uses the persisted agent context and checks
recorded VM identity and storage ownership. New evaluations are saved under the
project `results/run_<YYYY-MM-DD-HH-MM-SS>/` directory (archive sources use the
managed artifact project root). Each student has a directory containing their
expedient and one directory per test; test evidence is placed directly beside
the test's captured output. The run root contains `run.yaml` and the project
snapshot. Older runs under `runs/` remain readable and maintainable.

`thot report runs` shows run status, start/finish time, duration, and test
progress/error totals. For each active run, it also shows a delivery table with
delivery status and timing plus pending, running, failed, completed, and total
test counts. `thot report deliveries [RUN_ID]` summarizes test and
check outcomes once per distinct delivery, including the number of students
sharing it. Without `RUN_ID`, delivery reports use the newest saved run.
`thot report deliveries tests` and `thot report deliveries checks` show a
pass/error column for each configured test or check. Reports use a terminal
table sized from the console width, with data-based column widths, concise
two-line headers, and long values truncated as needed. Select `--csv`,
`--yaml`, or `--json` to export the same report data. The JSON API routes are
`GET /api/v1/reports/runs` and
`GET /api/v1/reports/deliveries?run_id=...&view=summary|tests|checks`.

`thot report test_stats`, `checks_stats`, and `rubric_stats` show per-item
success/failure or score distributions, pending/running counts, average and
percentile execution times, and diagnostic signals for all expedients in the
selected run. These commands default to the newest run.
`thot report expedients [RUN_ID]` shows test, check, rubric, and final evaluation matrices; test/check cells
use `Ok`, `X`, `R`, or blank, and rubric marks are rounded to at most three
decimal places. Matrix and statistics reports accept the same export flags.

`thot clean` removes orphaned Thot artifacts and VMs only when ownership can be
verified; the VM inventory portion still uses the daemon's local `VBoxManage`.
`thot prune` keeps the newest run per project and requires an interactive `y`
confirmation before removing older run folders and indexed data. `thot reset`
requires typing a generated six-digit code; it clears Thot's run folders and
local index while preserving installation configuration, project inputs, and
original deliveries. Prune and reset stop if a run still has agent cleanup
pending. Unverified external files are reported and preserved.

API settings resolve from command-line options, then the first available file
among `./thot-config.yaml`, `./.thot-config.yaml`, and
`~/.config/thot/thot-config.yaml`. Files accept scalar `host`/`server` and
`port` keys. Command-line options override the file.

CSV import recognizes common Catalan, Spanish, and English headers. Unknown
columns are retained as project-scoped string properties and included when
exporting that project's student CSV. Malformed rows are reported on stderr,
and validation of student data remains in the server.

Student operations are scoped to one project. When the current directory has a
root `configuration.thot.yaml` or legacy `configuration.yaml`, its project is
selected automatically. Otherwise the
CLI uses the most recently selected project, normally the one passed to
`thot run create`; commands fail if no project context exists. Student import
and retrieval responses identify their project. A project's root
`students.csv` is imported automatically on run creation. If it has no
recognized external-ID column or a row has a blank external ID, each student's
email is used as `external_id`. The `get students csv` command writes project
details to stderr and CSV rows to stdout.

Project CSV imports use project-relative `filepath` values. A test declared as
`test: import/csv` requires `stdout` and `exit_code` columns and may include
`stderr`; it can set `override_test` to replace that test's saved process result.
Each CSV uses exactly one key column: `external_id` applies a row to one
student, while `delivery_name` applies it to every student assigned that exact
deliverable filename. Students or deliveries without a CSV row keep their
actual test result. Checks use `check: import/csv`; rubrics and evaluation
items use `calculation: import/csv`. Their CSV files use the same key columns
plus one numeric result column per check, rubric, or evaluation item. Optional
`descriptions` maps column names to descriptions. A matching existing result
is replaced for the student or delivery group matched by that row.

For sandbox projects, `thot assignments guess` prints a draft based on the
configured delivery agent and roster. Review it and fill in any missing rows
before running `thot assignments import FILE`. Import validates every selection
against the inventory and writes the project's assignments file. Use
`thot assignments get` to print that file.

Guesses use a `resources` mapping with lower-case extension keys (`file` for
extensionless names). A resource value records its display name and locator;
duplicate display names retain a stable provider locator. If a student has
multiple files of one extension, that property is an ordered list for every
student with a file of that extension, including students with one. Lists are
ordered by filename and locator. Existing named resources, group rows, and the
order of reviewed lists are preserved. Ambiguous filename-to-student matches
and duplicate names without stable provider IDs are printed for review. For
example:

```yaml
assignments:
  - student_id: s01
    resources:
      ova: {name: lab.ova, locator: file:lab.ova}
      pdf:
        - {name: appendix.pdf, locator: file:appendix.pdf}
        - {name: report.pdf, locator: gdrive:drive-file-id}
```

For daemon projects, the commands below use the daemon's delivery agent and
retain their API and database behavior.

`thot assignments guess` indexes the current project's complete delivery
inventory. Named resources consider all files; the legacy per-student
`delivery_filename` suggestion remains OVA-only. Matching compares student
names, surnames, email usernames,
external IDs, and student IDs with delivery filenames. It replaces current
assignments with its best non-ambiguous matches; one delivery may be matched to
several students. Inspect or edit the suggested mapping with
`thot assignments get`. Its response contains a row for each student, the
assigned delivery ID and filename, the number of students sharing that delivery,
and a list of unassigned deliveries. It also returns `resource_assignments`, the
named extension-based proposal saved with the project assignments, and
`guess_warnings` when a filename match is ambiguous.

`thot assignments import FILE` replaces all current assignments. The file may
be JSON or YAML and can be edited from `assignments get` output. Each entry is
resolved using `student_external_id` and `delivery_filename`; the legacy student
and delivery details are read from the database. An optional `resources`
mapping retains named file selectors, and `student_external_ids` can assign the
same resources to a group. Resource selectors are checked against the project's
indexed delivery inventory. Set
`delivery_filename: null` to leave that student unassigned while reviewing
mappings. The response includes `imported_records` and an `errors` list. Each
error identifies its input record when available, describes the problem, and
suggests a correction. Valid records are imported; invalid records are omitted
from the replacement mapping, so correct the reported rows and import again.
Students omitted from the file become unassigned and are skipped by the next
run. Deliveries omitted from all rows are also skipped. If no pairs remain, the
run completes without tests. For example:

```yaml
assignments:
  - student_external_id: student-001
    delivery_filename: student-001.ova
  - student_external_id: student-002
    delivery_filename: student-001.ova
  - student_external_id: student-003
    delivery_filename: null
```

When `assignments.yaml` or `assignments.json` is present at the project root,
run creation imports it automatically after indexing the project's students
and deliveries. If both files exist, run creation fails with an error explaining
that only one may be present. The project file's assignments replace the
current database assignments.

Guess, get, and import print YAML by default. Add `--json` to print their
responses as formatted JSON. The API endpoints are `POST /api/v1/assignments/guess`,
`GET /api/v1/assignments/get`, and `POST /api/v1/assignments/import`.
Assignment operations are scoped to the current project, and deliverable
candidates come from that project's configured delivery folder. A run executes
tests once for each distinct assigned delivery; when multiple students share a
delivery, the engine copies the same test results into each student's
expedient.
