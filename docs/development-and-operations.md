# Development and operations

This page is for people who work on Thot. To install and use it, see the [professor guide](guides/professor.md); to maintain it on a computer, see [installation and operation](../deploy/ON_DEMAND.md).

## Build and check

You need Git, a C compiler, Python 3 and [`rustup`](https://rustup.rs), which installs the Rust version named in [`rust-toolchain.toml`](../rust-toolchain.toml).

| Command | What it does |
| --- | --- |
| `make build` | Builds everything in release mode |
| `make test` | Runs the tests |
| `make fmt` | Formats the code |
| `make lint` | Runs Clippy; any warning is an error |
| `make check-links` | Finds documentation links to files that do not exist |
| `make check` | Checks formatting, lint, tests and links, without changing files. GitHub runs the same command |
| `make hooks` | Run once in each clone: checks formatting before each commit and runs `make check` before each push |
| `cargo check --workspace` | Quick check that the code compiles |

To update Rust, change the version in `rust-toolchain.toml` and correct what `make check` reports in the same commit.

`make check` does not start virtual machines. **Also try changes that affect them on a computer with KVM**, and say in the change which system you used.

### Check the professor guide

`dev/check_walkthrough.sh` reads [the guide](guides/professor.md) and runs its commands in a temporary folder with the installed Thot:

```sh
dev/check_walkthrough.sh         # commands that need no virtual machine
dev/check_walkthrough.sh --kvm   # the complete guide
```

Run it after changing a command or the guide.

### Change the engine

The [architecture](architecture.md#2-parts) lists the modules of the engine.

**A test records its behaviour.** `recorded_behaviour_does_not_change` runs small classes with a simulated VM: every kind of operation and every kind of failure. It compares the messages sent to the VM, the saved results and the grades with [`recorded.txt`](../crates/thot-engine/src/execution/scheduler_tests/recorded.txt). If it fails, the change affects what professors see. When that is intended, write the file again and review the difference before the commit:

```sh
THOT_RECORD=1 cargo test -p thot-engine recorded_behaviour
git diff crates/thot-engine/src/execution/scheduler_tests/recorded.txt
```

**To add an operation** that is not a normal test program, write an `OperationHandler` in `execution/handlers/` and choose it in the function `handler`. Test programs need no change there.

**To add a platform**, implement `SandboxProvider` and `Guest` in its own crate, add its name and settings to `ProviderKind` and `ProviderSettings` in `thot-core`, and choose it in `providers.rs`. The scheduler does not change. [`other_provider.rs`](../crates/thot-engine/src/execution/scheduler_tests/other_provider.rs) is a small example without disks or sockets.

- Save each guest with `Ownership::commit` before creating it, so that it can be deleted after an interruption. The fields that only the platform knows go in `OwnedResource::details`, and `verify_ownership` checks them.
- Everything that is needed to start a guest from the prepared system goes in `Baseline::new`.

## Install a local build

Use this to try a version that is not published. The programs that run inside the VMs are built separately, because they must not depend on the libraries of the VM.

```sh
sudo apt install build-essential musl-tools
rustup target add x86_64-unknown-linux-musl
make build
cargo build --release --target x86_64-unknown-linux-musl -p thot-alpine-agent -p thot-test-modules
packaging/package.sh target/release target/x86_64-unknown-linux-musl/release dist
sudo bash deploy/install.sh --archive "$PWD/dist/thot-linux-x86_64-unknown-linux-gnu.tar.gz"
```

- Build on the computer where you will use it, or on one with the same or an older version of Linux. A program built on a newer system may not start.
- Do not separate the package from its `SHA256SUMS` file: the installer needs both.
- Let any run finish first, and read [before an update](../deploy/ON_DEMAND.md#update).

## Publish a version

1. Change the version in the `[workspace.package]` section of `Cargo.toml`, run `make check` and merge the change.
2. Create a tag with the same version, for example `v0.2.1`, and push it. GitHub builds the package and publishes it. It refuses a tag that does not match `Cargo.toml`.

Versions `v0.x` are published as test releases. GitHub's `latest` address leaves them out, so installing one requires `THOT_VERSION`.

## Write tests

- [Test in any language](reference/tests/develop-extern.md), for one project.
- [Internal test in Rust](reference/tests/develop-rust.md), included in Thot.
- [Arguments, output and exit codes](reference/tests-reference.md#standalone-cli-contract), which are the same for both.

## Run authorization

When a run has a risk, for example Internet access for student programs, `thot run` shows it and asks `Approve this run? [y/n]`. The answer is valid only for that run and its plan.

| Situation | Result |
| --- | --- |
| `y` or `yes` | The run starts |
| `n` or `no` | The run ends as `cancelled`, and no test runs |
| Another answer, or an empty one | Thot asks again |
| No answer before the time limit | The run ends as `failed`, with the reason `authorization timed out` |
| There is no terminal, for example in a script | Thot does not accept an answer. Use `thot authorize --approve` or `thot authorize --refuse` in the project folder |

The time limit is 300 seconds. Change it with `supervisor.authorization_timeout_seconds` in `/etc/thot/system.yaml` or `~/.config/thot/config.yaml`.

## Google Drive

Thot does not include a Google client. The [setup guide](guides/google-drive-developer.md) explains how to register one. Never commit its secret or anybody's token; the `secrets/` folder is ignored by Git.
