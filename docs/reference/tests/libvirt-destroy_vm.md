# `libvirt/destroy_vm`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/libvirt.rs)

Native Debian KVM operation (`thot-test-libvirt`). Use the [Debian preparation example](../../../examples/ova-screening-kvm-debian/definition/assessment.yaml).

```yaml
- id: destroy
  test: libvirt/destroy_vm
  requires: [import]
  parameters: {name: lab}
```

## Parameter and ordering

The sole required parameter is `name`, the short text identifier from [import](libvirt-import_ova.md), matching `^[A-Za-z0-9][A-Za-z0-9_.-]{0,40}$`. Use the same guest and place this operation after all inspections and captures. Requiring the import avoids making cleanup conditional on a successful boot. Put [release](delivery-release.md) last.

## Ownership and effects

The guest needs libvirt, `virsh` and access to the import workspace. The module verifies the canonical directory, regular ownership manifest, expected domain name, UUID, live XML disk paths and firmware state. A missing workspace cannot be treated as successful repeated cleanup.

It reaps stale capture attempts, forcibly destroys an active domain, undefines it and recursively removes the owned directory including converted disks. States `shut off`, `shutoff` and `crashed` skip forced shutdown. EFI removal requires the owned `nvram.fd` path and uses `--nvram`. There is no keep-disk or graceful shutdown option.

## Result

Exit 0 returns JSON containing `operation`, `domain_name`, `domain_uuid`, `status: destroyed`, `domain_existed: true` and `vm_files_removed: true`. Ownership mismatches can return exit 1 with stderr. I/O or platform errors can interrupt cleanup. Check the recorded error before assuming all files were removed. The delivery staging record has a separate lifetime.
