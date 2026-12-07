# Native sandbox runs through thotd

`thot run` and daemon-started native evaluations use the same `thot-kvm-alpine::run_with_id` implementation. The daemon adapter adds supervision records and HTTP access to the portable result repository; it does not translate native projects into legacy VirtualBox activities.

## HTTP contract

`POST /api/v1/sandbox/runs` accepts JSON:

```json
{"project_path":"/srv/thot-projects/ova-screening-kvm-debian"}
```

`delivery_path` is optional and overrides the project's local delivery directory:

```json
{"project_path":"/srv/thot-projects/site-check","delivery_path":"/srv/submissions/site-check"}
```

The API canonicalizes the project and delivery paths, loads and validates the `SandboxProject`, validates built-in modules, and queues a UUID run. The response is HTTP 202 with a run record. `GET /api/v1/sandbox/runs` lists persisted native runs for recovery and `GET /api/v1/sandbox/runs/{run_id}` polls one run. Execution runs in a blocking worker so the async HTTP runtime remains available. The shared native runner performs the same roster/assignment join, JSONPath binding, input leasing, sandbox execution, evidence persistence and cleanup as `thot run`.

`GET /api/v1/sandbox/runs/{run_id}` returns the durable state and results once the native run commits. Query parameter `view` selects `instructor`, `student`, or `export`; it defaults to `instructor` for compatibility with the current instructor-operated API. Student projection omits instructor evidence, host execution details, source metadata and test streams. Export projection removes raw student contexts, credentials and URL strings, and omits test stdout/stderr while retaining result and artifact references.

`GET /api/v1/sandbox/runs/{run_id}/artifacts/{sha256}` serves a content-addressed artifact only for a completed run after verifying the run revision, artifact path, file type and digest. Responses use `application/octet-stream`.

Run records are kept in the existing Thot SQLite database in `native_sandbox_runs`. On daemon startup, queued/running records from an earlier process are marked `interrupted`; the portable run folder remains available for local inspection and archive recovery. New status records are separate from legacy `vm_activity_runs` and do not alter old expedient or report readers.

## Failure classification

A completed run may contain per-student `infrastructure_pending` and pending test outcomes; these are not converted to zero grades. A run that cannot complete has `status: failed` and a `failure_kind`: `missing_input` for required selectors with no match, `binding_error` for selector/type/cardinality failures, and `infrastructure_failure` for execution, provider, agent, or host failures. Invalid project or module configuration is rejected before queueing with HTTP 400.

## Deployment

`thotd` defaults to `/usr/local/bin/thot-alpine-agent`, matching the release installer layout. Set `THOT_ALPINE_AGENT` in `/etc/thot/thotd.env` to override it. The daemon account needs the same libvirt/KVM access and writable runtime storage configured for the local runner. In particular, configure `runtime.storage_root` in `/etc/thot/sandbox-defaults.yaml` for a directory accessible to `thotd`, libvirt, and QEMU. The deployment's default may be inappropriate for a host where only an interactive professor account has access.

The run-start API accepts instructor project paths and starts their configured sandbox workflow. Deploy it only behind the same trusted administrative boundary as the existing project/student APIs. The `view` parameter defines data projection; it is not an authentication or authorization mechanism.

## Report and archive projections

`thot sandbox report RUN_DIR --view instructor|student|export [--json|--csv|--html FILE]` applies the same report projection before rendering each format. The existing run ZIP remains a full instructor archive: it contains the immutable project snapshot, report evidence and artifact blobs and is integrity-verified on export/import. It must not be shared as a student export. Student/export projections apply to report output; a redacted portable run archive with a new integrity manifest is a separate format evolution.
