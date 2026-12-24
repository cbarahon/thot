# REST request operations

[`rest/request`](../tests-reference.md#restrequest), [`rest/collect`](../tests-reference.md#restcollect) and [`rest/request_from_result`](../tests-reference.md#restrequest_from_result) are provided by `thot-test-rest` on Alpine and Debian. They require guest networking. Use `platform.network.student_tests: internet` for public deployed services, or `allow` with an explicitly configured isolated network. Internet requests require host permission and per-run approval. The selected origin must pass the shared HTTP host, port, address and DNS-pinning policy. Redirects are returned as responses and are not followed. Each command is standalone and reuses the HTTP transport and named cookie store.

## Request construction

Supply either `url`, or `base_url` and an origin-relative `path`. Use `allowed_hosts` for exact hostnames when using an absolute URL; a base URL defaults to its own hostname. Only HTTP(S) ports 80 and 443 are accepted. URL credentials are rejected. Optional `query` must be a JSON object; string, number and Boolean values are URL encoded as query pairs.

`method` accepts `GET`, `HEAD`, `POST`, `PATCH` and `DELETE`. Supply `body` and `body_format` together only for `POST` or `PATCH`. `body_format` is `json` or `form`. JSON bodies are compactly serialized; form bodies must be objects whose values are strings, numbers or Booleans. The serialized body is limited to 65,536 bytes after deferred substitutions. `timeout_ms` is 1–30,000 (default 10,000) and `max_body_bytes` is 1–1,048,576 (default 65,536). State-changing requests can supply a 1–128 byte visible ASCII `idempotency_key`, sent as the standard `Idempotency-Key` request header. At runtime Thot adds an opaque stable project/student/platform suffix. Assessment authors may supply up to 110 bytes to leave room for that suffix; a direct CLI caller may use all 128 bytes.

`headers` is a repeated allowlist of response header names to include in `rest/request` facts. Sensitive values are redacted. `expected_status` and each `assert_json` result are facts; a mismatch does not turn a completed response into a process failure. An assertion is one JSON object with `path` and optional `type` and `equals`, for example `{"path":"$.json.items[0].id","type":"string"}`. Supported types are string, number, Boolean, object, array and null. Paths support dotted properties and numeric array indexes.

## Operations

`rest/request` returns status, query-free effective URL, elapsed time, byte count, JSON validity and parsed JSON when valid, selected safe response headers, optional expected-status match, assertion results and cookie names. A malformed body has `json_valid: false`; an HTTP 4xx or 5xx remains an application response with process exit 0. An endpoint request timeout exits with code 6, which Thot records as `timed_out`. Stdout stays empty. Stderr contains YAML with `status: timeout` and `elapsed_ms`. Network or DNS failures that prevent attempting the endpoint remain infrastructure diagnostics.

`rest/collect` and `rest/request_from_result` also write `response.body` (up to 8 MiB) and `response.json` (up to 1 MiB) in the supplied output directory. The latter contains status, redacted headers, query-free URL, elapsed time and byte count. Stdout has an independent bounded UTF-8 preview with truncation and JSON validity facts. Oversized responses fail before artifact publication.

## Deferred values

`rest/request_from_result` accepts `result_value` as ordinary CLI text. A professor can bind a literal, a student property, or a `from_result` selector. A result selector must name an earlier required node on the same student's platform and resolve to exactly one value from committed, complete stdout. Failed, missing, ambiguous or truncated observations are rejected before dispatch. The test validates the selected text as a safe path identifier, then appends it as one encoded path segment or assigns it to `value_body_field` in a JSON object body. For example:

```yaml
result_value:
  from_result:
    test: catalog
    field: $.stdout
    jsonpath: $.json.items[0].id
```

Named sessions use the private workspace cookie jar described in [HTTP operations](http-request.md). They are shared between HTTP and REST nodes for one student and platform, and cookie values are absent from facts.

## HandTime v1 example

[`examples/handtime/project.yaml`](../../../examples/handtime/project.yaml) selects the v1 assessment at `definition/assessment.yaml`; the `demo` instance supplies only a synthetic `handtime_url` student property and no file assignment. The workflow retains 26 one-point checks. Every fixture session, cart-add, order and contact write supplies a stable `idempotency_key`; real services must provide matching idempotency semantics, or an ambiguous write must be reconciled before retry. The local fixture's loopback address is intentionally incompatible with production networking, so use its documented responses and injected transport tests during development.
