# ADR 0003: Separate Observations from Assessment and Isolate Infrastructure Errors

**Status:** current, made more precise in December 2026. A test blocked by the student's own work, or that reaches its own time limit, now counts as not met instead of pending. See decisions [D3](../architecture-review-2026-12.md#d3-how-should-timeouts-be-graded) and [D17](../architecture-review-2026-12.md#d17-what-if-a-failed-test-blocks-the-next-one).

## Context

In automated grading, conflating test execution with grading criteria prevents reusing tests across rubrics, and conflating missing student submissions or host/network/tool failures with failed student work unfairly awards zero marks.

## Decision

1. **Neutral observations**: Tests collect factual observations (`exit_code`, `stdout`, `stderr`, artifacts) without deciding academic correctness. Checks, marks, rubrics, and grades interpret those observations separately.
2. **Strict failure taxonomy**: Missing student deliverables (e.g., `not_delivered`, `libvirt/import_ova` exit code `2`) and infrastructure/acquisition errors (`infrastructure_failure`, `infrastructure_pending`, `ModuleError::Infrastructure`) are classified separately from test assertions and must never silently convert into zero marks.

## Consequences

- **Positive**: Same test observations can drive multiple checks/rubrics, missing optional work can be marked inapplicable rather than failed, and operational faults (expired OAuth tokens, missing guest tools, OOM) trigger review/retry instead of wrong grades.
- **Negative**: Reporting and evaluation engines must explicitly track pending/inapplicable states alongside numeric scores, and automatic marks stay pending while `review: instructor` or `infrastructure_pending` items remain unresolved.
