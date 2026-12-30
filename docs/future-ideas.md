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
