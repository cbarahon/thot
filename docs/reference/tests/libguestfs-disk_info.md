# `libguestfs/disk_info`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/disk.rs)

Native Debian KVM operation (`thot-test-disk`). Supply a staged standalone disk image. The example shows request parameters.

```yaml
disk_path: /work/system.qcow2
disk_name: system.qcow2
```

## Standalone disk parameters

| Key | Rules |
| --- | --- |
| `disk_path` | Required absolute path under `/work` or `/run/thot/inputs`. Must be a regular file, not a symlink, and resolve within the same root. |
| `disk_name` | Optional single filename equal to the last component of the path, including case and extension. |

Format is chosen by case-insensitive extension. Use `.vdi`, `.vmdk`, `.qcow2` or `.vhdx` for their corresponding formats, `.vhd` for QEMU `vpc`, and `.img` or `.raw` for raw data. This operation accepts only a standalone disk path and optional matching basename. It does not boot or modify the image.

## Execution and result

A Linux guest with a working libguestfs appliance and `virt-filesystems` is required. The module requests all storage objects in long CSV form with UUIDs under a 120-second inventory deadline. Optional `virt-df` adds usage information. No guest OS boot or login is needed.

Exit 0 yields JSON with `disk_path`, `disk_name`, `disk_format`, `image_file_size_bytes` and `storage_objects`. The latter contains name, type, filesystem type, label, parent, UUID, MBR type and size in bytes where known. `disks`, `partitions` and `filesystems` are filtered views. A device can appear in multiple views. The image file length can differ from virtual capacity.

`filesystem_usage` contains per-device `total_kib`, `used_kib`, `available_kib` and `used_percent` where available. Missing or unusable usage output produces null. A failed inventory command passes through its output and status (fallback 1). Missing required tools and malformed inventory CSV are infrastructure errors. For a packaged assessment use [imported disk inventory](ova-inspect_disks.md).
