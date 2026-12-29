# ADR 0002: Userspace-First Execution and Disposable Sandbox Isolation

**Status:** current. Corrected in December 2026: the network is off unless requested, the local platform gives a warning and can install packages ([ADR 0019](0019-local-platform.md)), and copying Google credentials to the sandbox is a [future idea](../future-ideas.md).

## Context

Student deliverables (archives, scripts, virtual machine disks) and instructor-authored tests execute untrusted or potentially destructive code. Meanwhile, delivery intake requires access to private professor credentials (such as Google Drive OAuth tokens), and virtualization backends sometimes require host privileges.

## Decision

1. Run all host-side target components under the professor's ordinary user account and use userspace virtualization/containers; privileged escalation is not part of the current target. Any future need requires a separate decision. There is one exception: on the local platform, Thot can install missing packages with `sudo`, after the professor confirms it. See [ADR 0019](0019-local-platform.md).
2. Execute student submissions inside disposable sandboxes (`kvm-alpine`, `kvm-debian`) managed by an in-sandbox agent (`thot-alpine-agent`) over authenticated VSOCK (with optional read-only virtiofs inputs). The `local` platform has no sandbox, and is only for tests that do not run student programs or for a Thot that is already inside a VM. A virtual machine has no network unless the assessment asks for it.
3. Keep external delivery credentials in trusted host-side storage (`0600`, outside projects and results) by default. Acquisition tests normally delegate downloads to the host-side Thot local agent through the engine; run-scoped acquired files are exposed through a configured shared folder or transferred by an explicit workflow test. Credentials are not copied to the sandbox.

## Consequences

- **Positive**: Limits blast radius of malicious or buggy student code, leaves the professor's host clean after runs, and keeps credentials host-side in the default configuration.
- **Risk control**: Before a run starts, the professor approves the network access and the SSH credentials that its tests use. The local platform shows a warning on each use instead. See [ADR 0013](0013-acquisition-boundary-and-risk-authorization.md).
- **Negative**: The professor's account needs access to `/dev/kvm` and `/dev/vhost-vsock`.
