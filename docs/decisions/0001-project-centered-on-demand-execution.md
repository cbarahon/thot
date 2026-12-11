# ADR 0001: Project-Centred File Storage and On-Demand Engine Execution

## Context

Thot runs primarily on a professor's workstation for occasional assessment activities rather than as a continuously operating multi-tenant SaaS platform. Requiring a permanently running daemon or storing authoritative state inside an opaque database complicates installation, backup, inspection, and long-term archival.

## Decision

1. Treat the **project directory** as the authoritative, file-based source of truth for assessment definitions, group instances, deliverable references, and immutable run snapshots/expedients. Any internal database (such as SQLite in `thotd`) is a secondary index/projection.
2. Adopt an **on-demand execution model** where frontends start the user-level Thot local agent service, which launches and supervises a short-lived engine for each assessment. The user service is started on demand and supports detached work/reboot recovery; it is not a permanently running system service and never changes systemd lingering. Independent tools inspect project files without running an assessment engine. See [ADR 0014](0014-detached-run-supervision-and-recovery.md).

## Consequences

- **Positive**: Projects are portable across hosts, trivially backed up with filesystem tools, inspectable with standard text/image tools, and consume zero idle engine resources between runs.
- **Negative**: Long-running assessments require the user-level supervisor, atomic checkpoints, reattachment, and crash recovery; reboot recovery requires professor-configured lingering.
