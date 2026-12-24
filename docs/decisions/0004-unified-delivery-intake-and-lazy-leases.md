# ADR 0004: Unified Read-Only Delivery Intake and Lazy `InputLease` Staging

## Status Note

This ADR describes the currently implemented `crates/thot-delivery` intake contract. Under the target on-demand architecture (see [ADR 0011](0011-deliverable-lifecycle-as-workflow-tests.md) and the [Migration Plan](../on-demand-architecture-migration/migration-plan.md)), deliverable acquisition and release will evolve from a separate delivery-agent subsystem into explicit workflow tests integrated into the engine's dependency graph.

## Context

Student submissions may reside in local directories or external services like Google Drive, and individual deliverables (such as OVAs) can exceed 8–20 GiB. Pre-downloading every student's files before an evaluation starts wastes bandwidth and disk space and risks retaining large payloads across runs.

## Decision

1. Abstract submission sources behind a single read-only intake contract (`list()` and `get(name, destination)`) where assignments reference exact inventory names (optionally disambiguated by provider ID), keeping project definitions portable between local folders and Google Drive.
2. Stage only the deliverables required by eligible tests for the active student into content-addressed, SHA-256-verified `InputLease`s, and release/delete transient staged downloads once the student's tests finish (without deleting source deliverables).

## Consequences

- **Positive**: Avoids duplicating large submission payloads in runs, detects source tampering during transfer via SHA-256 verification, and bounds host disk usage to active student units.
- **Negative**: Requires coordination/locking if concurrent runs or tests share staged files, and currently relies on Drive/local sources remaining available if a run must be reproduced later.
