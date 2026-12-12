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

The first run downloads the pinned Alpine image and prepares an immutable baseline. Subsequent runs reuse the verified cache. Each student receives a fresh disposable overlay. Staged submissions and historical evidence remain until explicit `thot cleanup [RUN_ID]`; cleanup preserves reports and originals.

## Build and validate

Use a current stable Rust toolchain:

```sh
make fmt
make lint
make test
make build
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl -p thot-alpine-agent -p thot-test-modules
packaging/package.sh target/release target/x86_64-unknown-linux-musl/release dist
```

Static guest builds require `musl-tools`. Actual VM integration requires a configured Linux KVM host; unit tests do not establish host compatibility.

The Cargo workspace contains reusable crates under `crates/` and applications under `apps/`. See [architecture](docs/architecture.md), [configuration](docs/configuration.md), [migration plan](docs/on-demand-architecture-migration/migration-plan.md) and [tracking](docs/on-demand-architecture-migration/tracking.md). Independent historical capabilities live under [retired/](retired/README.md), outside the active dependency graph. Daemon, VirtualBox and legacy project commands are retired; legacy-only projects must be migrated to the v1 project layout.
