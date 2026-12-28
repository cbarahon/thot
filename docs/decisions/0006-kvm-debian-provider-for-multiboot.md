# ADR 0006: Add `kvm-debian` Provider for Multiboot and Libguestfs Workflows

**Status:** current. The Debian version is no longer fixed: [ADR 0018](0018-image-selection.md) uses the current stable release.

## Context

Multiboot OVA screening requires `virt-filesystems`, `virt-inspector`, `guestfish`, filesystem/registry inspection (`ext4`, `Btrfs`, `NTFS`, `hivex`), and Tesseract OCR inside the sandbox. Stable Alpine Linux repositories do not provide `virt-filesystems` or `virt-inspector` (and `edge/testing` lacks both and is unsuitable for a stable baseline).

Four alternatives were evaluated:
1. Keep `kvm-alpine` and build/maintain a custom Alpine APK repository for `libguestfs`/`guestfs-tools`.
2. Run read-only disk inspection on the professor's host and VM lifecycle inside `kvm-alpine`.
3. Implement a `kvm-debian` provider using Debian 13 (trixie) stable packages while preserving identical operation/test/rubric contracts.
4. Run a Debian userspace inside the Alpine VM.

## Decision

Adopt **Alternative 3**: add `kvm-debian` (`profile: debian-libvirt`) alongside `kvm-alpine`, preserving identical native operation names, parameter schemas, prerequisites, result bindings, and rubrics across both providers. Keep static project validation independent of guest tool availability so missing tools report `ModuleError::Infrastructure` at runtime.

## Consequences

- **Positive**: Uses maintained Debian 13 stable packages (`guestfs-tools`, `libguestfs-tools`, `guestfish`, `tesseract-ocr`, `libvirt`, `ovmf`), keeps all tests for a student inside one single-provider sequential run, and avoids expanding host-side image-parser attack surface.
- **Negative**: Requires maintaining two guest platform lifecycles (`apt-get`/systemd/GRUB2 vs. `apk`/OpenRC/extlinux) and produces a larger baseline image footprint than Alpine.
