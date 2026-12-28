# Sprint 5 statistics, aggregation and CSV evidence

Sprint 5 ports the five data operations into the active standalone workspace. The active `thot-test-logic` crate now owns pure scalar extraction, comparison, aggregation and CSV parsing. The packaged `thot-test-stats` executable uses repeated `--tests` options and an engine-generated version 1 `--results_file` for the four result operations. The engine includes only selected committed observations for the same student/platform, in plan order, enforces declared predecessors and a 16 MiB fixture limit, and stages the file read-only. CSV input remains an assigned staged file with a 16 MiB limit.

## Validation

| Check | Result |
| --- | --- |
| `cargo fmt --all` | Passed |
| Focused workspace tests for `thot-test-logic`, `thot-test-modules` and `thot-engine` | Passed. Covers repeated selectors, number/text/date/datetime extraction, invalid regex/JSONPath, aggregation comparisons and stream ordering, source exit 101 as data, committed-result selection, predecessor/order enforcement, CSV quoted multiline fields, missing/duplicate columns and exact/over 16 MiB limits. |
| `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 make lint` | Passed |
| `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 make test` | Passed across the workspace. KVM host qualification tests remain ignored by default. |

An initial build exhausted the local workspace filesystem while Cargo used debug and incremental output. Reproducible `target/` artifacts were cleared; subsequent checks use no debug info and no incremental compilation. No remote test host was changed.

## Result fixture contract

The fixture contains only committed UTF-8 streams and status metadata for selected predecessors. Missing, future, uncommitted, unrequired, non-completed, truncated and binary observations are rejected. The source process exit code is retained in the fixture and result envelopes; selecting/importing exit 101 does not turn the stats executable's own process status into 101.

Local validation closes Sprint 5's software exit criteria. No KVM guest qualification was attempted; guest package qualification remains part of Sprint 12.
