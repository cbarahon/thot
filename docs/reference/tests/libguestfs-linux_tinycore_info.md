# `libguestfs/linux_tinycore_info`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/disk/tinycore.rs)

Native Debian KVM operation (`thot-test-disk`). It inspects a staged standalone image without booting or modifying it.

```yaml
- id: tinycore
  test: libguestfs/linux_tinycore_info
  parameters:
    disk_path: {delivery: system-image}
    disk_name: system.qcow2
```

## Input and limits

`disk_path` is required and must resolve to a regular staged image under `/work` or `/run/thot/inputs`. Optional `disk_name` must match the path basename. Supported image formats follow [disk inventory](libguestfs-disk_info.md). The Debian guest requires `virt-filesystems`, `virt-ls`, `guestfish` and a working libguestfs appliance.

The probe searches filesystem listings for one plausible gzip initramfs. No candidate and multiple candidates are reported as completed negative findings (exit 1). Candidate compressed data is limited to 64 MiB, decompressed data to 256 MiB, CPIO entries to 32,768 and each account/release metadata file to 2 MiB. Corrupt gzip or CPIO input is reported as an inspection infrastructure error. Downloaded scratch files are private and removed when the operation completes.

## Result

Exit 0 returns JSON with the distribution, version and architecture when found; boot image path, partition and sizes; filesystem metadata; and users and groups parsed from the base initramfs. Version and architecture can be null when the image does not identify them. The result explicitly describes its scope: boot-time overlays and persistent backup data are not merged, so account and package state in those layers is not represented.
