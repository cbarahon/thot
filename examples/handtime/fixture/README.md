# HandTime synthetic HTTP fixture

This local fixture is the repeatable target for Sprint 0 and later HTTP/REST
module development. It uses only Python's standard library and returns
synthetic data. It does not connect to AWS or use student records.

Start it with Python 3:

```sh
python3 examples/handtime/fixture/server.py
```

The default listener is `127.0.0.1:8080`. Use `--host` and `--port` to change
it. Keep it on loopback unless a development sandbox specifically needs access.
Stop it with Ctrl-C.

| Request | Expected response |
| --- | --- |
| `GET /` | `200`, HTML containing `HandTime catalogue`. |
| `GET /products` | `200`, JSON array with two synthetic products. |
| `GET /products/1` | `200`, the Classic Watch JSON object. |
| `GET /products/999` | `404`, `{"error":"not_found"}`. |
| `GET /fixture/timeout` | Waits two seconds before responding, exercising client timeout handling. |
| `GET /fixture/oversized` | `200`, a one MiB text body, exercising client response limits. |
| `GET /fixture/malformed-json` | `200`, invalid JSON, exercising parse diagnostics. |
| `GET /session/start` | Sets a synthetic HttpOnly session cookie. |
| `GET /session/check` | Returns `200` only when the session cookie is sent. |
| Any other path | `404`, JSON not-found response. |

The fixture intentionally has no contact, cart, order, cookie or AWS behavior in
Sprint 0. Those paths require approved side-effect and session contracts first.

## Acceptance cases for the first HTTP client

- A successful request reports the HTTP status, effective URL and elapsed time.
- A connection failure or timeout is reported as a transport diagnostic, not
  fabricated as an HTTP status.
- An unexpected status remains observable and can be assessed as an application
  result rather than being collapsed into a module/infrastructure error.
- The client stops reading at its configured response-size limit and reports
  truncation or a size-limit result without retaining an unbounded body.
- Invalid JSON is distinguished from a successful transport response.
- Diagnostics and captured output do not include credentials or cookie values.

For acceptance testing, set a short client timeout against `/fixture/timeout`
and a response cap below one MiB against `/fixture/oversized`. The fixture is a
development target, not a production HTTP server or a security boundary.
