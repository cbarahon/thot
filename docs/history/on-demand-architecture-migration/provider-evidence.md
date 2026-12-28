# Alpine provider separation evidence

Step 5 was exercised on 2026-12-12 against `thot-ondemand.lan`. The host runs Debian 13.7, Linux `6.12.113+deb13-amd64`, libvirt 11.3.0 and QEMU 10.0.13. All provider commands and guests ran as the ordinary test account using `qemu:///session`. Operator setup installed the required tools and applied KVM group membership to the login session and user manager.

## Boundary and preparation

Shared lifecycle types and traits live in `thot-core::sandbox_contracts::provider`. The engine executable injects `thot-provider-alpine::AlpineProvider`. The provider crate depends on core contracts and third-party libraries. It receives resolved configuration, a baseline handle and one student request. Scheduling, source resolution, grading and durable run writes belong to the engine/local agent.

Preparation verifies the [Alpine 3.24.1 BIOS image pin](../../../deploy/platforms/alpine.yaml), expands its whole-disk ext4 root to 8 GiB, and uses the image's APK keys to fetch/install mirror packages. The fixed-version static APK helper comes from the Alpine main HTTPS mirror. Host downloads precede offline guestfs installation. Preparation records APK digests, helper identity, installed packages and the generated extlinux APPEND line. The guest inventory includes Bash 5.3.9-r1, BusyBox 1.37.0-r32 and linux-virt 6.18.35-r0.

The cache key used for the final qualification was `e6f6ce1bdb2e164afaa5c8d1aefe3eef8fba6358e6ed21d0253096e89764e737`. It includes image/preparation identity, disk size, provider build, agent SHA-256, native ABI, protocol and boot policy. Cache files are read-only and manifest-verified. Publication syncs files and directories before rename. Shared file locks and persistent per-guest lease records protect live or unreconciled backing files.

Qualified guest agent SHA-256 was `0e95043a0b2874423fc9606d3a251bdf85990b54721722f6e8b68d63bc9d19f6`. The static Bash SDK module SHA-256 was `50c32ef826d3fd14d6fefe34f27c932f2e272ef00f4b39cec1831f2ca975f672`.

## Actual guest checks

The [qualification harness](../../../retired/crates/thot-provider-alpine/examples/qualify.rs) used the provider interface and real KVM guests. Its ownership journal captured intent, active UUIDs, authentication, destruction and verified removal. Each student received a new linked overlay and seed. Host XML checks confirmed zero NICs. The VSOCK peer CID matched the owned domain, and authentication checked nonce, run, student, target and capabilities.

| Qualification run | Evidence |
| --- | --- |
| `run_final` | Cold baseline preparation, two authenticated UID-1001 guests, guest A's sentinel absent in guest B |
| `run_warm` | Existing baseline digest-verified and reused with two fresh isolated guests |
| `run_native` | Both guests offered, streamed and sealed the static Bash module and returned the expected native SDK observation |
| Cache corruption | Corruption rejected while leased. After release, the entry was quarantined and rebuilt under the same preparation key |
| Rejected assessment | `run_20261212_120517_642` retained excessive-weight validation failure with zero session domains and empty runtime overlays |
| Product provider preflight | `run_20261212_120720_001` passed provider preflight and retained the pending scheduler failure with zero session domains |

The guests reported UID 1001. Guest A's kernel command line contained `no-kvmapf`. Guest B passed `test ! -e sentinel`. Native SDK observations were `native-sdk\n`.

All six domains from the three final qualification runs reached their recorded removed state. Final `virsh -c qemu:///session list --all` showed zero domains, and the cache lease directory contained zero lease files. Exactly one inactive corrupted entry remained quarantined for inspection.

## Validation scope

All 86 focused core, engine and provider library tests pass. They include cache-key changes, complete digest verification, corruption under lease, static-agent enforcement, preparation deadlines and durable ownership path/state validation. Provider Clippy across all targets passes with warnings denied. Formatting and product builds pass.

Workspace `make test` remains blocked by existing libvirt module dependency errors. Workspace `make lint` encounters existing errors in other test-module targets.

The product compiles and validates before invoking provider preflight. Baseline preparation and guest creation are explicit lifecycle methods reserved for the first eligible workflow node. Step 6 supplies that scheduler. The qualification harness exercises those methods directly. This record qualifies the provider boundary. End-to-end grading and recovery qualification remain tracked under X03.
