# HandTime HTTP smoke assessment

This is the Sprint 1 example for the `thot.test.http` native module. It runs a
bounded GET request, reports status/timing/body size as structured JSON, and
checks the synthetic home-page marker. The HTTP module is currently a GET-only
smoke check; cookie sessions remain future work. Each
request requires an explicit `allowed_hosts` assignment. It rejects non-public
DNS results and nonstandard ports, pins resolved addresses, and revalidates
each redirect destination. Selected header and body substring assertions
produce booleans rather than copying the response body into reports.

## Local module and fixture smoke run

Start the synthetic fixture as described in [fixture instructions](fixture/README.md).
Build the native executable for local testing:

```sh
cargo build --release -p thot-test-modules --bin thot-test-http
```

Use the native module runner with a request context containing operation
`http/request` and parameters `url`, `timeout_ms`, `max_body_bytes` and
`contains`. The fixture binds to loopback by default. Keep the fixture local;
do not point this smoke assessment at student systems.

## Thot project configuration

`configuration.thot.yaml` shows the intended `thot.dev/v4` project shape.
Create private `students.yaml` and `assignments.yaml` files with
`handtime_url` and exact `handtime_host` properties for an authorized public
target. Do not copy the
provided personal roster into a shared project.

The current KVM-Alpine runner denies networking during student tests, and
native modules currently execute in that sandbox. Therefore this configuration
is a target schema/example and will require an explicitly approved network
policy before it can run as a Thot project. Private/loopback targets are
rejected by the module, so the local fixture is used only for Sprint 1 testing;
Sprint 2 safety checks reject it as an outbound target.

Sprint 3 adds the read-only `rest/request` operation for GET/HEAD, query
parameters, selected response headers, expected status, bounded JSON parsing,
and JSONPath type/value assertions. Sprint 5 adds POST with bounded JSON or
form bodies for synthetic/resettable targets only. `assert_json` values are JSON-encoded
assertion strings, for example `'{"path":"$.id","type":"number"}'`.
Non-2xx statuses and invalid JSON are returned as student observations; DNS,
connection and response-read failures are infrastructure errors. Live student
contact/order mutations remain disabled until payload and reset behavior are
approved. See [the review worksheet](review_worksheet.md) for AWS evidence.

Tests can pass the same `session` name to HTTP and REST operations. Cookie state
is isolated by run, student and session, persisted in a mode-`0600` guest temp
file, and serialized with a lock. Test dependencies should still use
`requires` to establish request order. Results expose cookie names and assertion
outcomes, never cookie values; the guest lifecycle removes the store.
Native modules share a guest UID with test commands. Keep these cookie checks in
projects that do not execute student-controlled programs in the same guest.
