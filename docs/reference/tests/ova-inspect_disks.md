# `ova/inspect_disks`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/disk/inventory.rs)

Native Debian KVM operation (`thot-test-disk`). Use the [Debian preparation example](../../../examples/ova-screening-kvm-debian/definition/assessment.yaml).

```yaml
- id: inventory
  test: ova/inspect_disks
  requires: [import]
  parameters: {imported_vm: lab}
  timeout_seconds: 900
```

## Input and requirements

The only project parameter is required text `imported_vm`. Supply the short [import](libvirt-import_ova.md) name matching `^[A-Za-z0-9][A-Za-z0-9_.-]{0,40}$`. Run in the same guest before destruction. The module reads the canonical workspace and matches the ordered disk paths and IDs in `ownership.json`.

Provide `qemu-img`, `virt-filesystems`, `virt-inspector`, `guestfish` and a working libguestfs appliance. The module queries virtual sizes, attaches disks read-only and allows 300 seconds for inspection. Missing tools, unreadable ownership data or a failed guestfish inventory can produce infrastructure failures.

## JSON output

Exit 0 returns `schema_version: 1`, `source: imported_qcow2`, `inspection_ms` and these arrays.

| Array | How to use it |
| --- | --- |
| `disks` | Map `disk_id` to attachment index, appliance device, source, format, virtual bytes and partition scheme. |
| `partitions` | Select a disk ID and partition number together. Rows include device, size, start and inclusive end byte, scheme, GPT type GUID, partition UUID, filesystem type, UUID and label. |
| `root_candidates` | Inspector roots with device, OS type, distribution, OS hint and Windows system root where available. Relevant candidates also appear on partition rows. |
| `limitations` | Review diagnostic messages before treating an empty result as evidence of absence. |

FAT rows can report `fat_variant`, up to 64 EFI directory entries and `boot_references` for Microsoft, fallback x64 and GRUB files. Unknown metadata can be null. `role_hint` can indicate recovery or a Windows installed system. Confirm hints with a [Linux](libguestfs-linux_rootfs_info.md) or [Windows](libguestfs-windows_system_info.md) probe.

## Direct module alternative

A native request may supply `ova` as a staged archive path instead. Exactly one of `ova` and `imported_vm` is required; supplying both is rejected. The [disk archive reader](../../../apps/thot-test-modules/src/disk/ova.rs) validates and extracts the appliance using the [archive limits](libvirt-import_ova.md#appliance-requirements). This route needs scratch space and no VM definition. Invalid archives return 1 with stderr. Successful results add archive SHA-256 and size, descriptor, manifest verification, firmware and its source, declared network count, source OS, requested resources, extracted allocation and extraction/validation time in place of the imported source marker.
