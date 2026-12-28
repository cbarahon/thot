# Case 4 — Internet access for disposable KVM guests

**Status** — Steps 1–7 are implemented with focused local checks. Live KVM qualification remains pending because this environment lacks `/dev/kvm` and `/dev/vhost-vsock`. The professor will run complete assessment projects separately.

## Outcome and boundaries

A professor testing a deployed service adds one setting to an assessment. The same setting works with the installed Alpine and Debian profiles. This example shows the platform excerpt from `definition/assessment.yaml`.

```yaml
platforms:
  - id: web-services
    profile: alpine
    platform:
      network:
        student_tests: internet
```

Use the existing settings precedence for project-wide or profile defaults under `settings.platform.network`. No new top-level `networking` key, lab name, administrator-created bridge, privileged helper or persistent network is required. Existing KVM, VSOCK and user-session prerequisites still apply.

Use [libvirt user networking backed by QEMU SLIRP](https://libvirt.org/formatdomain.html#userspace-connection-using-slirp) on `qemu:///session`. Each outer student VM gets its own userspace network stack with DHCP and DNS. Its lifetime follows QEMU. The agent continues to use authenticated VSOCK. Do not configure inbound forwarding, modify host firewall rules, start a shared network or add a separate network cleanup job.

**Security boundary.** Internet mode permits guest-initiated connections through the host. Guest programs may reach host services, private networks and VPN destinations, and may transmit staged data or credentials. The built-in HTTP client checks public destinations, but those checks do not constrain Bash, external programs or arbitrary guest processes. Keep credential approval independent. Enforced public-only egress, another backend such as passt, inbound service publication and networking for nested OVA guests are separate work.

## Current behaviour and compatibility contract

[Architecture](../../architecture.md), [ADR 0002](../../decisions/0002-userspace-first-and-sandbox-isolation.md) and [requirements](../../requirements.md) describe networking as enabled by default. The [configuration reference](../../configuration.md#platform-settings) and [deployment guide](../../../deploy/ON_DEMAND.md) describe the narrower implementation. The planner currently checks operation IDs twice. Both providers require an active isolated network, and shared KVM code rejects forwarding. HTTP and REST also require public destinations. Preserve the isolated-network checks and add a separate userspace path.

| Effective student policy | Other settings and workflow | Resolved outer guest network | Expected result |
|---|---|---|---|
| `deny` | Any inherited lab default | `Disabled` | No NIC. Reject operations requiring a network |
| `allow` (existing default) | No network operation, even with a lab name | `Disabled` | Preserve existing offline Bash and external workflows |
| `allow` | Network operation, missing or `disconnected` default | Invalid | Explain how to select Internet or a named lab |
| `allow` | Network operation and named default | `Isolated { name }` | Verify the existing active, non-forwarding lab |
| `internet` | Host permits it, no named default | `UserNat` | Attach a userspace NIC even for Bash-only or external-only workflows |
| `internet` | Host denies it, named lab also selected, or unsupported mappings requested | Invalid | Report the conflicting field before allocating resources |

An absent default and the `disconnected` sentinel both mean no named lab. Explain inherited conflicts with source locations and show how to override the inherited default with `disconnected`. Never reinterpret a lab named `internet` as a policy. Keep unsupported mappings rejected. Retain the legacy operation trigger only for `allow` so an upgrade cannot silently connect an existing guest. Do not change `template_install`, `preparation`, host acquisition or nested adapter policy.

## Implementation sequence

Each step includes its basic acceptance tests. Keep intermediate changes buildable by migrating all constructors with the shared type, and keep the new mode unavailable for launch until approval and provider support are wired.

### 1. Extend settings and enforce host ownership

1. In `crates/thot-core/src/on_demand/settings.rs`, extend the student policy validator with `internet`. Leave the preparation policy validators unchanged. Keep `student_tests: allow` in the built-in fallbacks and `deploy/defaults.yaml`.
2. Add `allow_internet` to the root `host` key list, boolean validation and built-in host fallbacks. Default it to true so a standard installation needs no additional setup. This allows an explicit request only. An operator can set `host: {allow_internet: false}` in `/etc/thot/system.yaml`. Use the existing system-only merge and host capability check alongside sharing. Reject denied Internet requests during validation, including requests inherited from profiles.
3. Keep the existing profile files `deploy/platforms/alpine.yaml` and `deploy/platforms/debian-libvirt.yaml` neutral. Neither should opt all courses into Internet access.

**Basic tests** in the settings module should cover valid and misspelled values, invalid boolean types, omitted host policy, system denial, attempted lower-layer grants, and an assessment overriding inherited Internet access with `deny`. Confirm that `preparation: internet` is invalid.

### 2. Give the engine and providers one network representation

1. In `crates/thot-core/src/sandbox_contracts/provider.rs`, introduce a serializable, comparable `GuestNetwork` enum with `Disabled`, `UserNat` and `Isolated { name: String }`. Give it stable serialized names. Replace `ProviderConfiguration.student_network` with `guest_network`. Use the enum as the only source of the outer NIC and lab name. Remove the redundant runtime `network_default` string once all consumers use the enum. Preserve the original YAML settings and separate OVA mappings.
2. Update constructors and fixtures in `crates/thot-engine/src/providers.rs`, `crates/thot-engine/src/execution/scheduler_tests.rs`, both provider `src/cache.rs` files, `crates/thot-provider-kvm/src/guest.rs` and `crates/thot-provider-debian/tests/session.rs`. Migrate planner construction and provider matches together. Use an explicit unsupported-mode error until the userspace branch is ready.
3. In `crates/thot-provider-alpine/src/cache.rs` and `crates/thot-provider-debian/src/cache.rs`, replace old network inputs with the resolved mode and lab identity in cache fingerprints. Version the Alpine template recipe when changing its cloud-init configuration. Ensure old disabled images cannot be reused for a connected launch. Keep package installation and preparation connectivity independent of the student mode.

**Basic tests** should round-trip all variants, reject malformed variants and invalid lab names, and compare cache keys for offline, Internet and two distinct labs. Repeat identical inputs to check stable reuse. Run `cargo check --workspace --all-targets` to find missed constructors.

**Implementation record.** Step 2 added `GuestNetwork::{Disabled, UserNat, Isolated { name }}` as the serializable provider contract and replaced the former boolean plus separate network-name fields in provider configuration. Planner construction currently preserves the prior behavior by resolving eligible `allow` workflows to `Isolated` and other workflows to `Disabled`; policy resolution for `internet` belongs to step 3. Shared KVM launch now has exhaustive arguments for all three variants, while existing isolated-network verification remains limited to the isolated variant. Both provider cache identities include the resolved network. No build recipe or guest networking behavior was enabled for Internet in this step. Updated provider fixtures and tests cover serialization and cache identity. `cargo check --workspace --all-targets` passed. Live guest qualification remains pending.

### 3. Resolve the policy during planning and freeze it

1. In `crates/thot-engine/src/planning/mod.rs`, extract one helper for network requirements and one resolver implementing the table. Remove duplicate operation matching from validation and `configuration_from_value`. Include `http/request`, `http/collect`, `rest/request`, `rest/collect` and `rest/request_from_result`. Permit these in Internet mode without a lab. Preserve existing named-lab compatibility and HTTP destination checks.
2. Keep `network/nmap` and `ssh/get_host_info` on their existing isolated-lab path for this release. Reject an Internet platform containing either operation with an actionable diagnostic. This avoids widening the approved targets of lab operations. Retain SSH credential checks. Do not infer connectivity from a Bash script, an external executable or a URL.
3. Store the resolved enum on the execution `Plan` before computing its digest. Build provider configuration from this value in both fresh and resumed runs. Check consistency with frozen settings and operation requirements. Review `crates/thot-core/src/run_files.rs` and the snapshot path in `crates/thot-engine/src/sandbox_repository/on_demand.rs` for field retention. Keep networking out of evaluation rules.
4. For historical plans without the field, verify the original digest first and reconstruct only legacy disabled or isolated behaviour from frozen inputs. Reject a missing mode with an Internet request, an unknown mode or inconsistent data. Never rewrite historical snapshots. Check that offline reevaluation of unchanged older assessments still works when new defaults or fields would otherwise change comparison.

**Basic tests** in `crates/thot-engine/src/planning/tests.rs` and `planning/workflow.rs` should exercise every table row, both providers, each HTTP/REST operation, Bash-only and external-only nodes, mixed lab/Internet requirements and inherited conflicts. Assert the frozen mode, provider configuration and changed execution digest. Add a historical comparison fixture in `crates/thot-engine/src/grading/tests.rs`. No test in this step should start QEMU.

**Implementation record.** Step 3 now resolves one `GuestNetwork` from the effective policy and workflow, stores it in the serialized execution plan, and builds provider configuration from that frozen value. HTTP and REST operations may use Internet mode without a lab. Nmap and SSH remain restricted to named isolated labs. Internet conflicts with named lab defaults, host vetoes and unsupported operation combinations are rejected during planning. Plans without the new field retain their legacy disabled or isolated behavior, while a legacy Internet request is rejected. Planner tests cover policy denial, Internet on HTTP and Bash workflows, and Internet conflicts. Focused planner tests and `cargo check --workspace --all-targets` passed. Full historical digest comparison and live provider checks remain pending.

### 4. Authorize Internet access before allocation

1. Review `RiskCondition` in `crates/thot-core/src/sandbox_contracts/planning.rs`, both platform entries in `packaging/native-tests/catalogue.py` and operation risks in `packaging/native-tests/contracts/standalone-v1.json`. Preserve the existing `student-network` risk for legacy workflows. Add a distinct `student-internet` risk for `UserNat` in the planner's deduplicated risk set. Make it mandatory even for a catalog with no operation risks. Avoid duplicate generic and Internet prompts.
2. In `crates/thot-engine/src/control/engine.rs`, verify the existing approval gate covers that risk before preparing or launching guests. In `apps/thot-cli/src/jobs.rs`, display a readable explanation with the affected platform, outbound connectivity, possible host/LAN access and lack of configured inbound forwards. Preserve stable risk IDs in status and approval records. Include the resolved mode in run diagnostics without logging credentials or target URLs.
3. In `crates/thot-engine/src/recovery.rs` and the resume path in `control/engine.rs`, require the verified execution digest and matching approved risks before restoring Internet access. Never upgrade an old approval. Keep cancellation, evidence inspection and owned-resource cleanup available without a new network connection.

**Basic tests** should use a fake provider and the existing control and `crates/thot-engine/src/recovery/tests.rs` fixtures. Check one approval for multiple Internet operations, a Bash-only warning, independent credential risks, refusal and timeout with zero guest allocations, successful resume, and rejected missing or changed approval. Verify the CLI submits the original IDs after rendering the explanation.

**Implementation record.** Step 4 adds the `student-internet` risk condition and includes that risk for every frozen `UserNat` plan, including Bash-only workflows. The CLI explains outbound access and possible private-network reachability. Resume checks the saved approval against the exact frozen risks and digest before provider configuration or guest dispatch. Recovery tests cover Internet-risk mismatch and matching approval. The existing `student-network` risk remains for isolated lab workflows. Review also removed `host.allow_internet` from release defaults because host capabilities are system-owned; the built-in reference fallback and system veto remain. Focused recovery test, workspace check and diff check passed. Run-control timeout/refusal allocation tests remain a qualification item.

### 5. Implement unprivileged user networking in shared KVM code

1. In `crates/thot-provider-kvm/src/lib.rs`, centralize mode-specific preflight. Skip network checks for `Disabled`. Keep `verify_isolated_network` and XML validation exclusively for `Isolated`. For `UserNat`, check the selected QEMU binary for the user network backend and confirm the installed virt-install can render the requested interface. Use bounded, unprivileged commands and the existing session connection. Report missing user networking support with the failing tool and remedy. Never fall back to a host bridge, default libvirt network or disconnected VM.
2. In `crates/thot-provider-alpine/src/lib.rs` and `crates/thot-provider-debian/src/lib.rs`, call the shared check. Move Alpine's lab-name validation into the isolated branch. Preserve restrictions on firmware, sharing, scripts and mappings. Keep the launch-time lab recheck in `crates/thot-provider-kvm/src/guest.rs`.
3. Extract a pure argument builder in `guest.rs`. Emit exactly one `--network` argument pair per VM.

| Mode | Value passed to virt-install |
|---|---|
| `Disabled` | `none` |
| `UserNat` | `user,model=virtio` |
| `Isolated { name }` | `network=<validated name>` |

4. Confirm the generated Internet domain XML contains one `interface type='user'` with a virtio model and no bridge, named network source or port forwarding. Keep the existing domain UUID and ownership journal. Use existing guest destruction on failure, cancellation and recovery. No `virsh net-define`, `net-start`, `net-destroy` or global network changes belong in this path.

**Basic tests** in the shared provider should check exact arguments, mocked backend availability and errors, no named-network lookup for Internet, and retained rejection of inactive or forwarding labs. Inspect generated XML with a fixture. Simulate a failed start and check that cleanup touches only owned resources.

**Implementation record.** Shared KVM preflight now dispatches by `GuestNetwork`: disabled mode needs no network resource, isolated mode retains active-network and no-forwarding validation, and userspace mode verifies QEMU's `user` backend and that `virt-install` is available. Both Alpine and Debian call the shared verifier, and launch argument generation is centralized and tested for all three variants. Workspace check and argument tests pass. Runtime QEMU/libvirt qualification remains pending.

### 6. Configure DHCP and wait for the guest

1. In `crates/thot-provider-alpine/src/cache.rs`, address the persistent `network: {config: disabled}` written to `90-thot.cfg`. Preserve NoCloud selection. Make the connected template accept network configuration and retain disabled networking for offline guests. Check `crates/thot-provider-debian/src/prepare.rs` for cloud-init cleanup and service ordering. Preserve its bounded startup and offline preparation scripts.
2. In `crates/thot-provider-kvm/src/guest.rs`, generate a NoCloud network configuration for the single Internet NIC using the supported renderer on each image. Match the actual interface reliably, for example by assigning the same generated MAC in the seed and domain. Request DHCP, route and DNS. Pass network data through `cloud-localds --network-config` and preserve existing lab behaviour. If adding a seed input file, update the exact cleanup filename allowlist and ownership tests in this file. Keep disabled guests NIC-free.
3. Use the existing authenticated agent startup path in `apps/thot-alpine-agent/src/main.rs` and shared guest startup code. Before dispatching Internet tests, verify a non-loopback lease, default route and configured resolver within the guest boot deadline. Respect cancellation. If a readiness exchange is needed, update both peers and `crates/thot-core/src/sandbox_protocol.rs` together. Keep VSOCK available for diagnostics. Never depend on a particular public website to declare the VM ready.
4. Report missing guest network configuration as an infrastructure failure with a bounded diagnostic. Preserve the existing observation and error semantics for the assessed service's DNS, TLS and HTTP results. Retain public-address checks, DNS pinning, redirect rules and port restrictions in `apps/thot-test-modules/src/http.rs`.

**Basic tests** should inspect both seed variants, verify matching NIC identity, exercise delayed DHCP, missing route, missing resolver, timeout and cancellation with fixtures, and ensure offline startup skips Internet readiness. Run existing HTTP/REST transport tests with injected responses. Check that removing an owned seed input cannot delete unrelated files.

**Implementation record.** Step 6 enables cloud-init network discovery in the Alpine baseline while preserving explicit network disablement in offline clones. Internet guests receive a NoCloud v2 DHCP configuration matched to a deterministic MAC also supplied to the virtio user NIC. The authenticated agent handshake reports network readiness after bounded polling for a default route and resolver; the provider rejects Internet guests that are not ready. The handshake protocol version and Alpine preparation cache revision were advanced. Workspace check, provider argument test and sandbox protocol tests passed. Live DHCP/DNS/HTTPS and cancellation qualification could not run because KVM and VSOCK devices and QEMU/libvirt host tools are unavailable here.

### 7. Align the documentation and examples

- Update [architecture](../../architecture.md), [requirements](../../requirements.md) and the [decision index](../../decisions/README.md). Record a follow-up to ADR 0002 explaining explicit Internet opt-in, compatibility, the trust boundary and process-owned cleanup.
- Update [configuration](../../configuration.md), [project creation](../../guides/creating_project.md), [professor guide](../../guides/professor.md) and [deployment](../../../deploy/ON_DEMAND.md). Include the one-setting example, host veto, lab conflict remedy, per-run authorization, prerequisites and troubleshooting. Remove the implication that Internet users need an isolated libvirt network.
- Update [HTTP](../../reference/tests/http-request.md), [REST](../../reference/tests/rest-request.md) and [test reference](../../reference/tests-reference.md). Distinguish NIC availability from client destination restrictions and lab-only operations.
- In `examples/roombook/definition/assessment.yaml` and `examples/handtime/definition/assessment.yaml`, replace the isolated lab selection with `student_tests: internet` for the deployed-service examples. Remove stale inherited lab defaults where applicable. Keep synthetic fixtures, offline Bash and OVA examples safe. A loopback fixture remains unsuitable for the production HTTP client.
- Link the plan and record actual checks in [migration tracking](tracking.md). Keep full-project qualification pending until the professor reports results.

**Basic tests** should parse and compile the example definitions with fixture catalogs, inspect the resolved mode and warnings, and check documentation links. Do not execute example workflows or send requests to student services.

**Implementation record.** Step 7 updates the architecture, requirements, configuration reference, professor guide, on-demand deployment guide, HTTP/REST references, and RoomBook and HandTime assessments. The deployed-service examples now explicitly request `student_tests: internet`. Documentation review found no remaining claim that outer-guest Internet is enabled by default. `git diff --check` passed. Full example compilation and complete project workflows remain pending pending step 3's final fixtures and professor qualification.

## Verification and handoff

Run focused tests during development from the repository root. These commands exercise the relevant packages without intentionally launching complete projects.

```sh
cargo test -p thot-core --lib
cargo test -p thot-engine --lib
cargo test -p thot-provider-kvm -p thot-provider-alpine -p thot-provider-debian --lib
cargo test -p thot-test-modules
cargo test -p thot-cli
```

Before submitting Rust changes, run `make fmt`, `make lint`, `make test` and `git diff --check`. Keep live network and KVM checks opt-in. Ordinary unit tests must work without Internet access or a hypervisor.

### Small live checks on a configured KVM host

Extend `crates/thot-provider-debian/tests/session.rs` and add `crates/thot-provider-alpine/tests/session.rs` using the existing ownership harness. Add ignored tests named `internet_guest_smoke` and `offline_guest_smoke` in each package. Document required image, agent and endpoint inputs beside the tests. Use an operator-supplied public HTTPS endpoint with a known response, no credentials and no writes. Run only these fixtures on a prepared host.

```sh
cargo test -p thot-provider-alpine --test session guest_smoke -- --ignored --test-threads=1
cargo test -p thot-provider-debian --test session guest_smoke -- --ignored --test-threads=1
```

1. Record OS, QEMU, libvirt and virt-install versions, provider image identity and initial session domain/network lists. Run as the ordinary user.
2. Boot one Internet guest per provider. Check domain XML, VSOCK, DHCP, route, DNS, a verified HTTPS GET and the expected response. Repeat with a warm template. Do not use ping as the acceptance criterion.
3. Boot an offline guest after an Internet guest. Confirm no NIC, no external route and successful VSOCK communication. Check the reverse order for stale cached configuration.
4. Cancel a connected guest and repeat normal destruction. Verify no owned domain, QEMU process or temporary seed remains and the libvirt network inventory is unchanged. If capacity permits, overlap two guests and confirm that stopping one leaves the other's connection usable.
5. Record pass, failure or skipped with the reason for each provider and mode. Distinguish fixture results from full project qualification. Leave RoomBook, HandTime and complete course runs to the professor.

**Completion criterion.** Both providers support the same explicit setting, existing projects gain no implicit Internet access, the host veto and run approval are enforced, and teardown leaves no network resources behind. Report any unverified live behaviour separately from passing local checks.
