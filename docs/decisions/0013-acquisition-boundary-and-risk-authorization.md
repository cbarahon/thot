# ADR 0013: Host-Brokered Acquisition and Preflight Risk Authorization

## Status

Target Architecture

## Context

Acquisition is part of the assessment workflow, but external provider credentials belong to the professor's host-side Thot installation by default. Some acquired submissions are multi-gigabyte files, so requiring a second complete host-side copy or unnecessary transfer can consume substantial workstation storage and time. Some projects may also prefer guest-side acquisition for convenience and accept its additional credential exposure risk.

The engine must identify sensitive operations before assessment execution becomes unattended and give the professor a chance to authorize them. Risk declarations need to come from test and platform metadata rather than relying on informal descriptions.

## Decision

1. Acquisition tests normally participate in the sandbox workflow but delegate credentialed downloading to the host-side Thot local agent through the engine. Provider credentials remain host-side by default; the guest receives only the acquired file.
2. Acquired files are staged in run-scoped host storage. If a platform needs folder sharing, later tests access a run-scoped share that is read-only from the guest. Otherwise, the project configures a transfer test to stage the file into the sandbox. Transfer and shared access are subject to integrity verification and run-scoped ownership/cleanup.
3. With platform opt-in and explicit per-run approval, the privileged platform agent receives the professor-acquired raw token in a private prepared template. Every student clone inherits it. Templates can be reused across runs within the same project and account and retain the token until explicit cache cleanup. Preflight explains this on creation and reuse. Provider revocation is separate.
4. Before assessment execution begins, the engine validates the resolved plan and uses test-catalog and platform-catalog metadata to identify risky operations. It notifies the professor and requires explicit per-run authorization, either interactively or through a launch-command pre-authorization, before the run can become unattended. The approved plan is frozen for the run.
5. The initial operations requiring explicit authorization are running the local platform and sandbox-side credential use/transfer.

## Consequences

- **Positive**: Credentials stay host-side in the default path; large files can be shared from run-scoped host staging where supported; otherwise transfer is an explicit workflow step. Guest-side acquisition remains available when its convenience justifies the accepted risk.
- **Negative**: The engine must coordinate workflow tests with a host-side broker, platform file sharing, and explicit transfer operations. Preflight and risk catalogs become part of the authorization boundary and require trustworthy metadata and clear approval records.
- The [closed implementation policies](../architecture-questions.md#closed-implementation-policies) define the target protocol and lifecycle.
