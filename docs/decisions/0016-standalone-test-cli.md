# ADR 0016 — Standalone test executables

**Status:** current and implemented: all packaged operations use this interface. This decision applies to internal and external executable tests. Engine-owned delivery steps retain their workflow contracts.

## Decision

Use the [standalone test CLI](../reference/tests-reference.md#standalone-cli-contract) for both kinds of executable. The engine resolves bindings, owns student and attempt identity and selects a verified implementation. The agent passes ordered short flags and named argument pairs, retains stdin for future data, supervises the process tree and captures raw output. Artifact-producing programs receive a caller-supplied output directory. Progress may use an optional separate descriptor. Tests require no Thot-specific context. Rust and SDK helpers are optional.

The [exit-code table](../reference/tests-reference.md#exit-codes) is binding for internal tests and advisory for external programs. Code 115 means that the test itself crashed, for internal and external programs. Internal tests return it through a shared guard around their main function. Keep launcher failures, test exits, observed child exits and academic judgments distinct. Apply [ADR 0003](0003-separate-observation-from-assessment.md) when evidence is unavailable. [ADR 0007](0007-native-tests-prefer-apis-over-cli.md) still governs how a test implements its measurement internally.

## Migration

1. Version the process contract independently of project and observation schemas. Record the selected interface, executable digest, parameter and flag declarations, operation selector and artifact limits in the frozen plan. Keep existing SDK modules on their declared interface during migration. Reject unsupported combinations before allocation. Never infer the interface by retrying an executable with different arguments.
2. Add planner validation, external executable freezing, guest dispatch, direct stream capture and artifact verification. Preserve isolation, identity checks and input integrity inside the agent. Store runner status independently of any child status exposed to existing checks. Keep historical evidence interpretable under its original contract.
3. Migrate each operation with standalone and guest fixtures. Compare arguments, observations, resource limits, artifact digests, cancellation, recovery and grading. Verify empty and option-like values, missing dependencies, external code collisions and a submitted script exiting 101. Retire the earlier interface only after supported deployments and recovery paths have migrated.

## Consequences

Instructors can reproduce measurements outside Thot using the same executable and documented dependencies. The agent assumes responsibility for capture and manifest creation previously handled by modules. Bash, the packaged output fixture and project executables use standalone dispatch. Earlier binaries and frozen plans retain the SDK protocol.
