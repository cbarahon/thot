# Multiboot use case: libguestfs platform limitation analysis

**Status:** KVM-Debian selected. Sprint 1–4 implementation is complete; full multiboot runtime qualification remains pending.

## Provider decisions

- Add `kvm-debian` and keep `kvm-alpine` functional. The professor selects one platform per project in `sandbox_platforms[].kind`, with a matching provider profile when needed. Preserve the same operation names, parameters, prerequisites, result bindings and rubric across both providers. Distribution-specific packages and preparation scripts can differ.
- Defer static compatibility validation between the selected provider and required tests. Configuration validation still checks provider names, profile structure and test syntax. An unavailable tool or capability, such as a missing libguestfs stack on Alpine, produces an infrastructure error when the affected operation runs. Setup failures report a run-level infrastructure error. Neither case counts against the student.
- Match the current Alpine contracts, protocols and functionality in Debian. Record any gap with the affected contract, observed behavior, reproducer and possible remedies. A gap that requires changing shared behavior or reducing parity needs a separate decision.
- Migrate the full multiboot project currently in `examples/ova-screening-kvm-alpine` to Debian. Retain the separate Alpine smoke example and keep existing Alpine projects usable.


## Executive summary

The multiboot screening project currently selects `kvm-alpine` for every
operation. Its disk operations run as native test modules inside the prepared
Alpine project VM. They invoke `virt-filesystems`, `virt-inspector`, and
`guestfish`; the preparation script also smoke-tests those commands and the
libguestfs appliance.

The failed preparation was not a transient guest boot problem. The project
asked APK to install virtual command capabilities (`cmd:guestfish`,
`cmd:virt-filesystems`, and `cmd:virt-inspector`) that are not provided by the
enabled repositories. Alpine's current `guestfs-tools` package is listed in
`edge/testing`. Its published x86_64 file list includes `guestfish` but not
`virt-filesystems` or `virt-inspector`. Enabling that package therefore would
not satisfy the workflow, and `edge/testing` is not a suitable default source
for a stable Alpine baseline.

Debian 13 (trixie) stable provides a materially better package fit: its
`guestfish` and `guestfs-tools` packages together provide the three commands, and its `libguestfs-tools`
package provides appliance tooling. This establishes package availability,
not successful operation in a nested-KVM Debian guest; that still needs a
qualification run with the actual disk formats, filesystem drivers, appliance,
and test account.

The alternatives are:

1. Keep `kvm-alpine` and maintain an Alpine-compatible package source/build for
   the missing tools and appliance.
2. Keep VM lifecycle work in `kvm-alpine`, but execute read-only OVA/disk
   inspection on the professor host and pass verified artifacts across the
   boundary.
3. Implement `kvm-debian`, with the same provider contract and project-facing
   behavior as `kvm-alpine`, and run the complete workflow in Debian.
4. Run only the disk module inside a packaged Debian userspace within the Alpine VM.

## Decision: native tests use APIs before command-line tools

Native tests should use Thot's Rust implementation and library APIs instead of
launching command-line tools and interpreting their output whenever that is
practical. Keep a command-line dependency only when using the library API
would add unnecessary complexity—for example, when the CLI is the only
reasonable interface for a provider operation and wrapping/reimplementing it
would create substantial code or maintenance cost. Record the reason for such
an exception in the operation's implementation or design notes.

For disk inspection, this means evaluating direct calls to libguestfs APIs for
partition/filesystem inventory, OS/root discovery, and bounded file reads
before extending or adding parsers for `virt-filesystems`, `virt-inspector`,
`guestfish`, `virt-cat`, `virt-ls`, or `virt-df` output. The APIs expose
structured operations and avoid CLI output format coupling. The migration
should preserve the current observable result schemas and qualification
fixtures, and should cover every executable use in the native-test crate—not
only the three names that failed during preparation.

This is an implementation-style decision, **not** a decision to remove
libguestfs. Calling its C API from Rust still requires the native libguestfs
library, its appliance/runtime dependencies, compatible filesystem support,
and a suitable execution backend. Rust FFI bindings or a crate also need an
explicit support/maintenance assessment. Consequently, API-first design may
reduce the CLI executable dependency while leaving the Alpine package and
appliance feasibility question unresolved. The CLI remains justified where an
API route would be materially more complex without a meaningful reliability,
maintenance, or portability gain.

## Provider assessment

KVM-Debian preserves the single-provider execution model and uses stable distribution packages for the inspection tools. The alternatives below record the tradeoffs considered. Debian package availability is established. Guest runtime qualification is an implementation milestone.

## What the project needs

### Operations and commands

The migrated example, [`ova-screening-kvm-debian`](../../examples/ova-screening-kvm-debian/configuration.thot.yaml),
has one sandbox platform and orders these operations before/around VM boot:

| Operation / setup | Current command use | Why it is present |
| --- | --- | --- |
| `ova/inspect_disks` | `virt-filesystems`, `virt-inspector`, `guestfish` | Enumerates disk objects and partitions, discovers root candidates, and reads partition-table/EFI evidence. |
| `libguestfs/linux_rootfs_info` with a partition selector | `guestfish` | Maps an explicitly selected Linux partition to its root OS/filesystem evidence. |
| `libguestfs/windows_system_info` | `guestfish` and Windows registry support | Inspects the selected Windows partition and selected system/recovery evidence. |
| `extern/preparation/prepare-disk-inspection.sh` | Same tools, plus OCR and image-conversion tools | Exercises the expected VDI path, guestfs appliance and OCR language data before student tests. |
| `libvirt/import_ova` | `qemu-img`, libvirt; currently extracts the OVA itself | Converts the OVA disk members into qcow2 and defines an isolated nested guest. |

All three executables are runtime dependencies of OVA inventory, not merely smoke-test dependencies.
Removing the preparation script's `apk add` command alone would not make the
project work: the disk operations would still fail when they run. Replacing
`virt-filesystems` and `virt-inspector` with guestfish API operations is a
possible implementation alternative, but it would be a code change and still
requires a qualified guestfs runtime/appliance. See the [multiboot plan](20261206_complete_multiboot_usecase.md)
and the implementations in [`disk.rs`](../../apps/thot-test-modules/src/disk.rs),
[`inventory.rs`](../../apps/thot-test-modules/src/inventory.rs), and
[`libvirt.rs`](../../apps/thot-test-modules/src/libvirt.rs).

### Where the operations run today

The `kvm-alpine` provider prepares a project-specific Alpine baseline, clones a
disposable student environment, stages selected inputs, and runs its tasks
through the Alpine agent. The native disk module checks that its disk path is a
regular file within guest-local staging paths (`/work` or
`/run/thot/inputs`). It then launches the host commands *of that sandbox VM*.
The professor's host having `guestfish` installed does not make that binary
available inside the Alpine VM.

`thot-alpine-poc` already supports opt-in, unit-scoped virtiofs input/output
exchanges. Input exports are copied from immutable input leases, verified, and
attached read-only. This is a useful transport primitive, but it does not
currently move a task to the professor host or share an imported qcow2 disk
between host and VM. Virtiofs is a host runtime setting. The shipped defaults disable it. Also, the runtime's current path-selection logic treats
`libguestfs/*` differently from other operations when virtiofs is enabled;
that path must be reworked deliberately for any proposed shared-disk workflow.

### Current boundaries that affect a mixed design

* The proposed provider interface accepts one `SandboxPlatformRequest` and a list of
  tasks for that platform. `ProviderRunRequest::validate` requires every task
  to have that same `platform_id`.
* Test prerequisites and `from_result` bindings are defined among earlier
  tests in the same platform/student run. The parser explicitly rejects
  cross-platform prerequisites. A local inventory result therefore cannot
  currently feed a `kvm-alpine` test binding through project YAML.
* The delivery layer already creates immutable, content-addressed input
  leases, and the per-run acquisition cache is a good starting point for
  downloading a selected delivery once. The existing provider protocol does
  not yet define a host-side task runner or a portable reference to a prepared
  disk artifact.
* `libvirt/import_ova` currently opens and extracts the OVA again, converts
  each member into `disk-N.qcow2` under its owned guest-local directory, and
  defines a VM using those qcow2 files. It does not publish an immutable
  qcow2 artifact to the host or retain a shared artifact lease.

There is an important implementation caveat: `ProviderKind` already names
`KvmDebian` and `Host`, and `thot-runner` defines a `SandboxProvider` trait,
but there are no provider implementations registered against that trait in
the workspace. The current daemon/local native-run path calls
`thot-kvm-alpine::run_with_id` directly. Therefore the trait is a design
contract to build on, not a finished interchangeable-provider dispatcher.
Mixed execution and KVM-Debian both require wiring the provider abstraction
into project loading, task dispatch, run persistence, and cleanup. The
`kvm-alpine` implementation must also be adapted to that dispatcher before
projects can switch transparently between provider kinds.

The local CLI validator currently requires exactly one platform ([project validator](../../crates/thot-core/src/sandbox_project.rs)). Consequently, adding two `sandbox_platforms`
entries to YAML alone is not enough to create a mixed local/VM workflow.

## Alternative 1: retain KVM-Alpine and provide the tools there

### How it would work

Keep the current project shape and provision the required commands, runtime
libraries, appliance, and data into the prepared Alpine baseline. Move ordinary
package declarations into `sandbox_platforms[].preparation.packages`; leave the
external preparation script to check versions/capabilities and run smoke
fixtures. The package source must be pinned and compatible with the exact
Alpine release/architecture used by the template.

There are two ways to obtain the missing executables:

1. **Build/package the missing tooling for the selected Alpine release.** Audit
   Alpine's `aports` recipes and the upstream libguestfs/guestfs-tools build.
   Produce maintained APKs for `virt-filesystems` and `virt-inspector` (and
   `guestfish` if the intended `guestfs-tools` package cannot be used from a
   compatible repository). Publish them in a signed, versioned project or
   organization repository. Pin package versions and hashes. Build the
   appliance and required filesystem/registry drivers from compatible Alpine
   packages as part of the same qualification process.
2. **Replace executable dependencies in Thot.** Reimplement the needed
   inventory and OS-discovery calls using supported guestfish commands or a
   native libguestfs API binding, then build/package that implementation for
   the Alpine agent environment. API calls are the preferred direction for
   native tests under the decision above; invoking guestfish as a subprocess
   would retain CLI coupling and is mainly a possible intermediate step. This
   reduces reliance on separately packaged command-line scripts, but still
   depends on compatible libguestfs libraries, appliance construction, and
   format/filesystem drivers.

The package index currently shows `guestfs-tools` in `edge/testing`; it
contains `guestfish` but not the two missing commands. Alpine's aports guidance
describes community packages as packages that have completed testing in the
testing repository. The `testing` package found here is edge-only, so enabling
it on a stable release is not a safe drop-in fix: package/library versions can
be tied to edge. See [Alpine aports repository guidance](https://github.com/alpinelinux/aports/blob/master/README.md),
[Alpine `guestfs-tools` package](https://pkgs.alpinelinux.org/package/edge/testing/x86_64/guestfs-tools),
and its [x86_64 file list](https://pkgs.alpinelinux.org/contents?arch=x86_64&branch=edge&name=guestfs-tools&repo=testing).

### Advantages

* No new provider kind and no cross-platform task scheduler.
* Existing task ordering, `requires`, `from_result`, run records, and native
  module delivery remain in one sandbox environment.
* Disk-inspection code continues to run away from the professor's host.
* The project keeps its Alpine-specific nested-KVM setup and existing
  virtiofs/input lifecycle.

### Costs, risks, and limitations

* The required pair of utilities is not currently present in the official
  Alpine package contents we checked. Building them is a distribution-porting
  effort, not a YAML change.
* libguestfs is more than three executables: its helper appliance, kernel,
  filesystem drivers (including NTFS/Btrfs as required), registry support, and
  QEMU behavior must all work in the chosen Alpine image and inside nested KVM.
  A successful package install is not qualification.
* A custom APK repository becomes production infrastructure: signing,
  reproducible/pinned builds, updates, security fixes, supported Alpine
  releases/architectures, and compatibility CI are required.
* Edge/testing packages or an unpinned edge upgrade can undermine the stable,
  repeatable project baseline. Avoid silently pulling edge libraries into a
  stable Alpine VM.
* Building full libguestfs and the appliance on Alpine may prove infeasible or
  expensive due to upstream portability, dependency, and appliance-build
  differences. This needs a small feasibility spike before choosing it.

**Complexity:** high initial effort and high ongoing maintenance. **Fit:**
excellent to the current single-provider architecture; weak fit to stable
Alpine's currently published package set.

## Alternative 2: local read-only inspection plus KVM-Alpine VM operations

### Intended split

Run the OVA inventory and targeted, read-only partition inspections on the
professor host, where `libguestfs-tools` is installed and qualified. Keep
`libvirt/import_ova`, VM start/stop/boot capture, and other nested-KVM actions
inside `kvm-alpine`. The inventory and targeted results remain evidence in the
same student run and drive the same rubric.

This appears attractive because inventory and targeted inspections are
read-only and Debian-family hosts package all required tools. But
**read-only does not mean safe to run on the professor host**: the tools parse
student-supplied archives and disk images. The host execution path should run
under an unprivileged, resource-limited account/process and preserve
libguestfs/QEMU isolation. It should not run as root merely because the files
are opened read-only.

### Avoiding duplicate downloads and extra OVA extraction

The parent runner should own delivery acquisition, not either platform. For
each selected delivery it should:

1. Resolve the assignment once and acquire one immutable content-addressed
   `InputLease`, validating its size and digest.
2. Give the local inspector a read-only lease reference. Extraction should be
   into a run-owned workspace keyed by `(run_id, student_unit_id, OVA SHA-256)`
   and retained long enough for later stages. Inventory and targeted probes
   should reuse the verified extraction rather than each unpacking the OVA.
3. Give the KVM-Alpine provider the same verified source through an explicit
   artifact reference, not a professor-host absolute path. It can be staged
   once through the existing input exchange or made visible through a scoped
   read-only virtiofs export. The provider verifies the digest before use.

At present, input leases are immutable and virtiofs already supports verified,
read-only input exports. However, the current OVA-backed disk operations each
open/extract their own OVA copy, and provider runs are not coordinated as a
mixed local+VM pipeline. Reuse requires a lifecycle-managed extraction
artifact and a portable reference/manifest (digest, disk ID, member path,
format, virtual size, owner/run, and read-only state).

### Sharing a converted qcow2 with both sides

The local analysis results need to describe exactly the disk the libvirt
operation boots. Otherwise, separate conversions can differ or the wrong disk
can be selected. A robust handoff would be:

* One importer/normalizer validates the OVA and creates a per-disk qcow2 base
  once, with a manifest binding its digest to the OVA SHA-256, OVF disk ID,
  source member, and format.
* Store the qcow2 base in a host-owned, run-scoped artifact directory that is
  accessible to the host inspector and the Alpine VM's virtiofs server. Export
  the base read-only into the Alpine VM. Do not send an arbitrary host path in
  project parameters.
* Run host inspection against the immutable base. When the Alpine VM imports
  it, create a writable overlay owned by the disposable libvirt operation and
  keep the base immutable. Destroy only the overlay/domain at cleanup; release
  the shared base when every task/artifact reference is finished.
* Ensure the host inspector has completed before a guest QEMU process uses the
  same backing file. Even read-only inspection should not race a writer.

This changes current `libvirt/import_ova`: it presently extracts/converts
again, places writable qcow2 files under its private VM root, and owns their
deletion. It must accept a verified disk-artifact reference, define its VM
against an overlay, validate the artifact owner/digest, and preserve the base
lease across task cleanup. A shared virtiofs folder by itself is insufficient:
path visibility, artifact ownership, cross-provider ordering, cleanup, and
single-writer rules also need contracts.

### Advantages

* Uses host-maintained `libguestfs-tools` and avoids adding the missing tools
  to Alpine.
* Keeps nested KVM and libvirt actions in the existing Alpine environment.
* Host inspection can run before any student VM is imported or booted.
* A single validated qcow2 base can prevent redundant OVA extraction/conversion
  and ensure inspection and boot refer to the same disk bytes.

### Costs, risks, and limitations

* The current project model is not a multi-platform task graph: cross-platform
  requirements/bindings are rejected, and the provider request is scoped to
  one platform. A coordinator and typed artifact/result handoff are needed.
* Host-side parsing expands the host attack surface. Read-only access protects
  the input from modification, not the host from parser/QEMU vulnerabilities,
  resource exhaustion, or maliciously large/compressed images.
* The host's libguestfs appliance/drivers need their own deterministic
  preflight. Professor hosts will vary; a container can improve repeatability
  but has to expose the needed QEMU/KVM capability and safe storage.
* Virtiofs is currently a provider-managed exchange for inputs/outputs, not a
  general shared artifact filesystem. It requires explicit policy and careful
  mount/path handling. Sharing writable qcow2 files concurrently is unsafe;
  use immutable bases plus disposable overlays. QEMU file locking, qcow2
  backing-file access, and performance through a virtiofs mount must be
  qualified before relying on this layout; do not assume that host paths and
  libvirt/QEMU locks behave exactly as they do on local block storage.
* The import and cleanup lifecycle becomes cross-provider. Cancellation,
  interrupted-run recovery, disk quotas, permissions, stale lease cleanup, and
  evidence retention must account for both sides.
* Inventory findings must be serialized as trusted, bounded observations, then
  bound into Alpine tasks across platforms. Current `from_result` and
  `requires` support is same-platform only.

**Complexity:** high, primarily in orchestration and artifact lifecycle.
**Fit:** potentially good where professor hosts are standardized Debian/KVM
machines; poor fit to current single-provider contracts without deliberate
expansion.

## Alternative 3: implement a KVM-Debian provider

### Package availability and qualification boundary

Debian 13 trixie stable ships the shell in `guestfish` and both virt utilities in `guestfs-tools`. The `amd64`
package is published in stable; the related `libguestfs-tools` package supplies
`libguestfs-make-fixed-appliance`. This answers the package-availability
question affirmatively. References: [Debian trixie package details](https://packages.debian.org/trixie/amd64/guestfs-tools),
[Debian trixie file list](https://packages.debian.org/en/trixie/amd64/guestfs-tools/filelist),
and [Debian `libguestfs-tools`](https://packages.debian.org/trixie/amd64/libguestfs-tools).

The expected package set starts with `guestfs-tools` and `libguestfs-tools`,
plus the project's QEMU/libvirt/OVMF/virtiofs and OCR packages as needed. The
base image must have working apt sources and enough writable disk for packages,
the generated/cached libguestfs appliance, OVA extraction, and temporary
qcow2s. Qualification must verify `libguestfs-test-tool`, appliance startup,
VDI/QCOW2 support, ext4/Btrfs/NTFS, hivex/registry reads, OCR data, and nested
KVM under the actual unprivileged test account. Package metadata alone does
not prove these work together.

### Provider shape and interchangeability

Add a `kvm-debian` implementation targeting the existing `SandboxProvider`
contract rather than changing test semantics. The shared provider duties are
preflight, baseline preparation, isolated per-student environment creation,
input staging, sequential task execution, observations, cancellation/status,
cleanup, and reconciliation. `ProviderKind::KvmDebian` already exists in the
shared contract enum, which is a useful starting point, but it does not mean a
Debian provider is implemented today.

Keep author-facing operation names and parameter/result schemas unchanged.
Represent distribution-specific work in provider internals: Debian cloud image
selection and digest, apt preparation, systemd/network setup, package names,
kernel arguments, virtiofs mounting, guest-agent installation, and baseline
manifest. Make the project choose `kind: kvm-debian` while retaining the same
limits/network/preparation/task contracts. A project should be able to switch
between `kvm-alpine` and `kvm-debian` by changing provider/image settings, then
pass the same configuration validation and produce equivalent observations.

The provider trait and `ProviderKind::KvmDebian` enum value exist, but no
provider is currently registered to implement that trait; the active
`kvm-alpine` run path is direct. Thus this alternative includes a provider
dispatch/wiring step and adapting `kvm-alpine` to the same interface if
interchangeability is a requirement. The implementation must not copy
Alpine-only assumptions without review. The
current KVM-Alpine provider contains an Alpine-specific `no-kvmapf` boot policy,
APK package installation, OpenRC/libvirt setup, and Alpine baseline lifecycle.
Debian equivalents need explicit service, kernel, user/group, permission,
virtiofs, guest-agent, and cleanup handling. Reuse the provider contracts and
common domain/input/evidence logic; do not make test modules fork per distro.

### Advantages

* All required CLI utilities are available from Debian stable's maintained
  package set; no custom libguestfs tools repository is needed.
* All tasks stay within one provider/student run. Existing sequential
  prerequisites, `from_result` bindings, event/evidence order, and input
  staging can continue to work without cross-platform task routing.
* The professor host does not need to parse student images for these tests.
* The provider contract can make Alpine and Debian selectable/interchangeable
  while preserving one project operation catalogue.
* Debian's package set includes the appliance tooling, making it a plausible
  target for a fully qualified guest-local libguestfs stack.

### Costs, risks, and limitations

* A second provider is a significant feature: image pinning, bootstrap,
  baseline ownership, package prep, agent boot protocol, virtiofs, nested KVM,
  cleanup/recovery, resource controls, and qualification need implementation.
* Debian guest package/appliance footprint and first-use time will be larger
  than the current minimal Alpine baseline. Cache/persist a compatible
  appliance or account for construction time and disk capacity.
* Guestfish/libguestfs launches a helper appliance; nested virtualization and
  access to `/dev/kvm` must be demonstrated in the Debian guest, not inferred
  from the host or package availability.
* Debian and Alpine may report different diagnostics or package-derived
  behavior. Keep the module contract stable and qualify identical fixtures on
  both providers before claiming interchangeability.
* Agent artifacts must be compatible with Debian's userspace/kernel and
  required virtiofs mount utilities. Confirm the current static agent and
  native module targets work there; otherwise make an explicit cross-build.

**Complexity:** medium-high initial implementation; medium ongoing maintenance
using stable distro packages. **Fit:** best fit to the existing one-provider
task model if Debian nested-KVM qualification passes.

## Alternative 4: a Debian inspection environment inside the Alpine VM

Keep the outer Alpine kernel, agent and nested libvirt services. Prepare a
versioned Debian root filesystem inside the baseline and install Debian's
inspection packages there. An administrator-owned launcher could execute the
disk module and its tools together in that environment, expose only selected
inputs read-only and allocate private scratch. The outer agent would still
return observations under the same test IDs. Boot capture and OCR would remain
in Alpine. This uses one scheduler and one delivery lease. Extraction reuse
would still require a separate change.

This option trades custom Alpine package builds for maintaining two guest
userspaces. A chroot alone supplies neither a kernel nor privilege isolation.
Prototype the mount namespace, unprivileged execution, access to nested KVM,
and a compatible appliance before adopting it. A fixed appliance can be
prepared in CI and shipped with the root filesystem. Include its digest in
the baseline manifest and rebuild it when its kernel or tools change.
The current agent detects disk inspection by looking for the guestfish binary
in the outer VM. Replace that check with an end-to-end capability probe through
the launcher. This also applies to a Rust implementation that calls the API.
See the [agent capability check](../../apps/thot-alpine-agent/src/executor.rs)
and [appliance documentation](https://libguestfs.org/guestfs-internals.1.html).

This is a candidate for a smaller pilot if keeping Alpine matters. Compare
startup time, baseline size and maintenance effort against a Debian provider
using the same multiboot fixture.

## Comparison

| Dimension | KVM-Alpine + custom tools | Local inspection + KVM-Alpine | New KVM-Debian provider | Debian tools inside Alpine |
| --- | --- | --- | --- | --- |
| Required commands from stable default packages | No, not currently | Yes, on a qualified host environment | Yes, Debian trixie stable packages | Yes, inside Debian userspace |
| Keeps all tests in one provider run | Yes | No; needs multi-provider orchestration | Yes | Yes |
| Cross-platform bindings needed | No | Yes, for inventory-to-probe/import data | No | No |
| Duplicate delivery download risk | Low; current run leases | Avoidable with shared run-level lease, but needs orchestration | Low; same provider can share lease | One existing lease |
| Duplicate OVA extraction/conversion risk | Current inspection/import paths can each extract; reuse still desirable | Avoidable with one shared extraction + qcow2 artifact; requires new lifecycle | Avoidable by adding per-run extraction reuse within provider | Repeated unless extraction is cached |
| Host attack-surface expansion | No additional host image parser | Yes; requires privilege/resource isolation | No additional host image parser | No additional host image parser |
| Disk sharing / virtiofs changes | Not needed for this limitation | Major; host artifact export, immutable base, guest overlay, lease cleanup | Existing provider mechanisms; Debian compatibility work | Scoped mounts inside the VM |
| Distro/package maintenance | High; custom build/repo/appliance | Host-dependent; likely container/runtime maintenance | Medium; use maintained Debian packages | Two userspaces and appliance updates |
| Nested-KVM uncertainty | Existing Alpine behavior, but guestfs unqualified | Existing Alpine behavior; host libguestfs separately qualified | Must qualify Debian guest nesting and appliance | Qualify appliance under Alpine kernel |
| Reuses current task execution path | Strong | Low; needs host dispatch and platform coordination | Medium; needs provider dispatch and Alpine adaptation | Reuses scheduler and result bindings |
| Main blocker | Packaging and appliance feasibility | Cross-platform graph/artifact ownership/security | Provider implementation and nested Debian qualification | Launcher, permissions and appliance |
| Overall complexity | High ongoing | High architectural | Medium-high initial | Medium initial and ongoing |


## Sprint implementation plan

Signatures below describe the intended interfaces. Keep existing public entry points where they already serve both providers. Rust failures use `Result`; keep process failures out of student verdicts. The active CLI and API call the KVM runner directly, so a shared dispatcher inside that runner suffices for this scope. A general multi-provider scheduler can remain separate.

### Sprint 1 — Provider selection and Alpine regression coverage

| File | Proposed change and behavior |
| --- | --- |
| `crates/thot-core/src/sandbox_project.rs` | Add `SandboxPlatform::provider_kind(&self) -> Result<ProviderKind, ConfigError>`. Map `kvm-alpine` and `kvm-debian` to the existing enum values. Return a field-specific error for an unknown kind. Update existing project validation to accept both and retain the one-platform rule. Keep static test validation independent of provider capabilities. |
| `apps/thot-alpine-poc/src/settings.rs` and `deploy/sandbox-defaults.yaml` | Extend existing `load(project: &Path) -> Result<(SandboxProject, Runtime), String>`. Add `resolve_profile(defaults: &Value, kind: ProviderKind, profile: &str) -> Result<Value, String>` using the existing YAML value type. Return merged defaults for the selected provider or diagnose an unknown profile or kind/profile mismatch. Preserve legacy Alpine expansion, administrator overrides and effective configuration output. |
| `apps/thot-alpine-poc/src/main.rs`, `apps/thot-cli/src/jobs.rs`, `crates/thot-api/src/sandbox_runs.rs` | Keep `run_with_id(project_path: &Path, agent_path: &Path, id: Uuid, delivery: Option<&str>) -> Result<(), String>`. Resolve the provider in the shared runner and route through it from both launchers. Until Debian preparation lands, return an explicit infrastructure failure for a Debian run. Read provider identity from the project when writing run and student evidence. |

Acceptance covers both configuration choices, legacy Alpine defaults, malformed profiles and matching CLI/daemon routing. An Alpine project with an otherwise valid disk test still validates.

### Sprint 2 — Debian image, baseline and nested libvirt

| File | Proposed change and behavior |
| --- | --- |
| `apps/thot-alpine-poc/src/main.rs` and new `apps/thot-alpine-poc/src/platform.rs` | Add `GuestPlatform::for_kind(kind: ProviderKind) -> Result<Self, String>` and `GuestPlatform::render_preparation(&self, packages: &[String], scripts: &[ResolvedPreparationScript]) -> Result<String, String>`. Resolve image and bootstrap policy, and return a script with validated package names and captured diagnostics. Thread the platform through existing `prepare_baseline(...)` and `resolve_preparation_scripts(project: &Path, platform: &SandboxPlatform) -> Result<Vec<ResolvedPreparationScript>, String>`. Preserve package and script exit status, success marker checks, template verification and owned cleanup. Include distribution, image digest and preparation policy in cache identity. Prevent Debian runs from reusing Alpine templates or baselines. |
| `deploy/sandbox-defaults.yaml` and new `deploy/native/debian-libvirt.sh` | Define a pinned Debian amd64 cloud image with a verified digest, Debian preparation settings and a shipped libvirt setup script. Use apt and systemd for Debian setup. Grant only the access needed by the test and QEMU accounts. Return nonzero with actionable stderr when services or permissions fail. Keep preparation networking and offline student policy equivalent to Alpine. |
| `apps/thot-test-modules/src/libvirt.rs` | Replace the fixed firmware paths with `resolve_uefi_firmware() -> Result<UefiFirmware, Failure>`. Return a compatible code and variables pair for the selected runtime, or a platform failure that lists the expected firmware. Preserve BIOS behavior, fresh per-VM variables, ownership and boot capture contracts. |

Qualify cloud-init shutdown, package logs, nested KVM, firmware pairing and cleanup on a configured host. Check the Debian kernel boot mechanism and the Alpine `no-kvmapf` workaround independently. Record whether Debian needs an equivalent setting and which bootloader owns it.

### Sprint 3 — Agent and native test parity

| File | Proposed change and behavior |
| --- | --- |
| `apps/thot-alpine-poc/src/main.rs` and `apps/thot-alpine-agent/src/executor.rs` | Reuse the shipped static agent and native payloads if they pass Debian qualification. Make generated guest setup choose an available shell and preserve account restrictions, VSOCK handshake, capability versions, timeouts, staging and output collection. Keep the existing wire format in `crates/thot-core/src/sandbox_protocol.rs`. Record a parity gap if agent startup or an existing feature requires a protocol change. |
| `apps/thot-test-modules/src/disk.rs` and `apps/thot-test-modules/src/inventory.rs` | Add a shared `require_inspection_tools(operation: &str) -> Result<(), ModuleError>` or reuse the existing tool admission path if it covers the same cases. Check dependencies when the operation is dispatched. Return `ModuleError::Infrastructure` with the missing command and platform context. Preserve existing outcomes for invalid student input, optional evidence and rubric bindings. |
| `apps/thot-alpine-poc/src/main.rs`, `apps/thot-cli/src/jobs.rs` and `crates/thot-api/src/sandbox_runs.rs` | Verify error mapping through both launchers. Required tests blocked by infrastructure stay pending. Preserve run logs and evidence, and reconcile only resources owned by the failed run. |

Qualify the same protocol and observation contracts on both providers, including read-only input leases, virtiofs when enabled, output artifacts and cleanup. Exercise VDI/QCOW2, ext4, Btrfs, NTFS and registry reads with Debian's appliance under the actual test account. Check kernel access, appliance scratch space and AppArmor/file permissions. Exercise Alpine with missing tools and verify the infrastructure outcome. The API-first decision remains applicable to future tool refactors.

### Sprint 4 — Migrate the multiboot example and qualify the release

| File | Proposed change and behavior |
| --- | --- |
| `examples/ova-screening-kvm-alpine/` | Move the project to `examples/ova-screening-kvm-debian/` and update its authoring and runtime YAML to select Debian. Keep stable project/test identifiers and existing evaluation criteria. Declare guestfs and OCR packages in Debian preparation. Update the external preparation script to smoke-test the image formats, appliance and OCR as the test account and exit nonzero with actionable diagnostics on failure. |
| `examples/ova-screening-kvm-alpine/README.md`, `deploy/README.md`, `apps/thot-cli/README.md` and affected references | Update example paths, provider selection, dependency setup and qualification instructions. Search for references in docs, fixtures and runner tests before moving the example. Keep the separate `examples/kvm-alpine-poc/` available for Alpine regression coverage. |
| `deploy/install.sh` and release packaging | Include new defaults and any new shipped preparation asset through the existing installation path. Reuse the current agent asset if Sprint 3 establishes compatibility. Preserve existing installation paths and Alpine configuration overrides. |
| `docs/planning/20261207_multiboot_sprint6_qualification.md` or a linked follow-up qualification record | Record exact image, package and appliance versions, fixture coverage, resource use, and parity gaps. Use an isolated test project with fixture inputs and report any untested course deliveries separately. |

Acceptance requires an end-to-end Debian multiboot run with inventory, targeted probes, import, boot capture, scoring and cleanup, plus an Alpine regression run through its existing launch path. Check fresh installation and upgrade behavior, and run the repository formatting, lint and test commands for the implementation changes. Keep unresolved behavior differences visible for a decision before claiming parity.
