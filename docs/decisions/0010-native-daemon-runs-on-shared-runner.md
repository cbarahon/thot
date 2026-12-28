# ADR 0010: Execute `thotd` Native Sandbox Runs on the Shared Runner with Projections

**Status:** replaced. The `thotd` daemon was retired. [ADR 0014](0014-detached-run-supervision-and-recovery.md) describes how runs work now. Report views for students and export are a [future idea](../future-ideas.md).

## Context

`thotd` historically ran only legacy VirtualBox VM activity projects (`vm_activity_runs`). Adding HTTP API support for `SandboxProject` evaluations (`thot.dev/v2`–`v4`) risked duplicating execution logic or creating an incompatible translation layer into legacy VirtualBox activities.

## Decision

1. Expose `POST /api/v1/sandbox/runs`, `GET /api/v1/sandbox/runs/{run_id}`, and `GET /api/v1/sandbox/runs/{run_id}/artifacts/{sha256}` in `thotd`, executing runs in a blocking worker directly via the shared `thot-kvm-alpine::run_with_id` implementation.
2. Store daemon tracking records in a dedicated SQLite table (`native_sandbox_runs`), transitioning stale `queued`/`running` rows to `interrupted` on daemon restart.
3. Provide `instructor`, `student`, and `export` report projections (`?view=...` and `thot sandbox report --view ...`) without altering the signed full-evidence instructor run ZIP archive format.

## Consequences

- **Positive**: Guarantees identical parameter binding, staging, execution, and evidence semantics between `thot run` and `thotd`, while protecting sensitive host/instructor/student metadata in student and export views.
- **Negative**: `thotd` requires host KVM/libvirt access and writable runtime storage; `view` is a data projection rather than authentication/authorization, so `thotd` must still sit behind a trusted boundary.
