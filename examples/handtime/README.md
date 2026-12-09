# HandTime cloud assessment

The project collects live website and API responses and grades them with
evaluation checks. Each student supplies one `handtime_url` delivery base.
The project defines the request paths and sends `Host: handtime.com`.
See the [professor guide](professor-guide.md) for setup and run instructions.

| Area | Automated checks |
| --- | --- |
| Website | Home, products, contact and cart pages |
| Catalogue | Listing, pagination, a search with no matches, product details and missing product |
| Sessions | Missing session, creation, cookie reuse and separate cart state |
| Cart | Add, read, update, remove, empty state and invalid quantity |
| Checkout | Order creation and retrieval, cart clearing and order isolation |
| Contact | Synthetic message submission |

The 26 checks award one point each. Use a deployment with disposable
assessment data because the project creates sessions, modifies a cart,
places an order and submits a contact message. The project configuration
and operation reference describe how the evidence is collected and graded.
See [configuration](configuration.thot.yaml) and [operation reference](../../docs/reference.md).

Cloud architecture, database persistence and monitoring are professor
review items. Browser interactions, duplicate order handling and stock
reconciliation still lack automated coverage. See the [review worksheet](review_worksheet.md).

The [synthetic fixture](fixture/README.md) supports development and documents
the earlier smoke pilot. It does not cover the current 26-check workflow.
