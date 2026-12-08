# HandTime HTTP smoke assessment

This is the Sprint 1 example for the `thot.test.http` native module. It runs a
bounded GET request, reports status/timing/body size as structured JSON, and
checks the synthetic home-page marker. The HTTP module is currently a GET-only
smoke check; it does not yet support cookie sessions or REST assertions. Each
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
