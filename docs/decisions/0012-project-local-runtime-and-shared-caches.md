# ADR 0012: Project-Local Runtime Storage and Shared User Caches

## Context

Currently, `kvm-alpine` and `kvm-debian` store base images, prepared baselines, and per-student overlays in shared system directories (`/var/lib/libvirt/images/thot-kvm-*`) requiring `libvirt-qemu` group permissions, while VirtualBox operations use a systemd socket-activated HTTP service (`thot-virtualbox-agent`). Storing project-specific VM disks outside the project complicates cleanup and portability, whereas duplicating base OS images inside every project wastes disk space.

## Decision

1. **Project-local runtime artifacts**: Store all project-specific VM definitions, writable disks/overlays, container writable layers, temporary files, and resource manifests under the owning run directory (`runs/<run-id>/runtime/`), with ephemeral OS sockets/locks in `$XDG_RUNTIME_DIR`.
2. **Shared user-owned caches (`~/.cache/thot/`)**: Store reusable immutable assets (base OS images, container images, downloaded package caches, native module caches) in a versioned, fingerprinted user-owned cache keyed by artifact/version, source digest, platform/architecture, and relevant preparation/dependency configuration. Build entries in temporary paths, publish atomically, validate before reuse, lock per key, quarantine/rebuild corrupt entries, and lease entries for active runs. Initially do not evict automatically; explicit inspection/cleanup removes only unreferenced entries after stale leases are reconciled.
3. **No privileged escalation in the initial target**: Run host-side components as the professor and platform work in user-space or sandboxed environments. Do not run the engine as root or implicitly grant hypervisor/container socket access. If an actual need for host privilege arises, make a separate decision before implementing it.

Credential-bearing prepared templates use a separate private cache namespace scoped to the professor account and project. See [ADR 0013](0013-acquisition-boundary-and-risk-authorization.md).

## Consequences

- **Positive**: Archiving or deleting a project cleanly removes all project-owned artifacts (once manifest-verified), shared base images are never duplicated per project, and host privilege exposure is minimized.
- **Negative**: Requires adapting `thot-kvm-alpine` storage roots, introducing unified resource manifests across providers, adapting `thot-virtualbox-agent` to on-demand invocation, validating user-scoped libvirt/rootless container capabilities on target Linux hosts, and implementing cache locking, leases, integrity checks, and explicit cleanup.
