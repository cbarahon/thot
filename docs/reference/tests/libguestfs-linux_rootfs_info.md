# `libguestfs/linux_rootfs_info`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/disk.rs)

Native Debian KVM operation (`thot-test-disk`). Use the [Debian preparation example](../../../examples/ova-screening-kvm-debian/definition/assessment.yaml).

```yaml
- id: probe-arch
  test: libguestfs/linux_rootfs_info
  requires: [inventory]
  parameters:
    imported_vm: lab
    disk_id:
      from_result: {test: inventory, field: "$.stdout", jsonpath: '$.partitions[?(@.os_hint == "arch")].disk_id'}
    partition_number:
      from_result: {test: inventory, field: "$.stdout", jsonpath: '$.partitions[?(@.os_hint == "arch")].partition_number'}
  timeout_seconds: 900
```

## Select one partition

All three project parameters are required. The example uses [inventory](ova-inspect_disks.md) to find a unique Arch Linux candidate. For known layouts use literals such as `{imported_vm: lab, disk_id: disk1, partition_number: 2}`.

| Parameter | Accepted value |
| --- | --- |
| `imported_vm` | Short name used at import in this guest |
| `disk_id` | Exact OVF disk ID in the ownership manifest |
| `partition_number` | Integer 1–4,294,967,295. Must match a partition among the first 256 entries returned by the appliance. |

Both names must match `^[A-Za-z0-9][A-Za-z0-9_.-]{0,40}$`. When selecting both values from an inventory, author selectors that identify the intended disk and partition. Each selected result is passed as CLI text; this test parses and validates the values. If no row matches, the test runs without the values and ends with code 2, so a check on its result is not met. The same happens if several rows match.

Provide `virt-filesystems`, `virt-inspector` and `guestfish` and a working libguestfs appliance. The [disk module](../../../apps/thot-test-modules/src/disk.rs) attaches a single image read-only with a 300-second partition probe deadline. A missing disk or partition is an invalid request. Tool or appliance errors can be infrastructure failures.

## Interpret stdout

Exit 0 returns schema version 1 JSON with `image`, `partition` and `status`. Partition fields include number, device, disk device, scheme, GPT type GUID, partition UUID, byte size and filesystem type, UUID and label. Unknown values can be null. `encrypted` ends inspection early. For `mount_failed`, read `diagnostic`.

Discovery checks inspector roots, OS release ID, Alpine release plus APK database, and pacman database markers. For Btrfs it examines top-level subvolume 5 and discovered subvolumes. Inspect `inspector_available`, `inspector_roots`, `failed_mounts` and `root_candidates` for context.

- `identified` requires one candidate and no failed mounts. Read `selected_root` for root, subvolume path and ID, release values, package database flags, Arch release and parsed `fstab` (up to 128 entries). Inspector data can add distro, architecture, product name and up to 64 mountpoints.
- `ambiguous` means several candidates. `no_linux_markers` means none were recognized after successful mounts. `discovery_incomplete` indicates incomplete subvolume discovery or a candidate alongside mount failures. Avoid inferring a unique root from these states.

## Direct module alternatives

Replace `imported_vm` with a staged `ova` path while retaining disk ID and partition number. This requires `qemu-img`, extraction space and a [valid archive](libvirt-import_ova.md#appliance-requirements). Invalid archives return 1 with stderr. Alternatively, supply [standalone disk parameters](libguestfs-disk_info.md#standalone-disk-parameters) and omit both VM and disk ID. Keep `partition_number` for the same probe. Omitting it selects a separate whole-image mode.

Whole-image mode inventories storage and selects the first Linux OS reported by `virt-inspector`. No Linux root yields exit 1. Success returns disk path, name and format, `operating_system` (name, distro, product, architecture and version), `linux_root_filesystem` (device, filesystem metadata, size, partition type and parent), `users`, `groups` and `inspection_notes`. Optional `virt-cat` reads passwd and group records. Empty account arrays can reflect a failed read.
