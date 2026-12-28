# Thot

Thot is an on-demand assessment tool for professors. It acquires assigned student files, transfers verified copies into disposable Alpine KVM guests, executes instructor-defined Bash tests, and grades committed evidence. The first migrated workflow is [Bash division](examples/bash-hello-world/README.md).

One systemd user agent supervises one short-lived engine per account. The engine compiles an immutable plan before dispatch, persists attempts and raw output, and exits after recording terminal status. Reports read retained evidence without starting services or guests. Student guests have no network interface.

## Install and run

See [installation and operation](deploy/ON_DEMAND.md) for release installation, ordinary-user KVM/libvirt prerequisites, recovery and explicit cleanup. The distribution contains the CLI, engine, user unit, static guest agent, native Bash module, defaults and verified catalogs. It installs no system daemon. Lingering remains an operator choice.

Copy the reference project to a writable local filesystem, then run:

```sh
cp -a examples/bash-hello-world ~/thot-course-project
cd ~/thot-course-project
thot validate
thot run
thot status --watch
thot report
```

The first run downloads the latest official Alpine image and prepares an immutable baseline. Subsequent runs reuse the verified cache. Each student receives a fresh disposable overlay. Staged submissions and historical evidence remain until explicit `thot cleanup [RUN_ID]`; cleanup preserves reports and originals.

## Reports

Run these commands from a project directory or a directory inside it. Report
commands use the newest saved run by default. Supply its run ID to report an
earlier run. Reports read the frozen plans, student expedients, and saved
evidence directly. After `thot run checks` or `thot run retry`, they use the new results saved
in the same run.

| Command | Output |
| --- | --- |
| `thot report [RUN_ID]` or `thot report expedients [RUN_ID]` | Student matrices for tests, checks, rubrics, and final grades |
| `thot report runs` | Run history and test progress |
| `thot report deliveries [tests\|checks] [RUN_ID]` | Delivery summary or per-test or per-check matrix |
| `thot report test_stats [RUN_ID]` | Test outcomes and durations |
| `thot report checks_stats [RUN_ID]` | Check outcomes |
| `thot report rubric_stats [RUN_ID]` | Rubric score distributions |
| `thot report grades --evaluation-items --csv [RUN_ID]` | Moodle grades CSV on stdout |
| `thot report grades --students --pdf [RUN_ID]` | Individual progress PDFs and linked test artifacts |
| `thot report grades --professor --pdf [RUN_ID]` | Instructor grade and assessment matrices in a PDF |
| `thot report grades --all [RUN_ID]` | Student and instructor PDFs plus Moodle CSV |

Matrix, summary and statistics reports accept `--csv`, `--yaml`, or `--json`.
Pending grades appear as blank cells. Test markers describe the saved process
outcome. Check and rubric timing fields remain empty because the engine does
not measure those durations.

The grade bundle defaults to `grades/<run-id>/`. It contains
`professor_grades.pdf`, `moodle_grades.csv`, and the `students/` directory.
Use `--output-dir DIR` to choose another destination for the bundle or either
PDF command. Keep a student PDF's artifact directory with the PDF to preserve
its links. The same tool can be built on its own with
`cargo build -p thot-reporting`. The standalone executable accepts the arguments
that follow `thot report`.

## Build and validate

See the [tests reference](docs/reference/tests-reference.md) for packaged operations, developer guides and the approved standalone CLI contract. The new interface is pending implementation.

`rustup` installs the Rust version named in [`rust-toolchain.toml`](rust-toolchain.toml) the first time you build:

```sh
make hooks   # once per clone: check before each commit and push
make check   # formatting, lint, tests and documentation links
make build
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl -p thot-alpine-agent -p thot-test-modules
packaging/package.sh target/release target/x86_64-unknown-linux-musl/release dist
```

Static guest builds require `musl-tools`. Actual VM integration requires a configured Linux KVM host; unit tests do not establish host compatibility.

The Cargo workspace contains reusable crates under `crates/` and applications under `apps/`. See [architecture](docs/architecture.md), [configuration](docs/configuration.md), [migration plan](docs/migration-plan.md) and [tracking](docs/on-demand-architecture-migration/tracking.md). Independent historical capabilities live under [retired/](retired/README.md), outside the active dependency graph. Daemon, VirtualBox and legacy project commands are retired; legacy-only projects must be migrated to the v1 project layout.
