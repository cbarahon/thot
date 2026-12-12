# Step 7 evaluation and inspection evidence

Recorded on 2026-12-12 for G01–G03. See the commit adding this record. Recovery, distribution retirement and the final cold/warm release gate remain assigned to step 8.

## Stored evaluation contract

The engine evaluates the frozen plan's predicates and scoring rules after execution, using only committed student attempts and stream references. It selects the latest attempt of each logical test. Orphan stream files do not become observations. Status checks compare the recorded integer exit status. Regex checks verify the selected stream's path, size and SHA-256, require its complete UTF-8 bytes and then apply the compiled pattern. No guest or installed test executable is needed for evaluation.

Checks store `0` or `1`, their state, reasons and evidence references identifying the test, attempt, outcome, status and selected stream metadata. Missing files, digest mismatch, invalid required text, relevant truncation, timeout and operational failures hold affected results pending. A complete exit status can resolve independently of a stream fault. A nonzero child status and a complete syntax diagnostic remain gradable observations. Pending takes precedence over a known mismatch when a check selects multiple observations.

Confirmed absence propagates through the frozen prerequisite graph as `missing_submission`. The student record also retains the missing logical delivery ID. Unavailable sources remain operational pending. Aggregation propagates operational pending before missing-work policy. The compiler continues to support the first use case's null missing-work policy and reject numerical overrides before dispatch.

The rubric multiplies each Boolean check by its criterion's point weight and sums those points. Grade calculation normalizes every rubric by its own scale, computes the weighted average and applies the grade scale. The implementation reuses the existing numeric sum and weighted-average calculation primitive after making the units explicit. It does not round or clamp. Tests also cover unequal rubric scales and a fractional grade.

The engine sends evaluation commits through the local agent before publishing terminal run state. The agent atomically stores the `thot.evaluation/v1` record in each expedient's `evaluation` field and acknowledges durability. Each record identifies its student and frozen plan digest. An identical commit replay is acknowledged, and a conflicting replacement is rejected. Observations and their raw streams are preserved.

`thot report [RUN_ID]` now renders a terminal instructor table from snapshots and committed YAML expedients. It shows student ID, completed workflow-node count, elapsed time, every check, rubric points, final grade and pending reasons. Infrastructure errors remain visible in status and report. Reporting neither evaluates the live assessment nor starts an agent, engine or VM. Uncommitted evaluation is explicitly pending. Failed validation without a frozen plan reports that evaluation is unavailable. Unsupported report formats are rejected; exports remain deferred.

## Actual Alpine run

Host: `thot-ondemand.lan`, Debian 13.7, Linux 6.12, libvirt 11.3 and QEMU 10.0.13. Execution uses the ordinary `sysadmin` account's `qemu:///session` connection and the pinned Alpine 3.24.1 provider from [step 5](provider-evidence.md). The guest agent and native Bash module qualified in [step 6](execution-evidence.md) are unchanged.

The completed reference run is retained at:

```text
/home/sysadmin/thot-step7/examples/bash-hello-world/runs/run_20261212_134638_711
```

Frozen plan digest: `8886907050136cc92c2aa874d7cf2e1e2df95accbf0c255c5b11179cb247a54d`.

It contains five students, 25 committed workflow attempts, 15 Bash observations, 30 resolved checks and five committed final grades. The stored results and CLI report agree:

| Student | Normal exit | Division text | Zero status | Zero text | Format status | Format text | Rubric / 10 | Final / 10 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| student-01 | 1 | 1 | 1 | 1 | 1 | 1 | 10 | 10 |
| student-02 | 1 | 1 | 0 | 1 | 1 | 1 | 9 | 9 |
| student-03 | 1 | 0 | 1 | 1 | 1 | 1 | 5 | 5 |
| student-04 | 1 | 1 | 1 | 1 | 0 | 0 | 8 | 8 |
| student-05 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |

Every row reports `5/5` completed nodes. Elapsed times were 90.686, 76.639, 77.284, 76.701 and 80.444 seconds respectively. All retained attempt-stream byte counts and hashes verified after engine exit. All five original submission hashes remained unchanged, and no guest domains remained.

To qualify historical inspection, the report was saved, the live assessment replaced with invalid YAML and the user agent stopped. Running the report again produced byte-identical output. All expedient hashes remained unchanged. The service remained inactive and no guest domain started. The live assessment was restored afterward. Evidence remains under `/home/sysadmin/thot-step7/report-before.txt`, `report-after.txt`, `originals-before.sha256` and `expedients-before.sha256`.

## Missing work and infrastructure faults

The independent fault run uses three students in an isolated project copy:

```text
/home/sysadmin/thot-step7/faults/thot-step6-faults/runs/run_20261212_135645_476
```

Frozen plan digest: `c9767d5f9586867b4d8db0b70056852cbb4a9425d9e1734e069a373cb5bbf416`.

The run failed with 15 committed attempts and explicit timeout and inaccessible-source errors. All three final grades are null, with distinct stored states:

| Student | Evidence and evaluation | Final state |
| --- | --- | --- |
| student-01 | Assigned script absent, four dependents blocked, logical ID `script` retained in `missing_deliveries`; six checks held for confirmed missing work | `missing_submission` |
| student-02 | Normal invocation timed out with the exact byte `ff` retained. Independent child statuses 75 and 99 produced resolved failed status checks. Invalid-format stderr retained 127 `fe` bytes with truncation, so its text check remained pending while its status check resolved | `pending` |
| student-03 | Separate local source had read access removed. Acquisition recorded inaccessible, four dependents blocked, and reasons retained the permission diagnostic and evidence path. It was never classified as missing work | `pending` |

Every retained stream size and SHA-256 verified. Reporting showed `0/5`, `4/5` and `0/5` completed nodes respectively, explicit pending reasons and readable infrastructure-error lines. No guest domains remained. The final CLI was installed and the historical five-grade report was checked again with invalid live definition and the agent stopped: it still matched the original report byte for byte, and expedient and original hashes were unchanged. The service remained inactive and no engine process or VM started. The complete fault report remains at `/home/sysadmin/thot-step7/fault-report.txt`.

## Local validation

The focused engine and CLI suites pass 86 and 10 tests respectively. New assertions cover the full five-grade matrix, 30 checks with evidence references, durable idempotent evaluation commits, selected-stream corruption, missing streams, symlinks, invalid UTF-8, truncation, independent status checks, latest retry selection, timeout, missing versus operational pending, multiple-observation pending precedence, irrelevant binary streams, rubric normalization and fractional precision. A report test invalidates the live definition and confirms stable output and unchanged expedient bytes. Another rejects unsupported report options before project access.

```sh
make fmt
cargo test -p thot-engine --lib -p thot-cli --bin thot
cargo build -p thot-cli -p thot-engine --bin thot --bin thot-engine
make lint
make test
```

Builds use `/tmp` Cargo target directories with incremental compilation and debug information disabled to fit this workstation. The focused suites and build pass. Workspace `make test` remains blocked by pre-existing missing `image` imports/dependency in the legacy libvirt test binary. Workspace Clippy remains blocked by existing warnings in daemon-era execution and VirtualBox modules. No unrelated capabilities were ported to clear those errors.
