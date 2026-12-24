# ADR 0002: Userspace-First Execution and Disposable Sandbox Isolation

## Context

Student deliverables (archives, scripts, virtual machine disks) and instructor-authored tests execute untrusted or potentially destructive code. Meanwhile, delivery intake requires access to private professor credentials (such as Google Drive OAuth tokens), and virtualization backends sometimes require host privileges.

## Decision

1. Run all host-side target components under the professor's ordinary user account and use userspace virtualization/containers; privileged escalation is not part of the current target. Any future need requires a separate decision.
2. Execute student submissions inside disposable sandboxes (`kvm-alpine`, `kvm-debian`) managed by an in-sandbox agent (`thot-alpine-agent`) over authenticated VSOCK (with optional read-only virtiofs inputs). Sandbox networking is enabled by default; professors can restrict it by project or phase, and OVA import tests follow manifest instructions.
3. Keep external delivery credentials in trusted host-side storage (`0600`, outside projects and results) by default. Acquisition tests normally delegate downloads to the host-side Thot local agent through the engine; run-scoped acquired files are exposed through a configured shared folder or transferred by an explicit workflow test. Sandbox-side credential use is an opt-in platform capability and requires preflight authorization.

## Consequences

- **Positive**: Limits blast radius of malicious or buggy student code, leaves the professor's host clean after runs, and keeps credentials host-side in the default configuration.
- **Risk control**: The professor must explicitly authorize local-platform execution and sandbox-side credential use/transfer. Preflight derives these warnings from test and platform catalog metadata before execution becomes unattended.
- **Negative**: Requires host group setup (`kvm`, `libvirt`, `libvirt-qemu`) and careful boundary enforcement (e.g., opt-in virtiofs output requires OS quotas for strict in-run disk caps; legacy VirtualBox `extern/*` runs un-sandboxed as `thotd`).
