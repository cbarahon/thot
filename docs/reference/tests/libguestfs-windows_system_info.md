# `libguestfs/windows_system_info`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/disk/windows.rs)

Native Debian KVM operation (`thot-test-disk`). Use the [Debian preparation example](../../../examples/ova-screening-kvm-debian/definition/assessment.yaml).

```yaml
- id: probe-windows
  test: libguestfs/windows_system_info
  requires: [inventory]
  parameters:
    imported_vm: lab
    disk_id:
      from_result: {test: inventory, field: "$.stdout", jsonpath: '$.partitions[?(@.os_hint == "windows")].disk_id'}
    partition_number:
      from_result: {test: inventory, field: "$.stdout", jsonpath: '$.partitions[?(@.os_hint == "windows")].partition_number'}
  timeout_seconds: 900
```

## Select one partition

All three project parameters are required. The example uses [inventory](ova-inspect_disks.md) to find a unique Windows candidate. For known layouts use literals such as `{imported_vm: lab, disk_id: disk1, partition_number: 2}`.

| Parameter | Accepted value |
| --- | --- |
| `imported_vm` | Short name used at import in this guest |
| `disk_id` | Exact OVF disk ID in the ownership manifest |
| `partition_number` | Integer 1–4,294,967,295. Must match a partition among the first 256 entries returned by the appliance. |

Both names must match `^[A-Za-z0-9][A-Za-z0-9_.-]{0,40}$`. When selecting both values from an inventory, author selectors that identify the intended disk and partition. Each selected result is passed as CLI text; this test parses and validates the values. If no row matches, the test runs without the values and ends with code 2, so a check on its result is not met. The same happens if several rows match.

Provide `guestfish` with registry support and a working libguestfs appliance. The [disk module](../../../apps/thot-test-modules/src/disk.rs) attaches a single image read-only with a 300-second partition probe deadline. A missing disk or partition is an invalid request. Tool or appliance errors can be infrastructure failures.

## Interpret stdout

Exit 0 returns schema version 1 JSON with `image`, `partition` and `status`. Partition fields include number, device, disk device, scheme, GPT type GUID, partition UUID, byte size and filesystem type, UUID and label. Unknown values can be null. `encrypted` ends inspection early. For `mount_failed`, read `diagnostic`.

The probe checks the inspector path, `/Windows` and `/WINNT` using case-correct paths. A SYSTEM hive and kernel in the same candidate count as installation evidence. One such candidate yields `identified`, several yield `ambiguous`. Inspector or directory evidence alone yields `partial`. Recovery GUID or image evidence alone yields `recovery_candidate`. Otherwise expect `no_windows_markers`.

Review `windows_markers`, `system_directory`, `inspector_available`, `inspector_windows`, `inspector`, `architecture`, `recovery_type_guid_present` and `recovery_image`. Architecture may come from the kernel when inspector data is unavailable.

The SOFTWARE hive must have known size at most 256 MiB. `current_version` can include `product_name`, `edition_id`, `build`, `build_number` and `display_version`. Check `registry_status` for `readable`, `software_hive_absent`, `software_hive_size_unavailable_or_exceeds_limit`, `software_hive_unreadable`, `current_version_unavailable` or `current_version_values_unavailable`. Installation identification can succeed without version data.

## Direct module alternatives

Replace `imported_vm` with a staged `ova` path while retaining disk ID and partition number. This requires `qemu-img`, extraction space and a [valid archive](libvirt-import_ova.md#appliance-requirements). Invalid archives return 1 with stderr. Alternatively, supply [standalone disk parameters](libguestfs-disk_info.md#standalone-disk-parameters) and omit both VM and disk ID. `partition_number` remains mandatory.
