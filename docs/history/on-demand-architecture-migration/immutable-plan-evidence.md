# Immutable plan compilation evidence

Step 2 was exercised on 2026-12-12 with the Bash division fixture and release version 0.1.75.

The engine planner and CLI share project discovery, YAML composition, profile selection, effective settings, installed operation contracts, assignment freezing, workflow validation and grading validation. The plan carries schema `thot.plan/v1`, configuration origins, image identity, executable hashes and resolved risks. Its digest is SHA-256 over deterministic JSON. Acquisition records future input digests independently.

## Verification

Six focused Rust tests cover offline/startup digest agreement, parent discovery, explicit group selection with an invalid unselected group, invalid nearest markers, duplicate roster and evaluation references, traversal, missing profile, stale executable bytes, forward prerequisites, malformed regexes, excessive rubric weights, precedence and origins, aliases, duplicate YAML keys, include cycles, catalog versions, duplicate operation IDs and incompatible capabilities.

On Debian 13.7 host `thot-ondemand.lan`, the built CLI and generated schema 1 catalogs were installed into the documented configuration locations. The fixture resolved five students and five ordered nodes. These commands produced identical effective YAML and matching plan digest `e7c71ca7fde3436af7c62d84661cb9c054ca69a11cdc3d4b4bfbe2d7891ee2b7`.

```sh
thot validate
thot config show --effective > offline.yaml
thot run --plan > startup.yaml
cmp offline.yaml startup.yaml
```

The pinned Alpine 3.24.1 cloud image was downloaded on the test host and verified against the profile's full SHA-512. QEMU reported a 200 MiB virtual disk. Release defaults reserve 8 GiB for guest preparation and runtime.

`make fmt`, shell syntax checking and Python compilation passed. The CLI, guest agent and native Bash binary built successfully. Workspace `make test` remains blocked by pre-existing libvirt module dependency errors. Workspace `make lint` encounters existing Clippy errors in engine VM activity code. All 73 core and engine library tests pass, including the six focused compiler tests. Release catalog generation, verification and rejection of changed executable bytes also pass.

The native Bash package establishes a concrete catalog identity using the existing SDK text ABI. Binary-safe observation transport and configurable capture limits remain tracked under B02. End-to-end dispatch, authorization and guest execution remain assigned to later migration steps.
