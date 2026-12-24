# HandTime synthetic HTTP and REST fixture

This standard-library server provides disposable synthetic responses for the
26-node HandTime workflow. Start it with:

```sh
python3 examples/handtime/fixture/server.py
```

The default listener is `127.0.0.1:8080`. It intentionally remains loopback;
production HTTP policy rejects loopback and port 8080. Use the injected
transport tests for module verification and the server's own direct tests for
route semantics. No AWS service or student data is used. Process memory is the
entire database; restarting it resets all sessions, carts, orders and counters.

| Request | Behavior |
| --- | --- |
| `GET /`, `/product.html`, `/contact.html`, `/cart.html` | Deterministic HTML pages containing HandTime text. |
| `GET /api/v1/products` | Product listing with `limit`, `page` and `q` query fields. |
| `GET /api/v1/products/{id}` | Product detail or a structured 404. |
| `POST /api/v1/sessions`, `GET /api/v1/sessions/current` | Creates a synthetic cookie session; named client jars remain independent. |
| `GET /api/v1/cart` | Reads the cookie session's cart and totals. |
| `POST /api/v1/cart/items` | Adds/replaces one product quantity; repeated identical writes are idempotent. Quantity below one returns 422. |
| `PATCH` or `DELETE /api/v1/cart/items/{id}` | Updates or removes one cart product. |
| `POST /api/v1/orders`, `GET /api/v1/orders/{id}` | Creates a deterministic order ID from the cart and request body. Repeating the same order returns it without creating another record. |
| `POST /contact` | Uses a deterministic payload digest so an ambiguous retry reuses its synthetic submission. |
| `/fixture/timeout`, `/fixture/oversized`, `/fixture/malformed-json`, `/fixture/requests` | Timeout, over-limit, malformed JSON and request-count fixtures. |

Committed expected response examples are in [`responses.json`](responses.json).
