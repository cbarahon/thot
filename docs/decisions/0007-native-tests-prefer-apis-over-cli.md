# ADR 0007: Native Test Modules Prefer Library APIs Over CLI Wrappers

**Status:** current. It is a guideline for new internal tests; `qemu-img`, `virsh` and similar programs are still used where a library is not practical.

## Context

Several native test modules invoke external command-line utilities (`virt-filesystems`, `virt-inspector`, `guestfish`) and parse their text/CSV/XML output, coupling module reliability to CLI flag semantics and output formatting across distributions.

## Decision

Native test modules should use Rust implementations and direct library APIs rather than spawning CLI subprocesses and parsing their output whenever practical. Subprocess CLI invocation remains acceptable only when wrapping a library API would introduce disproportionate complexity or maintenance cost (which should be documented in the operation's notes).

## Consequences

- **Positive**: Avoids fragile CLI output parsing, improves structured error classification, and reduces subtle distribution-specific flag mismatches (such as `-a` vs. `--format` argument ordering).
- **Negative**: Introducing C library FFI bindings (such as `libguestfs` C APIs) requires evaluating crate maintenance and still depends on the underlying native library and appliance inside the guest.
