# ADR 0014: Detached Run Supervision and Recovery

## Status

Target Architecture

## Context

Assessments may last hours or days and should continue after the launching CLI/Web UI exits. Reboot recovery should be possible without a permanently running system service. Risk approval must be obtained before execution becomes unattended.

## Decision

1. A user-level `thot local agent` systemd service launches the engine as an unprivileged background process. The engine is the controller and supervisor of each assessment; the agent manages process lifetime and reboot recovery.
2. The CLI/Web UI starts the agent and waits for confirmation that the engine started. It polls engine status through the local REST API. If status requests risk authorization, the UI presents the warning and sends the professor's approval; the engine continues and reports `running`. If approval is not received before a configured timeout, the engine records an error and cancels. Startup/validation errors and cancellation are returned to the UI.
3. Once status is `running`, the launcher may exit. A later client can reconnect through the local API to inspect status or request cancellation.
4. Thot enables/disables its own user service at boot as work requires, but never changes systemd lingering. The professor enables lingering separately when user services should start at boot without login. The operations manual explains lingering and its effect.
5. On agent startup, first search for a live engine and query its status, including project location and run identity. Reconnect if found, avoiding a duplicate. If none remains, reconcile persisted state and owned resources, then resume at a safe test boundary by repeating an interrupted test from its beginning.
6. Thot internal tests must be idempotent; professors are responsible for idempotency of `extern/*` tests, which Thot cannot guarantee.
7. Only one assessment process may run per professor account on a host. A second launch reports the current process/project and how to inspect, cancel, or wait.
8. At completion, the engine sends a durable completion notification and exits after agent acknowledgment. The agent disables its boot-time activation and exits successfully; configure the unit to restart after failures within a configurable budget of five automatic restart attempts by default, so completed work is not restarted while a crashed agent can recover.
9. Local components authenticate at the OS user boundary: restrict REST to loopback and use a per-run random bearer token in a mode-`0600` runtime file. The Web backend keeps the token server-side. No custom identity protocol is required.

## Consequences

- **Positive**: UI and terminal lifetime are decoupled from runs; user-scoped supervision supports detached work and optional reboot recovery; engine remains the run controller.
- **Negative**: Requires checkpoints, single-run locking, safe process discovery, service enablement cleanup, and retry-safe tests. Lingering remains a professor-managed setting. Same-user malware is not isolated by socket permissions or a user-owned token.
- The [closed implementation policies](../architecture-questions.md#closed-implementation-policies) define the target protocol and lifecycle.
