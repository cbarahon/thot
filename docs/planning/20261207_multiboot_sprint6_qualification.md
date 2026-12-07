# Multiboot Sprint 6 release qualification

## Scope and result

Sprint 6 package and configuration checks are recorded here. The test host is
available and has nested KVM, but no instructor-approved dual-boot OVA or Drive
authorization was supplied. The example's `deliveries/` directory is empty and
the protected screening project was not changed. This qualifies the pilot
software and packaging checks; it does not qualify grading against the actual
course delivery.

## Target host snapshot

Collected read-only from `thot-poc-test` on 2026-12-07:

| Component | Observed value |
|---|---|
| Thot installed before this release | 0.1.62 |
| Host OS | Debian GNU/Linux 13.7 (trixie) |
| CPU allocation | 6 vCPU; Intel VMX exposed |
| Nested KVM | Available; `kvm_intel` nested is `Y`; `/dev/kvm` exists |
| Host memory | 9,950 MiB total reported by `free` |
| Free root filesystem | 93 GiB |
| QEMU | 10.0.13 (`1:10.0.13+ds-0+deb13u1`) |
| libvirt | 11.3.0 (`11.3.0-3+deb13u3`) |
| OVMF | 2025.02 (`2025.02-8+deb13u1`) |
| Active or defined libvirt domains | None at inspection |
| Tesseract English OCR | Not installed at initial inspection; installed for the Sprint 4 smoke check and then removed |

The migrated example requests an outer KVM-Debian guest with 4 vCPU,
6,144 MiB RAM and 100 GiB disk; its current student VM cap remains 2 vCPU and
2,048 MiB. The
classroom target is 4 GiB for the student VM, so these values remain pilot
limits pending a host headroom review. No provider guest was launched during
the Sprint 4 preparation-script smoke check, so effective guest memory and
peak host/guest memory or disk use are unmeasured. The host's initial 93 GiB free
space is below the example's suggested 100 GiB allowance.

## Checks run

- Workspace formatting, `cargo check --workspace`, and `make test` pass. Tests
  used a generated 0.1.63 module catalogue under `/tmp`; the test host's older
  installed catalogue was not changed.
- `thot config show --effective` validates the example and shows the deferred
  disk/partition bindings, boot ordinals and 90-second capture delay. The
  effective profile retains the pilot outer guest limits and 2,048 MiB student
  VM cap.
- Sprint 5 check evaluation tests cover malformed JSON, missing evidence,
  instructor-review pending states, independent rubric items, and an optional
  third capture that cannot change base boot checks.
- The example configuration loads and resolves both its pinned libvirt setup
  and disk-inspection preparation scripts in the KVM runner tests.
- A Sprint 4 synthetic-host run saved a VNC PNG and manifest, preserved the
  parent disk digest, sent no keys without OCR, and removed the owned transient
  child. The host's current OCR limitation means menu recognition and key
  selection remain unqualified.
- `make lint` still fails on 32 existing Clippy warnings in unrelated workspace
  code. The current native module manifests pass `catalogue.py` generation and
  `--verify`; release and installer package lists include the generated native
  executables and JSON manifests.

## Qualification still required before consequential grading

The instructor must supply or approve the dual-boot and triple-boot reference
images, Drive folder access, size bands, expected OS landmarks, PDF criteria,
and optional challenge policy. Run the Drive path twice on the approved
delivery, compare inventory and boot observations with supervised cold boots,
and record OVA digests, effective memory, peak disk/memory, timings, artifact
sizes and cancellation cleanup. Include saved-default and no-serial GRUB cases,
unavailable third entry, direct Windows startup, broken entry, missing optional
Alpine root, and infrastructure failure. Install Tesseract English data on the
target Debian baseline before qualifying keyboard selection. Until these steps
are complete, instructor checks remain pending and the displayed rubric is
provisional.

## Sprint 4 Debian migration and preparation smoke check

The runnable project has moved to `examples/ova-screening-kvm-debian/` and
selects the `kvm-debian` provider with the `debian-libvirt` profile. The
project-level preparation installs the libguestfs command set, XFS and hivex
support, English OCR data, and image-generation tools. It runs the packaged
Debian libvirt setup followed by the project's disk-inspection smoke script.
Student and assignment identifiers, test IDs, bindings, and rubric criteria
were retained. Virtiofs remains disabled because the host does not provide
`virtiofsd`; inputs use the staged read-only transport.

The provider defaults pin Debian 13 amd64 image
`13-trixie-20261130-2678` at
`https://cloud.debian.org/images/cloud/trixie/20261130-2678/debian-13-genericcloud-amd64-20261130-2678.qcow2`
with SHA-512
`f5bb8e84eb2b99de53f38b2cfaad68364bdcebace3007235c367678f03b628d18b09fc20ee214c25c85a6f3e6eb4cdb68fce9978337e8939ca1f35d76ecf8407`.

On the Debian 13.7 host, the exercised versions were guestfish
`1:1.54.1-2+deb13u1`, guestfs-tools `1.52.3-1`, libguestfs-tools and
libguestfs-xfs `1:1.54.1-2+deb13u1`, qemu-utils
`1:10.0.13+ds-0+deb13u1`, OVMF `2025.02-8+deb13u1`, Tesseract
`5.5.0-1+b1`, English data `1:4.1.0-2`, and python3-pil
`11.1.0-5+deb13u4`.

The smoke script ran on the Debian test host with nested KVM. It created a
temporary unprivileged user in the `libvirt` and `kvm` groups and confirmed
that account could read and write `/dev/kvm`. It created a 128 MiB ext4 raw
image, converted it to VDI and QCOW2, and ran virt-filesystems, guestfish, and
virt-inspector against both formats. It generated a synthetic English text
image and verified OCR output `THOT OCR CHECK`. Elapsed time was 19.406 seconds;
the temporary account and fixtures were removed. The host OCR packages used
for this check were removed afterward.

The earlier Debian provider run
`7759e3c9-9503-4671-9939-47737800cdbc` completed OVA inventory with 10/10
checks against a synthetic VDI/ext4 OVA and completed owned-run cleanup.

These are preparation and inventory checks, not full multiboot qualification.
There is still no run covering selected Arch/Windows probes, import, boot
capture, scoring, and cleanup together. The instructor's OVA and Drive folder
were not accessed. Btrfs, NTFS and registry reads, virtiofs, output artifacts,
and actual-OVA scratch/resource use remain unqualified. The full Alpine runtime
regression is also still open. Keep instructor checks pending until an
authorized multiboot fixture and course delivery pass the complete workflow.
