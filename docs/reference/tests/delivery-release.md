# `delivery/release`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../crates/thot-engine/src/execution/handlers/deliveries.rs)

Engine operation on `kvm-alpine` and `kvm-debian`.

```yaml
- id: release-ova
  test: delivery/release
  requires: [{delivery: ova}]
  parameters: {delivery: ova}
```

## Configuration and lifetime

`delivery` is the only parameter. Supply one declared ID and require availability of that same earlier acquisition. **Release must be the final workflow node.** This permits one explicit release node per sequence. In transfer mode the ID must have an earlier transfer. In share mode combining a transfer of this ID with release fails validation.

Place [VM destruction](libvirt-destroy_vm.md) and all other guest consumers first. Requiring only delivery availability allows cleanup even when a later probe fails.

## Effects and result

The engine closes any remaining guest, clears its channel and requests release from the local agent using the run, student, delivery and acquisition attempt. If the guest has already closed, release proceeds without creating a replacement. Recovery can replay a terminal release from its recorded acquisition receipt. A guest shutdown warning can appear on stderr. Missing acquisition state or a failed release request prevents normal completion.

The catalog result `released` identifies the delivery. Release removes staging for that acquisition. Original submissions and committed evidence remain available. Use explicit run cleanup for retained staging when release was omitted or skipped.
