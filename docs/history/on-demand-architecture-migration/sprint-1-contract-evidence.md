# Sprint 1 contract and planning evidence

The standalone registry covers 28 executable operation IDs. It records the package, entrypoint shape, provider candidates, capability, risks, parameter rules and artifacts. The installed catalog still provides the three delivery operations and the shipped SDK implementations. The standalone registry can validate explicit standalone catalog entries against those schemas. It grants no provider or package installation on its own.

| Source revision | Contract differences carried into the registry |
| --- | --- |
| Main `45d01b5` | `test/output_fixture` requires `size_bytes` in 1–65,011,712 and declares `fixture.bin`. The two statistics operations keep ordered test selectors and `JSONPath` retains its existing case. The network exclusion option uses `exclude_ports`. SSH drops the plaintext `pass` argument. |
| HandTime `6aa364e` | The HTTP and REST contracts keep lists for headers and assertions, structured bodies and queries, and bounded optional body and metadata files where declared. For `rest/request_from_result`, the planner binds `result_value` from a required predecessor. The legacy adapter read `source_test` and `value_selector` and passed a prior observation as SDK context. |
| On-demand `1426065` | Bash keeps ordered text arguments. Boot capture uses the executable limit of 32 menu positions and the current 16-frame artifact budget. The paired disk identity check still uses one shared row. Standalone disk source choices are validated independently of legacy installed schemas. |

The historical handlers, catalogs and test vectors remain reproducible at their source revisions. No handler was replaced in Sprint 1. Historical statuses and SDK diagnostics therefore remain usable for comparison during the individual operation ports. Retain the supplied Bash and OVA assessments for regression testing.

## Plan and runtime boundary

- `single_v1` and `multi_v1` select the standalone process interface independently of catalog and SDK request versions. Absence of the field selects the historical SDK ABI. Existing plan digests retain their original format.
- The planner freezes operation identity, flags, typed bindings, settings and declared outputs. Installed operation bytes are referenced by package, build and SHA-256. Project executables are frozen inline with a 1 MiB per-executable limit and verified by SHA-256 during recovery.
- File and directory bindings require a matching logical delivery and an earlier transfer or shared availability gate. Directory acquisition and transfer require later runtime support. File inputs continue to resolve to attempt-local paths in the engine.
- The reference vector covers spaces, UTF-8, empty values, leading dashes, switches, repeated values, booleans and compact structured data. The boot vector covers the operation prefix and output directory. The dependent REST fixture exercises defaults and the missing-result policy.
- Standalone plans can be validated locally. A run containing a standalone interface fails before guest allocation until standalone dispatch is enabled. Provider-specific guest and VM evidence remains in the later qualification sprints.

## Local evidence

Validation ran on Linux x86-64 with Rust 1.99.1. The workspace tests used local processes, temporary project trees and synthetic catalogs. The one ignored OVA smoke test requires a configured guest.

| Baseline | Synthetic observation |
| --- | --- |
| Main `45d01b5` | `statistics_cli` passed. For both selectors, values 2 and 8 yield count 2 and mean 5.0. The unmatched input increments `ignored_count` to 1. An output fixture request for 65,011,713 bytes emits SDK `invalid_request` with `size_bytes must be between 1 and 65011712`. An arbitrary temporary output root is rejected before the fixture handler. |
| HandTime `6aa364e` | The same statistics fixture passed. The direct REST binary reports `value_selector must select one nonempty identifier` for two matches, then `request resolves to a non-public address` for a single valid identifier and a loopback URL. Both errors were SDK events with process exit 0. No request reached a service. |
| On-demand `1426065` | The Bash handler source matched the unchanged handler built by the workspace suite. Its fixtures preserved literal ordered arguments, child status 75 and invalid UTF-8 bytes, and observed supervisor termination of descendants holding pipes. |

Historical statistics command from each baseline worktree: `cargo test --locked -p thot-test-modules --test statistics_cli`. Workspace validation used `make fmt`, `make lint` and `make test`. The workspace build used `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0` after the initial default test build exhausted disk space.
