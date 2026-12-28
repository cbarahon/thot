# 005 · Approve or refuse a run in the launching terminal

**Status — implementation complete.** The [operations guide](../../development-and-operations.md#run-authorization) describes the installed flow.

## Goal and current behavior

A professor starting an Internet-enabled assessment over a single SSH session should be able to read the warning, type `yes` and press Enter, then regain the shell when the run starts. A refusal should cancel that same run. Neither path requires job control or a second login.

Today `jobs::run` in `apps/thot-cli/src/jobs.rs` polls the engine, prints the warnings on `State::AwaitingAuthorization`, then enters a second loop that only watches status. The separate `jobs::authorize` command discovers a project from the working directory and selects its latest run. Calling that entry point unmodified from `thot run /path/to/project` could select the wrong project.

Reuse the authorization command's submission logic in process. Give it the launched run and the exact warning snapshot shown to the professor. Keep the existing authenticated control API, engine timeout and approval record. No new configuration, catalog, guest, project schema or pre-approval flag is needed. Google Drive sign-in remains a separate step before launch.

## Implementation sequence

### 1. Share the existing authorization command

**Status — implemented.** The standalone command retains discovery, latest-run selection, active lookup and live status retrieval. Both launch and standalone callers can now validate a `PendingDecision` against the active project/run identity and submit through the same authenticated request builder. Validation requires version 1, awaiting-authorization state, a nonempty digest and a nonempty ordered warning list. The request keeps risk IDs separate from their display text.

**Validation** — `cargo check -p thot-cli` and `cargo fmt --check`.

**Files** — `apps/thot-cli/src/jobs.rs`, new `apps/thot-cli/src/jobs/authorization.rs`. Consult `crates/thot-engine/src/control/{mod,agent,engine}.rs` for the existing contract.

- Extract a pending decision from `Active` and the live `ControlStatus`. Require matching project and run identity, version 1, awaiting state, a plan digest and a nonempty warning list. Keep the ordered risk IDs separate from their display text.
- Move construction of `Authorization { version, run_id, digest, risks, approve }` and the authenticated `POST /v1/authorization` through `control::request` into one shared function. Use the existing control client for token handling.
- Keep project discovery, selection, `active_for` and `GET /v1/status` in the standalone command wrapper. The launch path supplies its own active run. Avoid a subprocess, a second project lookup and any implicit selection of the latest run after prompting.

**Check** — compare both callers' serialized requests for identical status and answer. Reject missing digests, mismatched identities and nonpending states before sending anything.

### 2. Present warnings and parse an explicit answer

**Status — implemented.** Authorization warnings now use a reusable ordered formatter, with unknown risk IDs shown as plain text. The interactive helper prints the run and project before the warnings, requires terminal stdin and stderr, flushes each question, accepts only explicit yes/no spellings, and offers the standalone command fallback for redirected input or EOF. Read errors are reported before the same fallback.

**Validation** — `cargo check -p thot-cli` and `cargo fmt --check`.

**Files** — `apps/thot-cli/src/jobs/authorization.rs` and `apps/thot-cli/src/jobs.rs`.

- Move the existing Internet and isolated network explanations into a reusable formatter. Preserve every warning in order and show unknown risk IDs as plain text. Display the run ID and project path before the question. Keep the launcher's existing run information on stdout.
- Require terminal stdin and a visible terminal on stderr for interactive use. Write warnings and `Approve this run? [y/n] ` to stderr and flush before waiting. Show the full warning once per pending decision.
- Trim whitespace and match `y`, `yes`, `n` and `no` case insensitively. For empty or invalid input, print `Please answer yes or no.` and repeat only the question. Never infer consent from silence.
- When interaction is unavailable or input reaches EOF, print the project directory and both standalone commands once. Stop reading stdin and keep monitoring. Report input failures and give the same fallback. Preserve normal Ctrl+C behavior without submitting a decision.

**Check** — cover all accepted spellings, empty input, unrelated text, multiple warnings, EOF and redirected streams. Piping `yes` into the launcher must never submit a decision.

### 3. Integrate the prompt with launch monitoring

**Status — implemented.** The launcher now uses a single polling loop for durable and live status, preserving the 30-second startup deadline. It prompts once while authorization is pending, polls canonical terminal input without blocking the loop, and keeps monitoring after an answer, EOF, input error, or use of the standalone fallback. Runs without pending risks are unchanged.

**Validation** — `cargo fmt --check` and `cargo check -p thot-cli`.

**Files** — `apps/thot-cli/src/jobs.rs`, `apps/thot-cli/src/jobs/authorization.rs`, `apps/thot-cli/Cargo.toml` and `Cargo.lock` if adding a polling dependency.

- Replace the nested waiting loop in `run` with a single loop that reads durable status, refreshes the active endpoint for the launched path and polls live status. Track whether the decision is awaiting input, awaiting a separate client or already submitted. Prompt only on entry into a pending decision.
- Keep status checks responsive while waiting for input. On Linux, one option is to use `libc::poll` with the existing 100 ms interval and canonical terminal input. Handle hangup, EOF and interrupted waits. Avoid blocking on a full line after a partial read or leaving a reader consuming later shell input. Use one wait per iteration.
- Retain the 30-second startup deadline for endpoint discovery. Once the engine requests authorization, its own `supervisor.authorization_timeout_seconds` governs the wait (default 300 seconds). Invalid answers do not extend it.
- Stop prompting immediately on an external decision, cancellation or timeout. Return successfully on running or completed. On cancellation or failure, report the terminal reason and return nonzero. Leave `--plan`, validation, status watching, reevaluation and runs without pending risks outside the prompt path.

**Check** — simulate repeated pending polls followed by running, cancelled or failed without keyboard input. Verify one prompt and prompt termination without Enter.

### 4. Submit once and reconcile concurrent decisions

**Status — implemented.** Before submission, the launcher refreshes the active run and live status, validates identity, and compares the digest and ordered risks with the displayed snapshot. A changed snapshot is displayed again and requires a fresh answer. A POST is attempted once; after a failed acknowledgement, status is reconciled. If it remains pending or uncertain, the launcher reports the run ID and gives inspection and standalone-command guidance. Acknowledged refusals retain a distinct cancellation diagnostic.

**Validation** — `cargo fmt --check` and `cargo check -p thot-cli`.

**Files** — `apps/thot-cli/src/jobs.rs` and `apps/thot-cli/src/jobs/authorization.rs`. Review the existing one-decision guard in `crates/thot-engine/src/control/engine.rs`.

- On a valid answer, refresh the active run and live status. Compare the run, project, digest and ordered risks with the displayed snapshot. Discard stale input. If the run changed, stop with an identity error. If the same run presents changed risks or digest, display them anew and require a fresh answer.
- Submit the displayed snapshot with the selected boolean once. A successful POST acknowledges receipt only. Resume monitoring without prompting again, even if the next poll still says pending. The engine records approval or refusal in `snapshots/approvals.yaml`.
- On conflict or lost acknowledgement, recheck durable and live status. Follow an already resolved decision. If the result remains uncertain, explain how to inspect the run and use the standalone command if still pending. Never automatically resend or assume acceptance. Surface persistent control failures with the run ID.
- Distinguish an acknowledged local refusal from an unrelated cancellation. Preserve the engine's `authorization timed out` diagnostic. Do not write run files from the CLI.

**Check** — race an external decision with local input, change the digest while waiting, lose the POST response and delay the transition to running. Verify at most one local POST and no approval transferred to another plan.

### 5. Add regression coverage and exercise the terminal

**Status — regression coverage implemented.** Authorization unit tests cover accepted and rejected answers, ordered/unknown warning formatting, pending snapshot validation, and prompt/fallback output. The engine's existing authenticated exact-approval test also passes. A live VirtualBox/SSH terminal run was not performed.

**Validation** — `CARGO_BUILD_JOBS=1 cargo test -p thot-cli` (8 unit tests and 1 integration test passed); `CARGO_BUILD_JOBS=1 cargo test -p thot-engine control_authentication_and_exact_pending_approval_are_required` (1 passed); `cargo fmt --check`. Initial parallel test compilation hit a full filesystem; generated Cargo artifacts were cleaned and the serial retry passed.

**Files** — unit tests in `apps/thot-cli/src/jobs/authorization.rs`, launch-loop tests in `apps/thot-cli/src/jobs.rs` or `apps/thot-cli/src/jobs/tests.rs`. Reuse the control tests in `crates/thot-engine/src/control/engine.rs`.

Use injected input, status sequences and a recording submitter for the checks in steps 1–4. Run `cargo test -p thot-cli` and `cargo test -p thot-engine control_authentication_and_exact_pending_approval_are_required`, then the workspace formatting, lint and test targets.

On a configured test host, use a disposable Internet-enabled project and a fresh run for each case. Record the observed exit status, durable state and decision count.

| Action | Expected result |
| --- | --- |
| Start from outside the project with `thot run /path/to/project`, enter an invalid answer, then `yes` | Same terminal, one approval for the displayed run, launcher returns when running or completed |
| Enter `no` | One refusal, cancelled run, no assessment attempts |
| Leave the question unanswered until timeout | Failed run, no decision, launcher exits without a keystroke |
| Approve or refuse from another client while the prompt is idle | Launcher follows the decision without a duplicate submission |
| Redirect stdin from a file containing `yes` | Standalone instructions, no automatic approval, separate command still works |
| Run a project without risks or inspect `thot run --plan` | No risk prompt |

### 6. Publish the implemented behavior

**Status — implemented.** CLI help, the CLI README, operations guide and architecture now describe the foreground question, refusal, timeout, and noninteractive fallback.

**Validation** — `cargo fmt --check` and `cargo check -p thot-cli`. The one-terminal SSH/VirtualBox approval path was not exercised on the supplied host.

**Files** — `apps/thot-cli/src/main.rs`, `apps/thot-cli/README.md`, `docs/development-and-operations.md`, `docs/architecture.md` and this plan.

CLI help and user documentation now describe the foreground question and separate-command fallback. Timeout and refusal guidance are retained. Automated checks passed; a professor completing approval over SSH on a configured VM host remains to be confirmed manually.
