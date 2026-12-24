# Sprint 2 process dispatch evidence

The development package contains `thot-test-output-fixture` and its standalone operation contract for Alpine and Debian KVM. The agent binds each standalone launch to an operation from the sealed offer, a verified executable digest and a unique attempt. Project executables use the same path with their frozen bytes. SDK operations retain their original request and event stream.

The agent gives the process EOF on stdin and a nonblocking progress datagram descriptor. It drains both byte streams concurrently, applies independent caps and retains the prefixes and their digests. The wall deadline and guest connection cover the process group. Normal exit, signal, deadline and supervisor diagnostics are recorded separately. A short collection window allows the host to retrieve evidence after the process deadline.

Declared outputs are written to a bounded guest tmpfs. The agent seals the filesystem read-only, verifies the output tree and produces a digest-checked manifest. Directory outputs are transferred as deterministic uncompressed TAR archives with one artifact per declared role. The archive headers and padding count toward its declared byte limit. The current providers cap declared files and archives at 64 MiB total per attempt. Required artifacts are enforced after a successful standalone exit. The host verifies identity, offsets, sizes, EOF and digest before sending any artifacts to the run writer. The agent releases standalone evidence when the next task starts or the clone disconnects.

## Local validation

Validation started from `3606022` on Linux x86-64 with Rust 1.99.1 and the x86-64 musl target. No KVM guest or remote host was needed for Sprint 2.

| Check | Result |
| --- | --- |
| `make fmt`, `make lint`, `make test` | Passed. The two privileged agent cases also ran separately in private root mount namespaces. The real OVA guest case remains ignored. |
| Direct fixture CLI | Sizes 0 and 65,011,713 failed with exit 2. Sizes 1 and 65,011,712 produced the expected SHA-256 digests. A missing output root with a closed progress receiver returned exit 10. |
| Alpine and Debian agent simulations | Both agents ran a standalone shell executable and the Rust SDK-helper fixture from a sealed offer. The two accepted fixture sizes matched their independently generated digests. The simulated launch rejected a different operation and a repeated attempt. |
| Supervisor and artifacts | Workspace tests covered concurrent binary streams exceeding both caps, EOF on stdin, exit 7, signal termination, timeout, descendants holding pipes, missing and linked artifacts, bounded directory packaging, interrupted transfer and changed bytes. The engine accepted a complete artifact byte-for-byte and rejected incomplete or corrupt transfers. |
| Development distribution | The native host build and static musl guest build packaged successfully. Catalog verification, isolated installer validation, `thot validate` for a six-node project including the fixture and uninstall all passed. The isolated installer used a systemctl test double. |

The expected digest for one fixture byte is `6922e93e3827642ce4b883c756b31abf80036649d3614bf5fcb3adda43b8ea32`. The digest for the maximum fixture is `ee3d145ceee066d03f8c19a384eee43c2363b6ae2c02fc1e18548c78892e3da7`.

Build commands used `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0` to fit the local storage budget. The package used `cargo build --locked -p thot-cli -p thot-engine`, `cargo build --locked --target x86_64-unknown-linux-musl -p thot-alpine-agent -p thot-test-modules` and `packaging/package.sh target/debug target/x86_64-unknown-linux-musl/debug <dist>`. To repeat the privileged case, use a private mount namespace with fresh tmpfs mounts at `/work` and `/run`, set `THOT_TEST_FIXTURE` to the built fixture and `THOT_TEST_PROVIDER` to the matching provider ID, then run `native_plan::tests::standalone_agents_launch_plain_and_sdk_executables` with `--ignored --exact` in the matching agent test executable.

Directory input acquisition and cross-node artifact bindings remain pending. Real KVM qualification and end-to-end grade parity remain in later sprints.
