# HandTime cloud assessment

This example assesses a site's home page and a read-only product catalog API
using `http/request` and `rest/request`. Both operations use bounded requests,
explicit per-student host properties, and structured assertions. The modules
support cookie sessions for dependent HTTP and REST requests; the sample
assessment itself stays read-only and does not require session state.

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
target, plus `api_url` and `api_host` for the public REST endpoint. The supplied
course `students.csv` has personal data and a different `handtime_ip` field; it
is an instructor input, not a ready-to-share project roster. Normalize it into
private student records and never commit that data.

The example uses KVM-Alpine with `student_tests: allow` so tests can access
assigned endpoints. The network qualification is broad outbound access; use it
only in an instructor-controlled assessment network with instructor-assigned
addresses and safe test operations. Private and loopback targets are rejected
by the modules, so the synthetic qualification roster uses public test sites.

Sprint 3 adds the read-only `rest/request` operation for GET/HEAD, query
parameters, selected response headers, expected status, bounded JSON parsing,
and JSONPath type/value assertions. Sprint 5 adds POST with bounded JSON or
form bodies for synthetic/resettable targets only. `assert_json` values are JSON-encoded
assertion strings, for example `'{"path":"$.id","type":"number"}'`.
Non-2xx statuses and invalid JSON are returned as student observations; DNS,
connection and response-read failures are infrastructure errors. Live student
contact/order mutations remain disabled until payload and reset behavior are
approved. See [the review worksheet](review_worksheet.md) for AWS evidence.

## Synthetic KVM qualification

`fixture/qualification-students.yaml` is a one-student synthetic roster using
public test endpoints; it contains no course records. For an end-to-end KVM
smoke run, copy this file to `students.yaml` in a temporary copy of this project,
keep `assignments.yaml` empty, and create the configured `deliveries/`
directory. Then run `thot validate` and `thot run`. This qualifies outbound
DNS/HTTPS, native module dispatch, structured evidence and guest cleanup. It
does not evaluate AWS setup or make requests to student sites.

Tests can pass the same `session` name to HTTP and REST operations. Cookie state
is isolated by run, student and session, persisted in a mode-`0600` guest temp
file, and serialized with a lock. Test dependencies should still use
`requires` to establish request order. Results expose cookie names and assertion
outcomes, never cookie values; the guest lifecycle removes the store.
Native modules share a guest UID with test commands. Keep these cookie checks in
projects that do not execute student-controlled programs in the same guest.
