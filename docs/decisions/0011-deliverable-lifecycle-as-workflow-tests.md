# ADR 0011: Model Deliverable Acquisition and Release as Workflow Tests

## Context

The current codebase isolates submission retrieval inside `crates/thot-delivery` (`list`/`get` + `InputLease` staging inside the runner). While this abstracts local folders and Google Drive, treating delivery intake as a separate preliminary subsystem limits per-test selective acquisition, explicit deliverable-availability prerequisites in the test graph, and coordinated cleanup of multi-gigabyte deliverables across multiple tests or concurrent runs.

## Decision

In the target on-demand architecture, there is no separate delivery-agent subsystem. Acquiring, verifying, and releasing deliverables are operations modeled as **tests** in the project workflow:

1. Acquisition tests normally execute in the sandbox workflow but delegate credentialed downloads to the host-side Thot local agent through the engine. Credentials remain host-side by default. Acquired files use run-scoped staging separate from [instance originals](0015-instance-deliveries.md); later tests use a run-scoped folder share that is read-only from the guest when the platform requests sharing, or a separate transfer test stages the file. The acquisition test classifies missing submission vs source/platform failure and verifies integrity. Each acquisition implementation supplies timeout/retry defaults that the professor may override per test.
2. Consuming tests declare deliverable availability in `requires` / prerequisites.
3. A configured release test removes the verified host copy once its consumers finish. Otherwise the copy remains in per-student run staging until explicit run cleanup. Availability belongs to the run, student and assigned delivery. Preserve attempt history and professor-managed originals.
4. A platform may explicitly enable sandbox-side credential use for selected acquisition tests. The engine's preflight detects this from catalog metadata and requires professor authorization before execution can become unattended.

## Consequences

- **Positive**: Integrates lazy acquisition and prompt cleanup into one dependency scheduler, avoids downloading unneeded deliverables, and coordinates concurrent access cleanly.
- **Negative**: Requires bridging sandbox workflow nodes to host-side acquisition, managing shared-folder or explicit transfer staging, adding deliverable-availability prerequisites to project schemas, and maintaining compatibility with existing `delivery_agent` project configurations during transition. Optional sandbox-side credential use expands the guest threat boundary and requires risk-aware preflight authorization.
