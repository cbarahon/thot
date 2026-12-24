# 006 · Prepare assessment instances from rosters and submissions

**Approved for implementation · 2026-12-20.** [ADR 0017](../decisions/0017-automated-instance-preparation.md) records the decision. The [configuration reference](../configuration.md#automated-instance-preparation) specifies the YAML and JSONPath forms.

## Goal and baseline

A professor should be able to supply a CSV, add submissions where needed, and assess a class without writing technical instance YAML. An instance identifies one use of a definition. A class can have separate regular and retake instances.

The previous workflow required an instance document before validation. The current CLI constructs a candidate from CSV for validation and publishes it for preparation and new runs. See the [qualification record](#user-test-qualification) for the evidence and remaining live tests.

## Professor workflow

```text
project.yaml
definition/assessment.yaml
sources.yaml                         optional shared catalogue
instances/IABD2026/
    students.csv                     roster and all extra properties
    deliveries/                      optional local originals
    sources.yaml                     optional source overrides
    overrides.yaml                   optional recorded corrections
    instance.yaml                    generated, reviewable output
runs/                                historical snapshots and evidence
grades/
```

```sh
thot instance list
thot instance prepare --instance IABD2026 --dry-run
thot instance prepare --instance IABD2026
thot instance show --instance IABD2026
thot instance review --instance IABD2026
thot validate --instance IABD2026
thot run --instance IABD2026
thot report --instance IABD2026
```

Only preparation is needed to generate the file. A fresh run may prepare automatically. Resolve explicit selection first, then the enclosing instance directory, then a single candidate. Preserve explicit project selection. Reports select a saved run belonging to the requested instance. A conflicting run ID is an error.

| Assessment inputs | Preparation behavior |
| --- | --- |
| Roster with URLs or other properties only | Import all students. Skip inventory, Drive authentication and file warnings when no deliveries are declared |
| Local work | Recursively inventory the selected instance's `deliveries/` without following symlinks. Resolve nested paths and declared file or directory roles |
| Drive work | Inventory supported files in the configured folder with existing read-only consent. Store provider identifiers. Acquire bytes lazily during execution |
| Mixed | Merge project and instance source catalogues by source ID. Combine local, remote and CSV information per student and role |
| Explicit CSV references | Allow an optional source setting `reference_column` for one declared delivery role. Verify the cell against that source's inventory. Also preserve the column as a student property |

Resolve student ID and name before matching. Apply manual overrides first, then verified explicit references, unique exact ID, unique exact email, unique normalized full name and finally suggestions for review. Respect role, extension and source constraints at every step. An invalid explicit reference requires review. Never silently fall back to a weaker guess. Keep each inventoried file once, including filtered, unclassified, unmatched and competing candidates. Leave unresolved assignments blank with reasons. Account for missing roles separately.

```sh
thot instance set --instance IABD2026 --student s03 --property api_ip --value https://api.example.org
thot instance assign --instance IABD2026 --student s07 --delivery ova --file machine.ova
```

Persist corrections in `overrides.yaml` keyed by student ID, then `properties` or `deliveries`. A delivery correction identifies source and locator. Require source selection for ambiguous names. Preserve corrections across preparation, flag orphaned overrides and show conflicts before replacement.

For example, the commands above could produce the following `overrides.yaml` when the local source is `submissions`.

```yaml
schema_version: thot.instance-overrides/v1
students:
  s03:
    properties:
      api_ip: https://api.example.org
  s07:
    deliveries:
      ova:
        source: submissions
        locator: file:machine.ova
```

## Student context and qualification case

Use a synthetic roster with the same shape as RoomBook. Never commit real student rows or deployment addresses.

```csv
Nom,Cognoms,Adreça electrònica,web_ip,api_ip
Alex,Example,alex@example.org,https://web.example.org,https://api.example.org/prod
```

Import every non-identity column by its exact header. No property declarations or renaming in `assessment.yaml`. Derive required inputs from the consumers and their parameter contracts. A new unused column still appears in the generated instance. Use `$.student.properties.web_ip` for the five HTTP nodes and `$.student.properties.api_ip` for the eleven REST nodes. The simple aliases `$.student.web_ip` and `$.student.api_ip` also work. Test and evaluation parameters resolve against the same student's frozen record. See [CSV and student JSONPath](../configuration.md#csv-and-student-jsonpath) for typed comparisons, escaping and missing values.

For the 18-row acceptance fixture, expect 15 frontend values and 14 API values. Report 14 ready, one frontend-only and three missing both. Keep all 18 students. The frontend-only student runs the five frontend tests. The three without endpoints issue no requests. Missing endpoints never borrow another student's destination. No missing-file warnings apply. Report availability separately from actual test outcomes. Additional fixtures cover API-only students, invalid URLs and repeated destinations on tests that mutate shared state.

## Implementation sprints

Paths are repository-relative. Files marked **new** are proposed. Each sprint includes regression tests and requires the previous sprint unless a narrower dependency is stated.

### Sprint 1 · Discovery, terminology and backward compatibility

**Implementation status** — The CLI and resolver select explicit, enclosing or unique instances across prepared and CSV-only directories. The report reader filters saved runs independently.

- `crates/thot-core/src/on_demand/mod.rs` and `yaml.rs` in that directory — split discovery and selection from document loading. Enumerate prepared and CSV-only candidates under confined paths. Normalize v1 and v2 IDs internally. Reject mismatches, conflicting aliases and unsupported schemas.
- `apps/thot-cli/src/main.rs`, `jobs.rs`, `deliveries.rs`, `assignments.rs` and **new** `apps/thot-cli/src/instance.rs` — share selection parsing, implement `instance list`, retain positional and `--group` compatibility and explain missing inputs.
- `crates/thot-reporting/src/lib.rs`, `saved.rs` and `crates/thot-engine/src/control/mod.rs` — propagate selection without reinterpreting historical run IDs or silently switching instances. Keep legacy serialized run fields readable.
- **Exit** — test discovery from root and nested paths, zero/one/many candidates, CSV-only instances, symlink escapes, alias conflicts and reports against v1 history in core tests and `crates/thot-reporting/tests/saved_run.rs`.

### Sprint 2 · CSV import and preparation without files

**Implementation status** — Roster import and matching share a CSV parser. Blank extras retain their exact keys with null values. Candidate validation checks identity, role, source and assignment data before writing.

- `crates/thot-core/Cargo.toml`, `Cargo.lock`, **new** `crates/thot-core/src/on_demand/roster.rs` and its module export — use a CSV reader supporting BOM, delimiters, quoting and multiline fields. Separate normalized identity matching from exact property keys. Preserve strings, empty cells and all extra columns. Reject structural errors before publishing.
- `apps/thot-cli/src/deliveries.rs` — replace its private roster parser and identity-only serializer with the shared importer. Preserve existing identity aliases, email fallback and legacy project roster handling.
- **New** `crates/thot-engine/src/instance.rs`, `crates/thot-engine/src/lib.rs`, `planning/inputs.rs` and the CLI instance module — build a candidate in memory, retain arbitrary properties, implement prepare, dry-run and show. Write a new validated v2 file atomically. Defer replacement of existing files until sprint 5. Skip inventory entirely for assessments without delivery roles.
- **Exit** — generate an instance from CSV alone. Round-trip Catalan headers, Unicode, dots, spaces, leading zeros, quotes, empty cells and selector-like values. Test collisions and duplicate IDs. Dry-run leaves the project unchanged. A missing CSV never erases a manual instance.

### Sprint 3 · Shared JSONPath for execution and evaluation

**Implementation status** — Workflow and evaluation use the same property selector parser. The planner checks header existence. Execution resolves typed data from one frozen student before dispatch. Invalid or missing inputs leave affected checks pending. JSON comparisons, exit code expectations and formula marks can reference properties.

- **New** `crates/thot-core/src/on_demand/student.rs` and its sibling `mod.rs` — define the exact-key student context, parsed selectors, alias precedence, literal escape, cardinality and conversion diagnostics. Validate header availability across the roster separately from per-row availability.
- `crates/thot-engine/src/planning/{inputs,workflow,mod}.rs`, `execution.rs` and `execution/scheduler_tests.rs` — remove the application-specific allowlist, compile typed student bindings, freeze values and resolve only the current student's inputs. Validate final operation arguments. Propagate unavailability only to dependent work. Keep delivery and prior-result bindings separate.
- `crates/thot-engine/src/planning/evaluation.rs`, `grading.rs`, `grading/tests.rs`, `sandbox_repository/on_demand.rs` and `crates/thot-core/src/run_files.rs` — compile student operands for checks and formula marks. Implement scalar observation comparisons. Include inputs in execution identity and rules in evaluation identity. Read frozen values for grading and reject incompatible reevaluation. Keep legacy snapshots readable.
- `apps/thot-test-modules/src/{http,rest}.rs` — qualify origin-safe stage joining for student URL bindings, preserving existing literal URL behavior, redirect restrictions, host checks and DNS pinning. Test with injected transports.
- **Exit** — in `crates/thot-engine/src/planning/tests.rs` and grading tests, prove two students with identical observations and different expected values can score differently. Cover quoted keys, unknown headers, absent cells, type errors, literal escaping, unsafe origins, stage paths, legacy Handtime and regrading after roster edits. No CSV data becomes executable syntax.

### Sprint 4 · Local, Drive and mixed delivery matching

**Implementation status** — Preparation builds local and Drive matches in memory, retains unresolved reasons and verifies explicit references. Local directory roles select child directories. Offline validation skips Drive inventory and reports the limitation.

- `apps/thot-cli/src/deliveries.rs`, `deliveries/matching.rs`, `crates/thot-delivery/src/{lib,confined,drive}.rs` and **new** `crates/thot-delivery/src/matching.rs` — extract reusable inventory and matching from the CLI. Keep provider-specific listing separate from deterministic candidate ranking. Retain list/get and compatibility behavior for `deliveries guess`.
- `crates/thot-engine/src/instance.rs`, `planning/inputs.rs` and `crates/thot-core/src/on_demand/mod.rs` — resolve per-instance source settings, default local roots, role filters and explicit CSV references. Emit source identities, assignments and review reasons. Preserve acquisition boundaries.
- **Exit** — use nested local fixtures and a mocked Drive catalogue. Test duplicate filenames, missing roles, same-name students, competing files, multiple roles, invalid references, filtered files and inaccessible sources. Verify inventory never downloads work. Source failures must remain distinguishable from absent submissions.

### Sprint 5 · Review, overrides and safe refresh

**Implementation status** — Preparation checks the managed digest under a writer lock. It applies corrections before publishing, backs up changed YAML and journals the next state for recovery. Automatic launch stops before removing students. Preview reads local inventory without writing or starting OAuth.

- `apps/thot-cli/src/{instance,assignments,deliveries}.rs` — implement review, assign and set. Show readiness, inventory totals, unresolved rows and a change preview. Preserve the existing explicit import path.
- `crates/thot-engine/src/instance.rs` and **new** `crates/thot-core/src/on_demand/overrides.rs` — validate stable corrections, layer them over imports and matching, and record input and output digests for change detection. Detect manual changes or unmanaged files before overwriting. Offer migration to overrides or stop with a diff.
- Use an instance lock, recheck inputs under lock, skip identical writes, back up changed output with a unique timestamp and publish by same-directory atomic rename with durable flushes. Keep generated files and backups private. Never remove originals. Preview must not persist inventory, overrides or credentials.
- **Exit** — verify repeat preparation, added and removed students, changed source inventories, stale corrections, concurrent writers, interrupted writes and backup recovery. Ambiguous matches survive refresh until explicitly resolved.

### Sprint 6 · Launch integration and qualification

**Implementation status** — Implemented for user testing. Validation and planning compile in-memory candidates. Launch prepares before compilation and preserves authorization. Review summarizes missing inputs. Saved reports show unavailable inputs separately from failed observations. See the evidence below.

- `apps/thot-cli/src/{main,jobs,instance}.rs`, `jobs/authorization.rs`, `crates/thot-engine/src/control/{agent,engine}.rs` and `planning/mod.rs` — use the same compiler for read-only validation and launch. Report unavailable remote checks when inventory cannot be inspected without consent. Auto-prepare missing or safely refreshable generated instances before freezing a new run. Stop on destructive conflicts. Keep authorization bound to the final plan. Resume, reporting and saved-evidence grading must never regenerate inputs.
- `crates/thot-reporting/src/{projection,tables,saved}.rs` and `tests/saved_run.rs` — expose missing inputs and reasons separately from failed checks without printing unused properties. Preserve one row per student and the existing grade contract.
- `examples/roombook/definition/assessment.yaml`, **new** `examples/roombook/instances/demo/students.csv`, the demo `instance.yaml` and README — migrate both origins together, using synthetic data. Exercise Bash local deliveries, Handtime compatibility and OVA/Drive fixtures. Use disposable isolated endpoints for booking writes with explicit approval and fresh data.
- `apps/thot-cli/README.md`, `docs/guides/{professor,creating_project,delivery-agents}.md`, `docs/{configuration,development-and-operations}.md` and `docs/on-demand-architecture-migration/tracking.md` — publish verified commands, upgrade and rollback instructions, evidence and known gaps. Remove pending labels only after qualification.
- **Exit** — run `make fmt`, `make lint`, `make test` and CLI integration tests from CSV through report in **new** `apps/thot-cli/tests/instance_flow.rs`. Verify the 18-row matrix, unchanged historical grades, no writes during validation, no student requests during preparation and no implicit approval. Record actual provider and Drive qualification separately from mocked tests. Restore backups and exercise a v1 project before release.

## User test qualification

The local workspace passed formatting, Clippy and the workspace suite with
320 tests passed and five host-dependent tests ignored. The test build used
`CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 make test`. Fixtures cover
CSV-only preview, nested selection, manual edit refusal, interrupted publication,
backup contents, explicit references, frozen input types, Handtime, OVA planning,
mocked Drive and historical reports.

On `thot-poc-test.lan` the candidate CLI validated the CSV-only RoomBook
project without creating files in the instance directory. The v1 Bash example
also validated. The synthetic RoomBook plan has 18 students and 16 nodes.
The release CLI also validated a private copy of the instructor roster against the updated definition and reproduced the 14/1/3 readiness counts. Validation and dry-run left the instance CSV-only. The binding test resolved 16 nodes for each of 14 students, five for one,
and zero for three. This measures eligibility before network requests.

An isolated agent and matching engine used the installed guest assets and
a private catalog for Bash run `run_20261220_215609_832`. All five nested
files matched. The KVM run completed 25 attempts and the CSV report returned
10, 9, 5, 8 and 0. The private runtime lacked the user systemd bus at agent
shutdown. No guest remained active. The release CLI independently read the completed run and reproduced all five grades. The packaged host and static guest binaries passed catalog generation and verification. Both archive and installer checksums passed on the test host. The run exercised direct agent launch.
Normal systemd startup and shutdown with the new distribution remain a user
test. Live Drive consent, a full OVA guest and approved RoomBook booking
writes on fresh disposable endpoints also remain open. No student service
was contacted for qualification.

See the [professor workflow](../guides/professor.md) and
[upgrade and rollback instructions](../development-and-operations.md#upgrading-and-rolling-back-generated-instances).
