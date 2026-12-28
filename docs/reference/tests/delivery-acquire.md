# `delivery/acquire`

[Tests reference and shared settings](../tests-reference.md) · [Implementation](../../../crates/thot-engine/src/execution/handlers/deliveries.rs)

Engine operation on `kvm-alpine` and `kvm-debian`.

```yaml
- id: acquire-script
  test: delivery/acquire
  parameters: {delivery: script}
```

## Input and staging

`delivery` is the only parameter and is required. Supply one declared logical delivery ID as text. For example, declare `script` under `deliveries` with `{kind: file}`. The group instance maps that ID to each student's source. A second acquisition of the same ID fails planning.

Local originals stay under the instance deliveries directory. For remote assignments configure the [delivery agent](../../guides/delivery-agents.md) and its credentials. The normal host path retains a run-specific staged copy. Guest credential mode requires explicit platform configuration and authorization. The delivery size setting `settings.delivery.max_bytes` accepts 1–68,719,476,736 bytes and falls back to 134,217,728. Raise it for large OVAs and allow enough acquisition time.

## Output and dependencies

The catalog output is `availability` (delivery). Successful acquisition records its attempt, size and SHA-256 for subsequent staging and release. Recovery verifies an unreleased retained copy before reuse. In share mode the engine also makes the file visible in the guest. In transfer mode follow with [transfer](delivery-transfer.md). Gate consumers with `requires: [{delivery: script}]`.

An available result yields exit 0. An unavailable acquisition result yields 1 with the reason on stderr. A missing assignment can end earlier with outcome `missing`. A timeout is recorded separately. `thot cancel` stops a download at once and removes the partial copy. With `retries`, Thot repeats the download only after a fault that can disappear by itself, such as a lost connection or a busy server. An unavailable file cannot satisfy the delivery gate.
