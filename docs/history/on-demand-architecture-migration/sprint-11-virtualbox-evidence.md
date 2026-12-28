# Sprint 11 — VirtualBox lifecycle and VM activity evidence

## Implemented

- Added a simulated workspace-to-UUID ownership record and explicit imported/running/stopped/destroyed state model. The mock management sink rejects commands for unowned UUIDs; duplicate workspace and UUID assignments are refused before a transition is issued.
- Added process-status normalization for successful tools, generic failures, deadlines and permission failures. Tool diagnostics remain a separate channel by design.
- Reworked `vm_start_time.py` to accept named `--vm_name`, `--url`, `--timeout_seconds` and `--output_dir` arguments. It measures HTTP readiness with a monotonic timer, records a bounded response and JSON observation, and makes no VM lifecycle calls. The project authoring example gates measurement on a separate successful start node; stop remains its own lifecycle node.
- Added the VirtualBox lifecycle reference, and explicitly marked the four operation IDs unavailable in the test index. The contract declarations remain migration inputs; no provider, executable, package registration, planner capability or deployment profile was added.

## Validation and remaining qualification

The in-process simulation covers unique ownership, UUID verification before management calls, start/stop/destroy state transitions, refusal to destroy a running VM, collision refusal, and status normalization. The Python probe was exercised against a synthetic local HTTP endpoint, including a not-ready timeout. `cargo test -p thot-test-modules --lib virtualbox_safety::tests` passed (3 tests); package Clippy with warnings denied, `cargo fmt --all -- --check`, Python bytecode compilation, contract JSON parsing and `git diff --check` passed.

No VirtualBox installation or isolated host boundary was qualified. The offered test host was not modified or used for hypervisor operations. All four VirtualBox operations remain unavailable. Sprint 12 must record the qualified Linux host, kernel, VirtualBox version, isolation configuration and cleanup logs before any provider can be enabled; libvirt qualification is not a substitute.
