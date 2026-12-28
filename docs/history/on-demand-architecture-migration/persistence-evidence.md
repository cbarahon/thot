# Persistence before dispatch evidence

Step 3 was exercised on 2026-12-12. The on-demand CLI stores run state under `runs/run_YYYYMMDD_HHMMSS_mmm/`, exclusively reserving directories and using numeric collision suffixes. Run discovery reads committed YAML directly.

The engine supplies state transitions and attempt commands to a single host writer. The writer holds an exclusive advisory lock and acknowledges only after publishing durable evidence, expedient references and progress in that order. Each file uses a temporary sibling, fsync, read-only permissions, rename and parent-directory fsync. Directory creation syncs its parent. Attempt identity consists of the run directory, original student ID, original test ID and attempt number. Identical replay verifies existing streams and repairs progress without adding an attempt. Conflicting replay is rejected.

Snapshots retain the expanded project, selected instance and definition, effective immutable plan, origins, environment, tool identities and approvals. The runtime manifest records ownership and staging/overlay locations. Student expedients retain original IDs, assignments, availability provenance, prerequisites, timestamps, outcomes, status, raw stream references, counts, truncation, hashes and evaluation. Encoded paths start with `id-` and escape unsafe UTF-8 bytes as `%HH`, including percent, dot and separators. This also keeps student filenames distinct from run metadata.

## Checks

All 78 core and engine library tests pass. Five storage tests cover concurrent lock exclusion, same-millisecond reservation and numeric selection through more than ten collisions, reversible names, binary output containing invalid UTF-8, read-only publication, idempotent and conflicting replay, a summary exceeding 5 MiB, orphan stdout before stderr publication, progress interruption after expedient publication, missing evidence and unsupported filesystem rejection.

On `thot-ondemand.lan` (Debian 13.7), all five storage tests passed. The CLI checked project/cache ext4 mounts and the private user runtime tmpfs mount, including actual advisory locking, rename and fsync probes.

Host CLI runs under `/home/sysadmin/thot-step3/fixture` demonstrated durable snapshots and five student YAML records, followed by terminal startup failure because the step 4 supervisor is pending. A second run with rubric weight 50 retained the compiler's validation failure in `status.yaml`. `thot status` inspected both after process exit. The runs were `run_20261212_110817_048` and `run_20261212_110820_477`.

`make fmt`, the CLI build and focused library tests pass. Workspace `make test` remains blocked by pre-existing libvirt test-module dependency errors. Workspace `make lint` encounters existing Clippy errors in other workspace targets.

The local agent process and IPC integration are scheduled for step 4. Step 3 supplies its serialized host writer and durable acknowledgment boundary. VM lifecycle, recovery reconciliation against actual guests and final grading qualification remain assigned to later steps.
