# HandTime synthetic REST assessment

This versioned Thot project demonstrates the HTTP and REST workflow. A roster
record supplies `properties.handtime_url`; the assessment fixes paths, methods,
virtual host and allowed network policy. The included instance is synthetic
and uses `https://handtime.com` as a placeholder. Replace it only with an
instructor-approved endpoint in an isolated assessment environment.

The 26 automated checks each award one point. They cover four website captures,
listing and pagination, search, product detail, missing products, cookie
sessions, cart isolation and mutations, order creation and retrieval, and a
contact submission. The REST operations are also tested directly for request
facts and JSON assertions, which are not used in the workflow.

Writes to orders and contact are never retried automatically by the fixture
without deterministic idempotency behavior. Assessments against real systems
must reconcile an ambiguous write before resubmitting it. The fixture's
in-memory service resets on restart and has idempotent cart, order and contact
semantics. See the [fixture docs](fixture/README.md).

Start with [the assessment](definition/assessment.yaml), [synthetic instance](instances/demo/instance.yaml), and [professor guide](professor-guide.md). The root `configuration.thot.yaml` is a same-content compatibility copy of the v1 assessment.
