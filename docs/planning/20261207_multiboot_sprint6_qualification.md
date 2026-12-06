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
| Tesseract English OCR | Not installed |

The example requests an outer KVM-Alpine guest with 4 vCPU, 6,144 MiB RAM and
100 GiB disk; its current student VM cap remains 2 vCPU and 2,048 MiB. The
classroom target is 4 GiB for the student VM, so these values remain pilot
limits pending a host headroom review. No new Alpine guest was launched during
this qualification, so the effective guest memory, Alpine release, and peak
host/guest memory or disk use are unmeasured. The host's current 93 GiB free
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
target Alpine baseline before qualifying keyboard selection. Until these steps
are complete, instructor checks remain pending and the displayed rubric is
provisional.
