# `delivery/transfer`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../crates/thot-engine/src/execution/handlers/deliveries.rs)

Engine operation on `kvm-alpine` and `kvm-debian`.

```yaml
- id: transfer-script
  test: delivery/transfer
  requires: [{delivery: script}]
  parameters: {delivery: script}
```

## Input and ordering

The sole required parameter `delivery` is a declared logical ID. Use the same ID in the mandatory availability gate following [acquisition](delivery-acquire.md). Only one transfer per ID is allowed. Use this step for `input_mode: transfer`. Read-only share workflows expose the input during acquisition and should omit this step.

## Verification and output

The engine reopens the retained copy and checks its byte count and SHA-256 against acquisition metadata. A missing staging handle, missing metadata or changed digest prevents transfer. A live guest agent receives the stream with its expected length and digest. The earlier of the attempt deadline and `settings.runtime.transfer_timeout_seconds` (1–86,400, fallback 3,600) limits the transfer.

The `staged_file` output is a file in the current guest under `/work/.thot/inputs/<encoded-id>`. The engine chooses the destination. Consumers reference `{delivery: script}` and [Bash](bash-run.md) must require this transfer's node ID. Reuse the same guest input for subsequent invocations. Before standalone Bash consumes a cached guest path, the engine rechecks the retained delivery against its recorded size and digest. Host staging remains until release or cleanup.
