# `libvirt/import_ova`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/libvirt.rs)

Native Debian KVM operation (`thot-test-libvirt`). Use the [Debian preparation example](../../../examples/ova-screening-kvm-debian/definition/assessment.yaml).

```yaml
- id: import
  test: libvirt/import_ova
  requires: [{delivery: ova}]
  parameters: {ova: {delivery: ova}, name: lab, max_vcpus: 2, max_memory_mib: 2048}
  timeout_seconds: 3600
```

The direct standalone form is `thot-test-libvirt libvirt/import_ova --ova /work/appliance.ova --name lab --max_vcpus 2 --max_memory_mib 2048`.

## Required project parameters

| Key | Accepted input |
| --- | --- |
| `ova` | One acquired file binding. Use a read-only share as shown in the example project or stage the file before import. |
| `name` | New workspace name matching `^[A-Za-z0-9][A-Za-z0-9_.-]{0,40}$`. Pass this same short name to consumers. |
| `max_vcpus` | Integer 1–32. |
| `max_memory_mib` | Integer 128–65,536 MiB. |

The VM gets the smaller of each declared quantity and its cap. Missing OVF quantities default to 1 CPU and 1,024 MiB. Zero CPUs or memory below 128 MiB fail validation. Omitted caps default to 32 vCPUs and 65,536 MiB. Leave resources for the enclosing Debian guest.

## Appliance requirements

The [archive reader](../../../apps/thot-test-modules/src/ova.rs) accepts a canonical regular file under `/work`, `/run/thot/inputs` or `/run/thot-inputs`. Provide plain or gzip-compressed tar, nonempty and at most 25 GiB. Extracted member data is also limited to 25 GiB. Allow space for scratch extraction, converted images and later overlays.

- Use at most 64 unique regular members with safe relative UTF-8 paths, exactly one OVF and at most one optional `.mf`. Metadata files are limited to 1 MiB each. Manifest entries are verified using SHA1, SHA256 or SHA512. An absent manifest reports zero verified entries.
- Supply one to six disks, at most 128 GiB combined virtual capacity. Use unique safe disk IDs and referenced VMDK or VDI files. Each virtual size must match its declaration and backing images are rejected. The hardware section can refer to a disk as `ovf:/disk/<id>`, the form that VirtualBox writes, `ovf://disk/<id>` or `/disk/<id>`.
- Provide nested KVM (`/dev/kvm`), working libvirt and QEMU, `virsh`, `qemu-img`, writable guest storage and compatible OVMF code and variable files for EFI. At most one referenced NVRAM file is accepted.

## State and evidence

Import converts disks to QCOW2, journals disk IDs and paths in `ownership.json`, defines `thot-ova-<name>` and verifies its UUID. It leaves the VM off and omits network adapters. It tries to unlink the staged OVA after conversion. A read-only share can remain until [release](delivery-release.md).

Exit 0 returns JSON with `operation`, `status: imported`, `domain_name`, `domain_uuid` and `summary`. Inspect the summary for descriptor, SHA-256, archive and allocated sizes, manifest verification, source OS, firmware and variable sources, requested and effective resources, caps, omitted adapters, isolation and `staged_ova_removed`. Each `disks` row records `disk_id`, source member and format, capacity, virtual size and QCOW2 file size in bytes. `converted_disks` lists paths.

Invalid appliance or cap errors return 1 with stderr. A direct request missing the OVA key returns 2. Platform failures such as missing nested KVM are infrastructure errors. Follow a successful import with [inventory](ova-inspect_disks.md).
