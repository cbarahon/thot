# Owned libvirt lifecycle

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../apps/thot-test-modules/src/libvirt.rs)

The start and stop operations require an imported VM in the same Debian guest workspace. The module checks the ownership manifest, libvirt UUID, XML, disk paths and firmware state before operating on that UUID.

## `libvirt/start_vm`

```yaml
- id: start-lab
  test: libvirt/start_vm
  requires: [import]
  parameters: {name: lab}
```

Direct standalone form: `thot-test-libvirt libvirt/start_vm --name lab`.

The required `name` must match the import workspace name. If the owned VM is already running, the operation succeeds with `start_method: already_running`. Otherwise it issues `virsh start`, checks that the state becomes `running`, and returns `start_method: started`. A failed state transition is an operation failure.

## `libvirt/stop_vm`

```yaml
- id: stop-lab
  test: libvirt/stop_vm
  requires: [start-lab]
  parameters: {name: lab}
```

Direct standalone form: `thot-test-libvirt libvirt/stop_vm --name lab`.

The operation requests ACPI shutdown and polls for up to 45 seconds. If the owned domain remains active, it uses `virsh destroy` as a bounded fallback and verifies the final state. A VM already shut off, shutoff or crashed returns `shutdown_method: already_off`; graceful and forced stops report `acpi` and `forced_destroy`. A failed final state check is an operation failure.

Both operations return the operation ID, owned domain name and UUID. Use `libvirt/destroy_vm` after dependent probes to remove the imported workspace. The lifecycle operations do not change the stored ownership identity.
