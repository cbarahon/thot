# Sprint 7 — HTTP operations evidence

## Implemented

- Registered `http/request` and `http/collect` under the active `thot-test-http` package, network capability and release/install catalogs.
- Added one shared blocking HTTP client with exact host allowlists, HTTP(S) default-port rules, rejection of private/non-public resolution results, pinned DNS addresses, redirect revalidation, timeout handling and query-free reported URLs.
- Added response status/body/header observations for `http/request`. HTTP status and predicate mismatches remain measured facts with process exit 0.
- Added `response.body` (8 MiB cap) and redacted `response.json` metadata artifacts for `http/collect`, with an independent bounded body preview and malformed-JSON reporting.
- Added caller-supplied private cookie storage. Thot injects its workspace path only when a named session is requested. Cookie jars are separately hashed by session name, locked, atomically replaced, bounded to 128 updates and 65,536 bytes, and never expose values in observations.
- Added fixture transport tests without opening loopback or weakening address/port policy.

## Validation

Validation passed:

- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 make lint`
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test -p thot-test-modules --lib http::tests` (9 passed)
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test -p thot-engine planning:: --lib` (24 passed, including HTTP network-policy denial)
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test -p thot-engine http_named_sessions_receive_a_private_workspace_path_before_artifact_output --lib` (1 passed)
- `cargo fmt --all`, JSON contract parsing, package specification composition, and `bash -n packaging/package.sh deploy/install.sh`

The focused HTTP suite covers completed 404 and missing-text results, same-origin redirects and rejected hosts, synthetic timeout, oversized preview, cookie persistence, URL/header redaction, malformed JSON, artifact publication, and over-limit artifact rejection. Engine tests verify `--session_dir` is inserted before `--output_dir`, outside artifacts.

The live HandTime server uses loopback port 8080, which production policy correctly rejects. The injectable transport exercises the equivalent response cases locally. No live guest request was made; configured host network qualification remains open.
