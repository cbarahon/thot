# Sprint 4 project-defined external execution evidence

Sprint 4 started from `2ab56f1` on Linux x86-64. The external planner, sealed payload offer, guest digest verification and standalone process dispatch were already present. This change adds the v1 Alpine syntax/sum workflow, named-parameter script fixtures, assessment-owned output comparison, a NUL-delimited binding fixture and planner regression coverage for output directory encoding and host-side non-execution.

## Validation

| Check | Result |
| --- | --- |
| `make fmt` | Passed |
| `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 make lint` | Passed. Cargo reports the existing Alpine agent source is shared by the Alpine and Debian binary targets. |
| Focused external planner test | Passed. Verifies ordered flags, repeated arguments, leading-dash values, output directory injection, frozen executable digest, and that validation does not execute the host script. |
| Alpine syntax and sum fixtures | Passed directly with a synthetic student script. The sum fixture emitted `42`. |
| `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 make test` | Passed across the workspace. Privileged guest tests remain ignored by default. |

## Remaining acceptance work

The Sprint 4 exit is not complete. `ParameterKind::Directory` can be declared and bound by the planner, but delivery acquisition and guest staging currently handle regular files only. The reference documents this limitation. Add confined directory intake, bounded tree transfer, symlink rejection and an attempt-local read-only guest directory before claiming the staged-directory acceptance case. The Python-specific external launch, external ELF launch, missing-interpreter behavior, cancellation path and external-status-101 reporting also need dedicated acceptance cases. A real guest run remains scheduled for Sprint 12 by the migration plan.
