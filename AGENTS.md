# Repository Guidelines

## Project Structure

Thot is a Rust Cargo workspace. Reusable crates live in `crates/`:

- `thot-core`: domain types, project loading and shared contracts.
- `thot-engine`: planning, execution, assessment and saved runs.
- `thot-delivery`: submission sources and matching.
- `thot-reporting`: terminal tables and PDF reports.
- `thot-provider-kvm`: code shared by the KVM platforms; `thot-provider-alpine` and `thot-provider-debian` implement each one.
- `thot-provider-local`: the platform that runs tests directly on the computer.
- `thot-test-sdk` and `thot-test-logic`: support code for tests.

Applications live in `apps/`: `thot-cli` (the `thot` command), `thot-alpine-agent` (guest agent, also built as `thot-debian-agent`) and `thot-test-modules` (internal tests). Tests are mainly colocated in source modules. Documentation, examples, deployment assets, release packaging and development tooling live in `docs/`, `examples/`, `deploy/`, `packaging/` and `dev/`. Code in `retired/` is historical and is not built. Documents in `docs/history/` are finished plans and are not updated.

## Build, Test, and Development

- `make build` builds all workspace crates in release mode.
- `make test` runs workspace tests with Cargo.
- `make fmt` formats all Rust code using `cargo fmt`.
- `make lint` runs Clippy across workspace targets and treats warnings as errors.
- `make check-links` reports documentation links to missing files.
- `dev/check_walkthrough.sh` runs the commands of the professor guide with the installed Thot; `--kvm` includes those that start virtual machines. Run it after changing a command or the guide.
- `make check` runs the formatting, lint, test and link checks without changing files. GitHub Actions runs the same command.
- `make hooks` enables the Git hooks: formatting is checked before each commit and `make check` runs before each push. Run it once in each clone.
- `rust-toolchain.toml` fixes the Rust version for every computer and for GitHub Actions. To update it, change the version there and correct anything `make check` reports in the same commit.
- For a quicker local build, use `cargo check --workspace`.

Tests that start virtual machines require a Linux host with KVM; ordinary unit tests do not establish that they work.

## Coding Style

Use Rust 2024 conventions and let `rustfmt` set layout (four-space indentation). Keep modules and functions focused, use `snake_case` for modules/functions/variables and `UpperCamelCase` for types, and add tests alongside the code they cover. Keep product crates independent of tooling in `dev/`. Run `make fmt` and `make check` before submitting changes.

## Testing Guidelines

Add unit tests for behavior changes and integration tests for public API or cross-crate behavior. Use descriptive test names that state the expected behavior; tests use Rust's built-in `#[test]` and `#[tokio::test]` attributes. Run `make test`; when changing VM execution, also validate on a configured KVM host and describe that environment in the change summary. No coverage threshold is configured in the repository.

## Commits and Pull Requests

Recent commits use short, direct subject lines, usually phrased as an action (for example, “Improve grade report readability”). Keep each commit focused. A pull request should explain the behavior change and motivation, list relevant validation commands and results, link related issues when available, and call out configuration, API, or deployment changes. Include screenshots for user-visible web or CLI presentation changes where useful.

## Configuration and Sensitive Data

Do not commit credentials, real student data, or machine-specific VM paths. Never run student programs, or project test programs, directly on the host: they belong in the virtual machine. The `local` platform is an exception that each professor chooses; try it only on a test computer that can be discarded. Keep runtime and host setup changes documented in `deploy/` or the relevant application README.
