# Thot

Thot helps professors to grade practical work. It takes the files that students submit, runs the tests that the professor has defined inside disposable virtual machines, and calculates grades from the saved results.

- **Student programs run in a virtual machine**, not on your computer. Each student gets a new one, which is deleted afterwards. Tests that only read files can run without one.
- **Results are ordinary files** in the project folder: text, YAML and PDF. There is no database.
- **Nothing keeps running.** Thot starts when you use it and stops when the assessment ends.
- **A technical problem never becomes a zero.** The result stays pending until you repeat the test.

**To start,** follow the [professor guide](docs/guides/professor.md). It installs Thot, runs an example with five invented students and explains the results.

## What works now

The current version is `0.3.2`, a test version on the way to `v1.0.0`.

| Feature | Situation |
| --- | --- |
| Bash scripts and your own test programs on Alpine Linux (`kvm-alpine`) | Works; tested on a real computer |
| Tests of submitted virtual machines, in OVA format, on Debian (`kvm-debian`) | Works; tested with few real submissions |
| Tests directly on the computer (`local`), such as reading PDF files. Not for running student programs | Works; tested on a real computer. The administrator has to [allow it](docs/configuration.md#local-platform) |
| HTTP and REST tests | Work with simulated services; not yet tested with real ones |
| Submissions in local folders | Works |
| Submissions in Google Drive | Works, but needs [your own Google client](docs/guides/google-drive-developer.md). Expired access and interrupted downloads are not yet tested |
| Reports in the terminal, CSV, YAML, JSON and PDF, and grades for Moodle | Work |

**Planned for `v1.0.0`:** containers (`container`), virtual machines prepared by the professor (`kvm-custom`), VirtualBox tests, a web interface and signed releases. None of them can be used yet. The [sprint plan](docs/v1.0.0-sprint-plan.md) has the details.

## A short example

After [installing Thot](docs/guides/professor.md), copy an example to a folder of your own and run it:

```sh
cp -r examples/bash-hello-world ~/bash-division
cd ~/bash-division
thot validate
thot run
thot status --watch
thot report
```

The first run downloads the Alpine image and prepares it. Later runs reuse it.

## Reports

Run these commands inside a project. Without a run ID they use the newest run. They only read saved files, so they work at any time.

| Command | Result |
| --- | --- |
| `thot report [RUN_ID]` | Tests, checks, rubrics and grades of each student |
| `thot report runs` | List of runs and their progress |
| `thot report deliveries [tests\|checks] [RUN_ID]` | Summary for each submission |
| `thot report test_stats [RUN_ID]` | Results and duration of each test |
| `thot report checks_stats [RUN_ID]` | Results of each check |
| `thot report rubric_stats [RUN_ID]` | Distribution of rubric points |
| `thot report grades --evaluation-items --csv [RUN_ID]` | Grades in CSV for Moodle, on the screen |
| `thot report grades --students --pdf [RUN_ID]` | One PDF per student, with links to the test files |
| `thot report grades --professor --pdf [RUN_ID]` | One PDF for the professor with all grades |
| `thot report grades --all [RUN_ID]` | The three previous results together |

- The tables accept `--csv`, `--yaml` or `--json`.
- A pending grade is an empty cell.
- Files are saved in `grades/<run ID>/`. Choose another folder with `--output-dir DIR`. Keep the PDF of a student together with its folder of files, or its links stop working.

## Development

`rustup` installs the Rust version named in [`rust-toolchain.toml`](rust-toolchain.toml) the first time you build:

```sh
make hooks   # once per clone: check before each commit and push
make check   # formatting, lint, tests and documentation links
make build
```

`make check` does not start virtual machines. Changes that affect them must also be tried on a computer with KVM. See [development and operations](docs/development-and-operations.md) to build and install your own package.

| Folder | Content |
| --- | --- |
| `crates/` | Libraries: project model, engine, deliveries, reports and platforms |
| `apps/` | Programs: `thot`, the agent that runs inside the virtual machines, and the internal tests |
| `docs/` | [Documentation](docs/README.md) |
| `examples/` | Example projects with invented students |
| `deploy/`, `packaging/`, `dev/` | Installer, release package and development tools |
| `retired/` | Old code, kept for reference and not built |
