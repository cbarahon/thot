# HTTP request and collection operations

`http/request` and `http/collect` share the `thot-test-http` standalone client. They require guest networking. Use `platform.network.student_tests: internet` for public deployed services, or `allow` with an explicitly configured isolated network. A registration or installed capability alone does not attach networking. Internet requests require host permission and per-run approval. The operation itself still limits HTTP(S) destinations to public addresses and standard ports, pins checked DNS results and rechecks redirects. HTTP(S) URLs must use standard ports 80 or 443 and resolve exclusively to public addresses. Private, loopback, link-local, multicast, reserved and unspecified destinations are denied. DNS results are pinned to the checked addresses for the request, and the same checks run for every redirect. HTTPS redirects cannot downgrade to HTTP.

Use either an absolute `url`, or `base_url` with an optional origin-relative `path`. Those forms cannot be mixed. Without `path`, the request uses `base_url` exactly as written, which is useful when each student gives a complete address. `allowed_hosts` is an exact hostname allowlist; it defaults to the `base_url` hostname only when using that form. Absolute URLs require the explicit allowlist. Wildcards and ports in allowlist entries are rejected. See [virtual hosts](#virtual-hosts) for `host_header`. Embedded URL credentials are rejected. Query strings are allowed for requests but removed from reported URLs and redirect evidence.

Optional parameters are `timeout_ms` (1–30,000, default 10,000), `max_body_bytes` (1–1,048,576, default 65,536), `max_redirects` (0–5, default 3), `contains`, `header_contains` (a JSON object mapping response header names to text), and `session`. The request method is GET. A received 404, server error, missing body text or header mismatch is a completed measurement with process exit 0. An endpoint request timeout exits with code 6, which Thot records as `timed_out`. Stdout stays empty. Stderr contains YAML with `status: timeout` and `elapsed_ms`, so checks can read the elapsed time. Network or DNS failures that prevent attempting the endpoint remain infrastructure diagnostics.

## Virtual hosts

A server can have several sites and choose one by the name in the `Host` header, as nginx does with `server_name`. Use `host_header` when that name is not in DNS:

```yaml
parameters: {base_url: $.student.properties.web_url, path: /, host_header: handtime.com}
```

With `web_url` equal to `http://52.1.2.3`, Thot connects to `52.1.2.3` and sends `Host: handtime.com`. This is the same as `curl -H "Host: handtime.com" http://52.1.2.3/`.

- The name must be exact, without a path or wildcard. The only port accepted is 80. It does not have to be in `allowed_hosts`, because it never changes the address of the connection.
- If the site redirects to its own name, for example to `http://handtime.com/index.html`, Thot sends that request to the same address too. A redirect to another name is refused unless it is in `allowed_hosts`.
- With HTTPS, the certificate must be valid for the host of the URL, not for `host_header`.

## `http/request`

Successful requests return JSON facts: status, query-free effective URL, elapsed milliseconds, captured body byte count and truncation, optional `contains_match`, per-header match results, safe redirect URLs, and cookie names sent or accepted. On timeout the stderr YAML reports `status: timeout` and elapsed time. Cookie values are never included in the observation. `contains_match` is `null` when the captured preview is truncated before the text could be found, avoiding a false negative.

## `http/collect`

Captures the raw response as `response.body` (maximum 8 MiB) and redacted status/header/URL/timing metadata as `response.json` (maximum 1 MiB). It also returns a UTF-8 preview limited by `max_body_bytes`, a truncation flag, JSON validity, and parsed JSON when valid. A response exceeding the artifact cap fails before either artifact is published. Sensitive response headers, including cookies, authorization and token/key headers, are redacted; `Location` values are reported without query strings.

When `session` is supplied, Thot passes a private `--session_dir` outside the attempt artifact directory. Session names are 1–64 ASCII letters, digits, hyphens or underscores. Named jars share cookies between HTTP operations in the same student's platform guest. Each jar is locked while in use, stored with mode 0600 under a private directory, capped at 128 cookie updates and 65,536 bytes, and removed with the disposable guest workspace. Direct callers must supply `--session_dir` with `--session` themselves.

To try a project without a real service, its server also needs a public address and a standard port. See the [invented HandTime shops](../../../examples/handtime/fixture/README.md). The unit tests of the operations use a simulated transport instead.
