# Sprint 0 evidence: student inputs and virtiofs

**Captured:** 2026-12-03  
**Environment:** `thot-poc-test` (Debian 13 Proxmox VM, nested KVM/libvirt)  
**Sprint status:** Complete for the baseline and host-capability gate. The project fixture checks and guest-level virtiofs probe now pass. The VSOCK OVA lifecycle is accepted as qualified based on the user's confirmation that several real submissions completed the full lifecycle with `no-kvmapf`. Quantitative peak-resource and full acquisition-to-import measurements remain unavailable and must be captured before a performance comparison in Sprint 8.

This evidence is a baseline for the [student inputs and virtiofs sprint plan](../student-inputs-virtiofs-sprints.md). It qualifies host/guest virtiofs mount capability and host-enforced output bounds; it does not qualify the production Thot virtiofs share lifecycle, cancellation recovery, or large-OVA performance. The observed and user-qualified VSOCK lifecycle remains the production control path.

## Compatibility fixtures identified

The following repository files are suitable, version-controlled replay fixtures. The hashes below identify the exact local checkout used to record this inventory; the roster and assignment contents are not copied into this evidence file because they contain student identifiers.

| Fixture | Purpose | SHA-256 |
| --- | --- | --- |
| `examples/ova-screening-kvm-alpine/configuration.thot.yaml` | Current OVA screening project configuration | `1b699901814ab21b708b7bae99844f17b8896d4b2414c76c5c1669a8cd306096` |
| `examples/ova-screening-kvm-alpine/assignments.yaml` | Individual file assignment fixture | `7ec2c2fe66ea70fb36fdbfa6e0dbf774ef4e0b72e47e27e90dffe48ccbcd299c` |
| `examples/ova-screening-kvm-alpine/students.yaml` | Roster fixture | `b40c3480198a142ddb62bb64eba22d32fbe5d6c68b3a91f82dda6d8ed2ab5c0c` |
| `examples/ova-screening-kvm-alpine/extern/preparation/install-libvirt.sh` | Project preparation fixture | `bf4f0518895e231bba301594a5e2739f2995f5976b42bb0d48c0bc732a902bbe` |
| `examples/ova-screening-kvm-alpine/extern/modules/libvirt-vm/manifest.json` | Existing libvirt module contract fixture | `41bab17d5df01041556f9bee93d7a98947172f35cc54625bb9315fb68639f562` |

Additional compatibility surfaces identified in source:

- Alpine guest protocol v2 is the legacy protocol and v3 is the current protocol (`crates/thot-core/src/sandbox_protocol.rs`).
- The native test ABI v1 definitions live in `crates/thot-core/src/native_test.rs`; packaged native test examples include `packaging/native-tests`.
- Legacy VM activity configuration and JSONPath behavior are represented in `examples/vm-activity-poc/configuration.yaml`; `examples/kvm-alpine-poc` includes a separate roster and assignment fixture.
- Existing report/archive samples are under `docs/planning/evidence/platform-p0-smoke-20261123/`.

Replay checks now cover the localized project roster parser and optional values, grouped/individual assignment projection, local delivery acquisition, Drive URL validation, archive extraction round trips, native ABI v1 request/result decoding, and Alpine protocol v2/v3 handshake framing. Commands and results appear under [Sprint 0 validation](#sprint-0-validation). OAuth against Google Drive remains an external integration qualification; URL parser coverage does not claim that authentication or a live download works.

## Host and guest baseline

| Item | Observed value |
| --- | --- |
| Debian host kernel | `6.12.113+deb13-amd64` |
| Nested virtualization workaround | `no-kvmapf` present in `/proc/cmdline` |
| QEMU | `10.0.13` (`1:10.0.13+ds-0+deb13u1`) |
| libvirt | `11.3.0` |
| `virtiofsd` | `1.13.2-1+deb13u1` (`/usr/libexec/virtiofsd`), installed for this probe |
| Host security module | AppArmor enabled; libvirt attached shares under its configured image storage path |
| Alpine base image | `/var/lib/libvirt/images/thot-ova-screening/alpine-3.24.1.qcow2` |
| Prepared Alpine baseline identity | `thot-alpine-baseline:v1:a859d9dfe7691acf7235a8e971bf78821a0a7753f8d93c2c05aaa1da6fa3c312` |
| Guest baseline boot setting | Prepared image's extlinux APPEND line includes `no-kvmapf` |

The final isolated probe used a disposable overlay of the prepared Alpine baseline, two libvirt-managed virtiofs devices, shared memfd memory, and no guest network. The Alpine kernel (`6.18.35-0-virt`) discovered both configured tags. The guest read the shared input, and a root-owned guest process could not create a file on the host-read-only input export. Guest UID/GID `1001:1001` wrote to the output; the host observed the resulting file owner as `1001:1001`. The export path worked while AppArmor was enabled.

The host output export was a dedicated tmpfs mounted with `size=64m,nr_inodes=1024`. A guest write larger than the cap failed at 67,100,672 bytes (the remaining usable capacity after filesystem overhead); after deleting that test file, the guest wrote its PASS marker and powered off. This demonstrates a host-enforced bound for this probe setup. It does not show that the future Thot share manager creates, isolates, recovers, or cleans such quota filesystems correctly.

Two probe attempts exposed setup pitfalls and were cleaned up: the first used a mount source that did not match libvirt's target tag; the second boot waited for unavailable cloud metadata because cloud-init remained enabled without its NoCloud seed. The successful run used the exact virtiofs tags and disabled cloud-init only in the disposable overlay. The production prepared image and student disks were not modified. No SELinux labeling was applicable on this Debian host; testing of alternate AppArmor profiles or custom labels remains out of scope.

## VSOCK OVA transfer observation

The active OVA evaluation on the test host logged a staged file size of **9,206,863,872 bytes**. Guest acknowledgements progressed from approximately 2.62 GB at 11:32:39 UTC to the full 9.206 GB at 11:40:36 UTC. The guest then verified the staged delivery SHA-256 before import. The observed transfer interval from the first captured progress point to completion was about **7 minutes 57 seconds**, corresponding to roughly **19.3 MB/s** over that interval. This is a partial interval, not a measured total acquisition-to-import duration.

The run log showed `9206863872 of 9206863872 bytes` and a successful staged-delivery digest verification. Student and delivery names are omitted from this document. Run `c6e2cb08-6a14-446e-9c73-e3d77acede6d` was later interrupted by the host reboot while staging another delivery; it is not the successful lifecycle evidence. The user confirms that several real OVA submissions completed acquisition, import, start/stop, and cleanup with `no-kvmapf` enabled, and authorizes treating that VSOCK lifecycle as qualified. The current host and prepared guest both retain the workaround. The captured 9.2 GB transfer interval and point-in-time memory samples below are diagnostic observations only, not a complete acquisition-to-import benchmark or measured peak.

Resource samples taken during transfer showed approximately **5.2 GiB MemAvailable** while one student VM was active; an earlier idle sample showed approximately **7.84 GiB MemAvailable**. These are point-in-time samples. No continuous sampler ran, so no peak RSS, cgroup memory, QEMU memory, disk traffic, or total run peak can be claimed.

## Test-host cleanup

After the user rebooted the host, there were no running Thot workers or VMs. Cleanup removed the shut-off clone and seed left by the interrupted Dec 3 run, its dead-worker staging copy, four old transfer-probe qcow2 disks, and two 8 GB interrupted result trees from the obsolete Arch Linux sandbox project. Finished Alpine run reports and baseline/template images were retained. The isolated virtiofs test guest and tmpfs were also removed. Free space increased from 50 GB to 94 GB; no source delivery directory or prepared baseline was deleted.

## Sprint 0 validation

The following local commands passed:

- `cargo test -p thot-core` — 8 unit tests and 4 contract integration tests, including ABI v1 request/result fixtures and protocol v2/v3 handshake frames.
- `cargo test -p thot-engine student_csv::tests` — 3 CSV property and normalized-header cases.
- `cargo test -p thot-engine students::tests::project_student_properties_round_trip_through_storage` — SQLite project-property persistence, including leading-zero values.
- `cargo test -p thot-engine project_archive::tests` — 4 ZIP/TGZ/GZ archive extraction and safety cases.
- `cargo test -p thot-kvm-alpine csv_roster_optional_properties_reach_the_alpine_student_object` — CSV properties appear on the Alpine student object.
- `cargo test -p thot-kvm-alpine mixed_roster_keeps_unassigned_students_and_resolves_group_deliveries` — group/individual assignment compatibility.
- `cargo test -p thot-cli imports_two_generated_csv_files_and_continues_after_a_malformed_row` — API import/list/export preserves optional values.

On `thot-poc-test`, an isolated guest verified read-only input, writable output, `1001:1001` ownership, and the 64 MiB tmpfs cap. The test guest and tmpfs were removed afterward.

## Acceptance status and follow-up

| Sprint 0 acceptance item | Status |
| --- | --- |
| Representative project/roster/assignment/protocol/report fixtures inventoried and replay checks added | Pass for the listed tests; live Drive OAuth/download and every persisted archive version are not replayed |
| Existing VSOCK control lifecycle | Qualified by user-confirmed repeated real OVA lifecycle completion with `no-kvmapf`; exact full-run timing and peak-resource series unavailable |
| Proxmox Debian, kernel, QEMU, libvirt and virtiofsd versions recorded | Pass |
| Alpine guest read-only input mount | Pass in the isolated probe; guest root write attempt failed |
| Alpine guest writable output mount | Pass in the isolated probe |
| Host-enforced output quota | Pass for a dedicated 64 MiB tmpfs; production share manager not implemented yet |
| UID/GID and host security profile | Pass for guest/host UID:GID 1001:1001 under enabled AppArmor; no SELinux on this host |

Before Sprint 8 makes a performance claim, capture time-series host/guest memory and acquisition-to-import/import/start/stop/destroy timings for both transports, with source and staged digests. Sprint 5 must still implement and test the production share manager's per-unit isolation, read-only enforcement, quota, cleanup, and reboot recovery. Preserve `no-kvmapf` during those comparisons.
