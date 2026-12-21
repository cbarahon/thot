# Deliverable intake agents

## On-demand roster and inventory

Use `thot validate --instance ID` before preparing a roster. Validation
reads local inventory without writing or starting OAuth. It identifies
unverified Drive sources. Run `thot instance prepare --instance ID` to
list Drive metadata, then `thot instance review --instance ID` to inspect
assignments. Use `thot instance assign --instance ID --student ID --delivery ROLE --file NAME`
for a unique local file. For ambiguous files or Drive, specify `--source SOURCE --locator LOCATOR`
instead of `--file NAME`. Corrections persist in `overrides.yaml`.
If a configured CSV reference fails, fix the cell or assign the file
explicitly. A filename match cannot replace an invalid reference.


**Implemented intake preparation.** [Instance preparation](../on-demand-architecture-migration/006-instance-flow-plan.md) imports every extra CSV column before matching submissions. URL-only instances skip delivery inventory. For file roles, use local originals, Drive or both. Instance source IDs override project defaults. An explicit CSV reference is checked against the inventory and remains available as a property. `instance assign` saves reviewed corrections for later preparation. Keep downloads deferred until acquisition.

> **On-demand v1.** Keep originals in `instances/<group-id>/deliveries/`. Assign nested paths such as `file:student-01/divide.sh` in the instance and use only logical delivery IDs in the assessment. Staging and evidence belong to the run. See the [v1 source rules](../configuration.md#instance-data-and-source-identities). The released workflows below use their existing intake rules.

This guide covers intake in the existing sandbox and daemon workflows. For the target staging and release contract, see [ADR 0011](../decisions/0011-deliverable-lifecycle-as-workflow-tests.md).

Thot reads student work through a read-only delivery agent. The agent separates the location of submissions from evaluation configuration, so the sandbox runner and grading workflow use the same `list` and `get` contract regardless of where files are stored.

```mermaid
flowchart LR
  P[Professor project configuration] --> C[Delivery agent selector]
  C --> L[Local filesystem agent]
  C --> G[Google Drive agent]
  L --> I[Inventory: name, size, timestamps]
  G --> I
  I --> A[Assignments reference exact names]
  A --> F[Get submission to private staging area]
  F --> H[Hash and verify bounded input]
  H --> S[Sandbox platform stages input into guest]
```

## Contract

Every agent implements two operations:

- `list()` returns direct child deliverables with their exact name, byte size, creation time when available, and last modified time when available. Directories are valid deliverables for local project/repository checkouts; their size is the recursive sum of regular files and their modified date is the newest child date.
- `get(name, destination)` retrieves exactly one item with that exact name. Zero matches and ambiguous names are errors. The retrieved object records its source metadata and SHA-256 digest. Defaults are 128 MiB and 10,000 files; project configuration can raise these to 64 GiB and 100,000 files. Symlinks and unsupported filesystem entries are rejected.

Assignments use the inventory name, not an arbitrary source path. This makes the same assignment portable between local and Google Drive sources. Duplicate names in a Google Drive folder are rejected for retrieval because Drive permits duplicate filenames.

## Configuration

`delivery_agent` is optional in `configuration.thot.yaml`. If absent, Thot uses the local filesystem. Its root is selected in this order: configured `delivery_folder`, the parent directory of a student-deliverable path template (for legacy projects), then `delivery`. Relative paths resolve under the project directory; absolute local paths are permitted for instructor-controlled sources.

```yaml
delivery_folder: ./delivery
# Defaults are 128 MiB and 10,000 files. Raise these only when host storage,
# guest staging and processing capacity are sufficient.
delivery_limits:
  max_bytes: 21474836480 # 20 GiB
  max_files: 10000
# Omit delivery_agent to use the local filesystem at delivery_folder.
# To set an explicit local source:
delivery_agent:
  kind: local
  path: ./submissions

# Or select Google Drive instead:
# delivery_agent:
#   kind: gdrive
#   folder_url: https://drive.google.com/drive/folders/GOOGLE_FOLDER_ID
```

Only one source is selected per project. Platforms in one evaluation share the configured intake source, while platform execution remains isolated. The local source can list files and directories. Google Drive currently lists and downloads ordinary uploaded files; nested folders, Google Docs/Sheets/Slides native documents, shortcuts, and shared-drive edge cases are not represented as deliverables yet.

## Google Drive professor setup

The developer registers the OAuth application and builds Thot with its client credentials. Ask the developer to add your Google account as a test user for a pilot. Builds without a bundled client require the `THOT_GDRIVE_CLIENT_ID` and `THOT_GDRIVE_CLIENT_SECRET` environment variables. See the [developer guide](google-drive-developer.md).

Set the Drive folder URL above, then run as your normal user:

```sh
thot deliveries list PROJECT
```

Replace `PROJECT` with the project directory. Thot opens a browser or prints a
link; open it on the same computer, sign in to the Google account that can
read the folder and consent. A Testing app can show an unverified-app warning;
proceed only if you recognize the app provided by the developer. Return to the
terminal and check that the expected files are listed. The browser message alone
does not confirm a successful token exchange. If authorization fails, share
only the non-secret error with the developer; test-user configuration, an
expired authorization or Workspace policy may require attention.

Thot requests `drive.readonly`: it can read **all files visible to the account**,
not only the selected folder. It does not need your Google password. Tokens and
the client values are cached in `~/.config/thot/google-drive-token.json`
(or the configured user token path), outside the project, with owner-only
permissions. Later runs by the same user can reuse the cache; Testing consent
may expire after seven days. Existing caches tied to a different client ID
require reauthorization: move the old cache to a private backup before using the
new client. Never put tokens in a project, container image, guest or results.

For a headless host accessed over SSH, keep `thot deliveries list` running and
note the callback port printed by Thot. On the computer with your browser, open
a separate local terminal and run (replace `PORT` and `USER@REMOTE_HOST`):

```sh
ssh -N -L 127.0.0.1:PORT:127.0.0.1:PORT USER@REMOTE_HOST
```

Use the **same port** on both sides: Google's redirect goes to that port on
the browser's computer, and SSH forwards it to Thot's loopback listener on the
remote host. Keep the tunnel running, open the printed authorization link in
the local browser, and finish consent within five minutes. Stop the tunnel
with Ctrl+C after the command completes. If the local port is already in use,
stop the command and retry authorization to obtain a new port. For VS Code
Remote SSH, this command runs in a local terminal, not the remote terminal.

Alternatively, authorize on a desktop using the same OAuth client and securely
transfer the private token cache to the user running Thot on the host. A
container needs a private persistent token volume. Thot does not provide a
headless device-code login.

## CLI

```sh
thot deliveries list ./course-project
thot deliveries get assignment-17.zip ./course-project --output ./review/assignment-17.zip
(cd ./course-project && thot run)
```

`get` refuses to overwrite an existing output. `thot run` processes one student at a time. For a local source it hashes and reads the professor's file directly, without making a host-side payload copy. For Google Drive it downloads only the current student's deliverable into private temporary staging, transfers it to the guest, then deletes that staged download after the student's tests. The original Drive file is never deleted. Results keep the name, size, available timestamps, provider identifiers/revision, and SHA-256, but not the deliverable bytes. The standalone `thot deliveries get` command intentionally writes a copy to the professor's requested output path.

## Boundaries and open work

- The local filesystem agent trusts the professor's selected root and reads it without modifying its source. Evaluation hashes the selected source and streams it into the guest; the guest verifies the transfer hash. If the source changes during transfer, the guest rejects the mismatch.
- Google Drive credentials are user credentials, not a service-account credential. Access is limited to read-only OAuth permission, but `drive.readonly` grants the application read access to all files visible to that professor's Google account. A narrower scope that can read a pre-existing instructor-selected folder is not currently available with this simple installed-app flow.
- OAuth token revocation, expired/revoked consent, account changes, network loss, and Google API quota errors are reported as intake failures and do not create a grade.
- Opt-in virtiofs writes output to an ordinary host directory. Thot checks declared and collected output sizes after the guest writes, so this is not a hard in-run disk limit. Professors who need a limit should put Thot's exchange/run storage on a dedicated filesystem or directory with OS-managed project/user quotas and verify the quota applies to the Thot process; otherwise monitor free space, especially for untrusted student work.
- HTTP responses are downloaded with bounded size and request timeouts. Retry/backoff, resumable downloads and shared-drive drive-ID selection remain future work. Assignments can disambiguate by provider ID, but standalone `deliveries get` accepts names only.
## Assignment and execution integration

The sandbox roster can be YAML or CSV. Set `students_file: students.csv` in
`configuration.thot.yaml` to select a CSV roster explicitly. If no roster file
is configured, Thot uses `students.yaml` when present and falls back to
`students.csv`. CSV rosters need a student ID, name and email column. For
example, `Nom,Cognoms,student_id,Adreça electrònica` is a supported header.
Unrecognized columns are retained as per-project string properties. Headers
are normalized to lower-case snake case, so `Website URL` becomes
`website_url`; values such as `00123` retain their leading zeroes. Duplicate
headers after normalization are rejected. These values are returned by the
student API/export and are joined with assignment locators in the Alpine
student context. Sandbox projects using `thot.dev/v4` can select these properties in test parameters with `$.student`. See [tests and parameters](creating_project.md#tests-and-parameters).

For Alpine activities, a single reviewed assignment is exposed in the context
as `student.deliverable`, and multiple assignments as an ordered
`student.deliverables` list. Local file assignments use `file:<filename>`;
Google Drive assignments use `gdrive:<provider-id>`. These context values do
not replace the existing guest staging behavior yet.

To review and save assignment suggestions, run these commands from the project
directory:

```sh
thot assignments guess > proposed-assignments.yaml
# Review the draft and add any deliveries the guess missed.
thot assignments import proposed-assignments.yaml
thot assignments get
```

Guessing reads the roster and the same delivery inventory as
`thot deliveries list`. It proposes a recipient for each file using the
student ID, email username, or a given name and surname together. Ambiguous
files are left out of the draft. A student can have several proposed files.
Review the first file in each list before importing. Guesses put OVAs first
and common document formats last. Drafts show filenames in `deliverable`.
When a filename is duplicated, the draft also shows `deliverable_id` to
distinguish the files. Both fields must refer to the same file. If you edit a
filename, remove the old ID or replace it with the new file's ID.

Import replaces the configured assignments file atomically and reports how
many roster students have no assigned deliveries. Omit unassigned students
or use `assignments: []` if nobody has an assignment. Use `student_ids` for an explicit
group that shares the same ordered set:

```yaml
assignments:
  - student_ids: [student1, student2]
    deliverables:
      - deliverable: team.ova
      - deliverable: team-report.pdf
  - student_id: student3
    deliverable: individual.ova
```

Use names or provider IDs from the project's configured source. Every group
member appears in the roster and in exactly one assignment. The runner
evaluates each student separately with the assigned set. The first file goes
to the configured `student-deliverable` destination, such as
`/work/submission.ova`. Additional files are available at
`/work/.thot/deliveries/2`, `/work/.thot/deliveries/3`, and so on, without
filename extensions. These paths retain their assignment positions when a
filter excludes an earlier file.

### Filter deliveries for a test

Set `deliverable_filter` on a sandbox test to match a regular expression
against the entire original filename. For example, `'(?i).*\.pdf'` selects
PDF filenames regardless of extension case, and `'report-.*\.pdf'` requires
the prefix `report-`. Use single quotes around the expression in YAML.

```yaml
- id: review-pdf
  deliverable_filter: '(?i).*\.pdf'
  argv: [review-pdf, '{deliverables}']
```

In `argv`, the standalone `'{deliverables}'` argument expands to one guest
path per matching delivery in assignment order. The paths can differ from
the original filenames. A test without matching deliveries is recorded as **Not delivered**, with
empty output. Checks that require it earn zero points. The report still
includes the student, and Thot skips VM creation for students with no
matching files. Omitting the filter selects all assigned
deliveries and keeps existing commands working.

Thot stages only the files selected by at least one test, applying the delivery
limits to that set and recording its guest paths in the result's
`deliverables` list. Tests for the same student share the guest. The filter
controls which paths Thot passes in the command arguments and keeps files
that no test needs out of the guest.

For daemon projects, `assignments guess/get/import` keep the existing API
and assignment format. The daemon lists OVA candidates through the configured
agent and acquires each assigned OVA during execution. The existing
`delivery_folder` remains the local default, and an explicit run directory
override selects a local source. Relative local paths in archived daemon
projects resolve against the archive's containing directory. Legacy
executions keep the acquired OVA in the artifact store for later test
operations. The daemon needs access to the project and its own provisioned
Drive token cache. See the [deployment guide](../../deploy/README.md).
