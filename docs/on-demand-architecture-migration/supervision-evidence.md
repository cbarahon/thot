# Engine launch and supervision evidence

Step 4 was exercised on 2026-12-12 on Debian 13.7 host `thot-ondemand.lan`, using its ordinary `sysadmin` account and systemd user manager.

`thot run` selects the canonical project and group and starts `thot-local-agent.service`. The user agent reads system/account supervisor settings before launching `thot-engine`. It owns the durable host writer and serializes engine commands over a private Unix socket. The engine submits validation snapshots, state transitions and authorization records and waits for durable acknowledgment.

The service uses `Restart=on-failure`, defaults to five recovery attempts and accepts the configured 0–20 budget through a private user-unit drop-in. The account lock is inherited by the child engine. Active metadata includes PID, process start identity, boot identity, project, run and endpoint. A private pointer under the account state directory survives volatile runtime loss. Reattachment verifies process identity and authenticated engine status. A free lock invalidates stale live-process metadata. Empty ownership manifests can be reconciled to a durable failure after engine loss; manifests with resources require the later recovery implementation.

The engine exposes version 1 loopback JSON routes for status, authorization and cancellation. A per-run 32-byte random bearer is stored with mode 0600 and passed through inherited stdin. Tokens stay outside arguments and snapshots. Authorization checks pending state, version, run ID, frozen plan digest and the complete ordered risk list. Duplicate approval is rejected. Refusal and cancellation yield cancelled; authorization expiry yields failed. Terminal notifications replay after a lost acknowledgment. The agent disables its boot activation and removes credentials after engine shutdown.

The engine executable is included in the installed catalog and verified against its SHA-256 before launch. Release packaging installs the engine and user unit with the CLI.

## Validation

All 82 core and engine library tests pass. Control tests cover authentication, exact pending approval, duplicate approval, completed status, rejection of terminal control, distinguishing application failures from transport failures, and replay of the same completed notification after a lost acknowledgment. Compiler and persistence tests also pass.

The host exercised these cases.

| Case | Recorded run or result |
| --- | --- |
| Bad bearer and wrong approval digest | HTTP 401 and 409 |
| Competing launch | Rejected with active project/run and inspect/cancel/wait choices |
| Client exits while approval is pending | Engine remains reachable |
| Agent killed during pending authorization | Systemd restarts it and reattaches to the same engine PID and token |
| Cancellation and terminal inspection | `run_20261212_113201_277`, service inactive and disabled, token removed |
| Two-second authorization timeout | `run_20261212_113212_201`, durable failed status remains inspectable |
| Refusal | `run_20261212_112806_545`, cancelled with the refusal recorded |
| Exact approval | `run_20261212_112815_866`, decision recorded before the dispatch boundary |
| Seven separate launch episodes with restart budget zero | Each launch reaches terminal shutdown without carrying the preceding episode's budget |
| Engine killed | `run_20261212_113223_431`, durable engine-loss failure and clean agent shutdown |
| Engine executable absent | Durable startup failure, returned promptly to the launcher |
| Free lock with metadata naming an unrelated live process | Stale metadata and token removed; unrelated process remains alive |

`make fmt`, the CLI/engine builds, installer shell syntax, and catalog generation/verification pass. Workspace `make test` remains blocked by existing libvirt module dependency errors. Workspace `make lint` and engine-only Clippy encounter existing warnings promoted to errors; the new control modules produce no reported diagnostics.

Actual grading execution depends on the migrated provider and scheduler from steps 5 and 6. At this boundary an approved plan reaches running and then records that dependency as a failed dispatch. Completed workflow shutdown and resource-bearing recovery remain part of step 8 qualification.
