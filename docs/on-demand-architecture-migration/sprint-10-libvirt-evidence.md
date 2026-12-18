# Sprint 10 — libvirt lifecycle and boot artifacts evidence

## Implemented

- Routed `libvirt/start_vm` and `libvirt/stop_vm` through the owned-workspace loader and the existing lifecycle state machine. Added both IDs to the release package contract and Debian OVA screening assessment.
- Start is idempotent when already running and verifies the final running state. Stop recognizes off/crashed states, requests ACPI shutdown, waits up to 45 seconds, then force-stops only the manifest-verified domain and checks the final state.
- Switched the libvirt package to its registered multi-operation standalone CLI while retaining the no-selector SDK compatibility path. Import, lifecycle and boot-capture commands parse typed named arguments; boot capture receives `--output_dir`, and the agent collects the declared artifact manifest. Progress uses the optional progress descriptor.
- Aligned boot capture with its implementation: menu selection is optional and limited to 1–32; capture controls use their code defaults; diagnostic retention is limited to 56 frames. The contract now declares each optional JPEG slot at 512 KiB, alongside the bounded PNGs and required diagnostic trace.
- Updated the OVA assessment to run explicit start and stop steps before its cold-boot captures. Added lifecycle and command examples to the reference documentation.

## Validation and remaining qualification

Passed: `cargo test -p thot-test-modules --bin thot-test-libvirt` (30 tests), `cargo test -p thot-engine planning::tests::ova_example_compiles_its_native_workflow_and_result_bindings --lib`, libvirt-module Clippy with warnings denied, formatting, JSON checks and diff checks. Fake command closures exercise start/stop transitions, retry-safe already-on/off handling, force fallback, stuck-state rejection and ownership UUID mismatch. Contract tests confirm all 56 diagnostic frames are declared at the correct size.

No nested KVM guest was started. BIOS/EFI boot capture, actual artifact publication, interruption cleanup and full OVA screening remain open for host qualification. The supplied test host was not changed.
