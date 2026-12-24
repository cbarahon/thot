# Sprint 4 project-defined external execution evidence

Sprint 4 started from `2ab56f1` on Linux x86-64. The external planner, sealed payload offer, guest digest verification and standalone process dispatch were already present. This change adds the v1 Alpine syntax, direct sum and former module-entrypoint workflow, named-parameter script fixtures, assessment-owned output comparisons, a NUL-delimited binding fixture, verified directory inputs and planner regression coverage for output directory encoding, recovery after project edits and host-side non-execution.

## Validation

| Check | Result |
| --- | --- |
| `make fmt` | Passed |
| `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 make lint` | Passed. Cargo reports the existing Alpine agent source is shared by the Alpine and Debian binary targets. |
| Focused external planner tests | Passed. Verify ordered flags, repeated arguments, leading-dash values, output directory injection, local directory delivery binding, frozen executable digest, recovery after source edits, and no host-side payload execution. |
| Directory intake and extraction | Passed. Local delivery tests verify deterministic archive digests, byte/file limits and link rejection. Guest tests verify archive digests, read-only extraction, quotas and unsafe entry rejection. |
| Directory transfer protocol | Passed. The engine sent a verified archive as bounded chunks, then requested guest extraction and checked the acknowledged destination and digest. |
| Isolated agent execution simulation | Passed in a private mount namespace. A shell payload verified argument boundaries and EOF stdin. A Python payload consumed a staged directory and emitted a verified artifact. A compiled ELF payload ran under an external operation. Missing interpreter produced a platform error, and external status 101 retained its raw stdout and exit code. |
| Cancellation cleanup | Passed. Dropping standalone supervision killed and reaped a process group with a background child. |
| Binding fixture | Passed through the guest-agent process simulation. The output preserves each ordered argument boundary, including a repeated value, an empty value, a space and a leading dash, matching the planner argv vectors. |
| Alpine migration fixtures | Passed directly with a synthetic student script. Syntax, direct sum and former module-entrypoint fixtures use named arguments; the sum fixture emitted `42`. |
| `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 make test` | Passed across the workspace. Two KVM-agent simulation tests remain ignored by default; the standalone process simulation above was run explicitly. |

Local Sprint 4 acceptance is complete. Directory-valued deliveries currently support local sources in transfer mode; Drive directory sources and artifact-to-input bindings remain separate limitations. Real KVM guest qualification remains scheduled for Sprint 12 by the migration plan.
