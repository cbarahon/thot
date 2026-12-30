# Future ideas

These features do not exist and are **not planned for `v1.0.0`**. They are listed here so that the other documents describe only what Thot does. Before building one, it needs a real use and a decision of its own.

The features planned for `v1.0.0` are in the [sprint plan](v1.0.0-sprint-plan.md).

## From earlier designs

| Idea | What it would do | What must be decided first |
| --- | --- | --- |
| Signed evidence archive | Export a run as one signed ZIP file, for example for a grade appeal | Who needs to check the signature, and how the keys are kept |
| Guest credential template | Give the VM the professor's Google token, so that it downloads submissions itself | Whether the risk is worth it: every student VM would contain the token |

Today Thot downloads submissions on the computer and copies only the student's file to the VM, so the token never leaves the computer. See [ADR 0013](decisions/0013-acquisition-boundary-and-risk-authorization.md).

## Postponed in the migration closure (C08)

| ID | Idea | Today |
| --- | --- | --- |
| C08a | Several platforms in one assessment | Exactly one platform |
| C08b | One submission shared by a group of students | One assignment for each student |
| C08c | Thot in other languages | English only. The CSV file with the students accepts English, Spanish and Catalan column names |
| C08d | Choose report formats in the assessment file, reports for students without private data, HTML | Reports are chosen in the command line |
| C08e | Checks that apply only in some cases (`applicable_if`), and rounding (`round_digits`) | Both are refused by `thot validate` |

The work each one needs is described in the [migration closure](history/on-demand-architecture-migration/007-migration-closure.md#c08--decide-which-target-features-belong-in-the-release).

## Other ideas found in old documents

- A fixed grade for missing submissions (`not_delivered_mark`). Today the grade stays pending.
- Grades imported from a CSV file as a check.
- Submissions downloaded by HTTP, `scp` or `ftp`, and automatic extraction of `.zip` files.
- Google Docs, shared drives and folders inside folders in Google Drive.
- Several students assessed at the same time.
- Files produced by one test used as input of another.

## Proposed usability improvements

Proposed from the HandTime trial on the test computer. Nothing here is implemented or scheduled.

| Idea | What it would do | What must be decided first |
| --- | --- | --- |
| Instance from the current folder | When `thot` runs inside `instances/<id>/`, use that instance by default, so `--instance` is not needed | How it combines with `--instance` and with the single-candidate rule. Which command wins when both are given |
| Hint after a background run | Just before `thot run` leaves the run in the background, tell the user the run ID and to follow it with `thot status --watch`. Today the message is not clear: after a warning is accepted, the run can seem to stop | Why the run stops when the terminal closes: the test host showed an interrupted attempt (exit 143) when the SSH session ended. See [the professor guide](guides/professor.md) on lingering |
| Status table | `thot status --watch` shows students as rows and tests as columns. Each cell is `P` pending, `R` running, `Ok` exit code 0, `Ko` other exit code, or `!` infrastructure error. With a UTF-8 terminal, use symbols instead of letters. Column widths adapt to the terminal width. Each student row also shows the total minutes of that student's tests | How to show many tests and the time column in a narrow terminal (abbreviations, scrolling or a fixed number of columns), and which symbols to use |
| Readable student expedient | In `runs/<run>/<student>.yaml`, `stdout` and `stderr` show the real text with real line breaks, pretty printed, instead of `\n` and links to files. Optional test parameters `stdout_filter` and `stderr_filter` (a regular expression or a JSONPath) choose what goes into the expedient. The `stdout` and `stderr` files keep the full raw output, unless the size limit cut it | Today `filter_grep` and `filter_jsonpath` already exist and save a filtered part in `stdout.filtered`, next to the complete output. Decide whether to keep those names and that file, or replace them with the two new parameters |
