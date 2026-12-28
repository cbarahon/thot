# ADR 0009: Automated Boot Capture and Deferred `from_result` Parameter Binding

**Status:** current. The project format named here (`thot.dev/v4`) was replaced by [`thot.assessment/v1`](../configuration.md); `from_result` and `libvirt/boot_capture` work in it.

## Context

Evaluating multiboot student OVAs (Arch, Windows, optional Alpine) requires (1) driving pre-import targeted OS probes from dynamically discovered partition numbers without writing custom cross-test hacks, and (2) reliably capturing the boot menu and post-selection OS screens without modifying the imported base disks.

## Decision

1. **Deferred result bindings (`from_result` in `thot.dev/v4`)**: Allow test parameters (value types only, not file paths) to extract fields (`stdout`, `stderr`, `exit_code`) from earlier tests in the same platform/student run using JSONPath or regex. When there is no match, the test runs without that parameter and checks judge its result. (Updated in December 2026: originally, `on_missing: skip` skipped the test.)
2. **Automated boot capture (`libvirt/boot_capture`, Alternative B)**: For each requested menu position (`boot_option`), create a transient domain with fresh `qcow2` overlays and fresh OVMF variable copies over the immutable imported disks, detect boot menus via framebuffer OCR (Tesseract) or serial output, send calibrated navigation keys, and capture screenshots (`menu.png`, `selected-highlight.png`, `post-selection.png`, `last-frame.png`) for instructor review.

## Consequences

- **Positive**: Eliminates redundant per-OS logic in tests, preserves immutable base disks across boot attempts, and gives instructors verifiable visual evidence for manual OS landmark verdicts.
- **Negative**: Framebuffer menu detection depends on Tesseract OCR packages in the guest baseline; ambiguous/hidden menus or missing OCR leave selection unobserved and require human review.
