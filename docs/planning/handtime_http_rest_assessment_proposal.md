# HandTime HTTP and REST assessment proposal

> This document records the original design and pilot. The current
> HandTime project uses a single delivery base URL per student, stores
> response evidence as artifacts, and grades it in 26 evaluation checks.
> See the [current coverage](../../examples/handtime/README.md) and
> [professor guide](../../examples/handtime/professor-guide.md) for the
> supported setup and configuration.

## Purpose and scope

This document records the design and staged implementation of an
`examples/handtime` Thot project for the CAMPUS activity “HandTime: evolució cap
a una aplicació cloud serverless”. The HTTP and REST modules and shared cookie
sessions described below have been implemented; the later sprint sections
record delivered work and pilot limitations.

The activity progresses from a static EC2/Nginx catalogue through AWS
infrastructure setup, a contact-form REST proof of concept, an online shop API,
and CloudWatch monitoring. The documented shop contract includes `GET
/products`, `GET /products/{id}`, `POST /contact`, `POST /cart/items`, `GET
/cart`, and `POST /orders`. Its infrastructure includes EC2/Elastic IP, RDS,
Lambda and API Gateway; the monitoring exercises cover API Gateway metrics,
Nginx exporter metrics, CloudWatch Agent, Nginx access/error logs and a
CloudWatch dashboard. Treat each phase as a separate assessment milestone.

## Execution model

Use the existing `thot.dev/v4` sandbox project format and KVM-Alpine backend.
The delivered qualification uses `student_tests: allow` for outbound requests
in the instructor-controlled test network. Keep this policy limited to that
environment, bound request time and response size, and use instructor-assigned
targets. The module-level host checks still reject private/loopback targets.

Prefer the HTTP and REST modules as Linux x86-64 native modules following
`docs/guides/module-developer.md`: typed request, bounded observation, declared
parameters/capabilities and packaged executable. A test result should contain
structured JSON in stdout so checks can use `decode: stdout` and predicates.
Keep response bodies and headers bounded, redact authorization and cookie
values from output, and report infrastructure failures distinctly so they stay
pending rather than becoming zero marks.

## Proposed `thot.test.http` module

Package ID: `thot.test.http`; executable: `thot-test-http`; initial operation:
`http/request`. It performs one HTTP(S) request and reports status, effective
URL, selected response headers, timing, bounded body or body digest, and cookie
metadata. The module should not execute arbitrary scripts or treat a response
body as a shell command.

Proposed request parameters:

| Parameter | Type/cardinality | Purpose |
| --- | --- | --- |
| `url` | text, one (required) | Absolute HTTP(S) target; permit only approved hosts and ports. |
| `method` | text, one (default `GET`) | HTTP method; restrict to an explicit supported set. |
| `headers` | JSON/text, one (optional) | Request headers; reject credential-like values unless explicitly allowed. |
| `body` | text/file, one (optional) | Request payload for form or JSON submission. |
| `body_format` | text, one (default `text`) | `text`, `json`, or `form`; sets appropriate content type. |
| `session` | text, one (optional) | Name of a run-local cookie jar to read and update. |
| `cookie_policy` | text, one (default `accept`) | `accept`, `reject`, or `capture_metadata`; controls cookie handling. |
| `follow_redirects` | boolean, one (default true) | Follow bounded redirects; report the redirect chain. |
| `timeout_ms` | integer, one (default 10000) | Per-request timeout with a hard module maximum. |
| `max_body_bytes` | integer, one (default 65536) | Maximum response bytes retained or parsed. |
| `expected_status` | integer/many (optional) | Optional convenience assertion; raw status remains in evidence. |
| `contains` | text, many (optional) | Optional bounded body substring assertions. |

Cookie/session behavior:

- Maintain a separate cookie jar for each student and evaluation run. A `session`
  name identifies the jar; tests with the same name share cookies when ordered
  through `requires`. Different names never share state.
- After each successful response, apply `Set-Cookie` according to normal
  domain, path, expiry, secure and same-site rules, then make eligible cookies
  available to subsequent requests in that session. Never send a cookie to a
  different origin unless its domain rules permit it.
- Store cookie values only in protected transient guest state. Exclude values
  from stdout, stderr, progress events, error text and artifacts. Report safe
  metadata such as cookie names, domain/path, secure/httpOnly/sameSite flags,
  expiry class and whether a cookie was sent or accepted. Avoid exposing
  session identifiers or personal data in report output.
- The execution runner must preserve this transient state across dependent
  tests for one student's run and destroy it with the guest/run. `requires`
  orders tests but does not, by itself, implement shared state. Module
  invocations need an explicit shared-session transport or a guest-local,
  permission-restricted session store provisioned by the runner. This runner
  contract is a prerequisite to the feature.
- Cookie-dependent tests should declare `requires: [previous_request]` and the
  same `session` value. Parallel execution of tests sharing a jar must be
  prohibited or serialized to avoid races.

Example sequence (illustrative operation names and parameters):

```yaml
tests:
  - id: contact-page
    test: http/request
    parameters:
      url: "$.student.handtime_url"
      session: handtime
      method: GET
      contains: ["contact"]
  - id: contact-submit
    test: http/request
    requires: [contact-page]
    parameters:
      url: "$.student.handtime_url/contact"
      session: handtime
      method: POST
      body_format: json
      body: '{"name":"Thot assessment","email":"assessment@example.invalid","message":"test"}'
      expected_status: 2xx
```

The example is a contract sketch, not currently valid catalogue syntax. A
real assessment should use an instructor-approved, non-sensitive test payload
and a designated test endpoint. Never submit to a live contact channel without
authorization. Test precise status/JSON behavior rather than asserting that a
submission was actually delivered to an inbox.

## Proposed `thot.test.rest` module

Package ID: `thot.test.rest`; executable: `thot-test-rest`; operations:
`rest/request` for one API call and, optionally, `rest/assert_json` to compare a
prior HTTP/REST observation against a JSONPath or schema assertion. The module
should share the same session-store contract as `thot.test.http`, so a browser
style HTTP request can establish a cookie and a later API request can use it.

`rest/request` accepts an absolute URL or a base URL plus path, method, JSON
query parameters, JSON request body, selected headers, expected status, timeout,
response-size cap and optional named session. It emits status, response
headers selected by allowlist, parsed JSON (bounded), timing, redirect chain,
and a structured diagnostic. Support standard HTTP status classes and exact
status expectations; do not make all non-2xx responses module errors, since
students may be graded on correct error handling. Validate JSON content types
and parsing separately from transport success. Support explicit JSONPath
assertions for existence, type, value and array length. Never return secrets,
credential headers or raw cookies in evidence.

The REST module should not connect directly to student databases or AWS control
plane APIs using instructor credentials. Assess application behavior through
its public API. If AWS configuration evidence is required, use an instructor
approved read-only mechanism and keep its identity/authorization outside
student-controlled parameters.

## HandTime assessment plan

Use one student record per assignment with a normalized endpoint property (for
example, `handtime_url`) rather than constructing URLs from raw IP fields in
test code. The current `students.csv` includes personal identifiers and public
addresses: keep it private, normalize it into the configured roster/assignment
format locally, and never reproduce the values in shared examples. Validate
that each endpoint belongs to that student and to the approved activity
environment. Missing or unreachable endpoints should be pending/infrastructure
review as appropriate, not automatically treated as an implementation failure.

Suggested milestone checks and evidence:

| Milestone | Suggested evidence/checks | Assessment notes |
| --- | --- | --- |
| 1. Static site and Elastic IP | HTTP GET by assigned URL, successful response, expected HandTime page markers; optional approved hostname check. | A remote request cannot prove that the IP is elastic or survives a restart. Require instructor evidence (before/after address or console capture) for that property. |
| 2. RDS and Lambda/API PoC | REST request to the documented PoC endpoint with an authorized synthetic contact payload; verify status, response JSON and expected fields. HTTP checks may verify the frontend entry point. | An API response alone cannot prove the data was persisted to RDS. Use a scoped read-only proof or instructor review; do not give student DB credentials to tests. |
| 3. Shop API | `GET /products` array shape and required fields; `GET /products/{id}` matches an item; `POST /cart/items` then `GET /cart` sees the item using the same session; `POST /orders` returns a valid order and expected cart transition. | Verify cookie continuity in the cart flow. Use uniquely tagged synthetic items/customer data and ensure tests are idempotent or run against a resettable assessment dataset. |
| 4. CloudWatch/API Gateway | Instructor-review evidence for metric names/dimensions and dashboard widgets; optionally HTTP health endpoint checks. | AWS console configuration is not inferable from a public application response. Review screenshots/exported dashboard JSON or a safely scoped read-only integration. |
| 5. Nginx monitoring | HTTP GET `/nginx_status` from the guest should be denied externally; public site remains reachable. Instructor review for local-only allow rule, exporter at loopback, CloudWatch Agent configuration, log groups and dashboard. | Never scan for or expose port 9113. A public denial is useful evidence but does not establish that the endpoint works locally or that metrics reach CloudWatch. |
| 6. Explanation/reflection | Instructor review of short answers distinguishing metrics/logs, counter/gauge, exporter/agent roles, and why Nginx and API Gateway counts differ. | Use `review: instructor`; automatic checks should assess only observable technical behavior. |

For `GET /products`, `GET /products/{id}`, and the contact PoC, use
`rest/request` with bounded JSON assertions. For cart and order operations, use
dependent tests sharing a named session, with tests serialized. Check
authorization and error cases only where the activity defines safe, expected
behavior. Avoid duplicate order creation and avoid mutations against a shared
production-like student service.

## Proposed project configuration shape

This is a schematic `thot.dev/v4` configuration. Confirm the installed Debian
profile, network-policy fields and final module parameter names against the
effective configuration and catalogue when implementation begins.

```yaml
schema_version: thot.dev/v4
project_id: handtime-cloud
name: HandTime cloud serverless assessment
language: en
students_file: students.yaml
assignments_file: assignments.yaml

sandbox_platforms:
  - id: handtime-http
    kind: kvm-debian
    profile: debian-libvirt
    resources: {cpus: 2, memory_mib: 2048, disk_gib: 12}
    limits:
      student_timeout_seconds: 180
      stdout_bytes: 32768
      stderr_bytes: 8192
    network:
      student_tests: allow-approved-handtime-targets-only
    tests:
      - id: site-home
        test: http/request
        parameters:
          url: "$.student.handtime_url"
          method: GET
          timeout_ms: 10000
          max_body_bytes: 32768
          expected_status: 200
      - id: products-list
        test: rest/request
        requires: [site-home]
        parameters:
          base_url: "$.student.api_url"
          path: /products
          method: GET
          expected_status: 200
          assert_json:
            - {path: "$", type: array, min_items: 1}
            - {path: "$[0].name", type: string}
            - {path: "$[0].price", type: number}
      - id: product-detail
        test: rest/request
        requires: [products-list]
        parameters:
          base_url: "$.student.api_url"
          path: /products/1
          method: GET
          expected_status: 200
          assert_json:
            - {path: "$.id", equals: 1}
      - id: cart-add
        test: rest/request
        requires: [product-detail]
        parameters:
          base_url: "$.student.api_url"
          path: /cart/items
          method: POST
          session: shop
          body_format: json
          body: '{"product_id":1,"quantity":1}'
      - id: cart-read
        test: rest/request
        requires: [cart-add]
        parameters:
          base_url: "$.student.api_url"
          path: /cart
          method: GET
          session: shop
          expected_status: 200
          assert_json:
            - {path: "$.items[0].product_id", equals: 1}
    evaluation:
      website_available:
        tests: [site-home]
      catalog_api:
        tests: [products-list, product-detail]
      session_cart:
        tests: [cart-add, cart-read]
      infrastructure_review:
        tests: []
        review: instructor
      rubric:
        calculation: weighted_sum
        scale: 10
        criteria:
          - {check: website_available, points: 1}
          - {check: catalog_api, points: 3}
          - {check: session_cart, points: 3}
          - {check: infrastructure_review, points: 3}
      infrastructure_errors:
        grade: pending
        never_convert_to_zero: true
```

This intentionally omits a live `POST /orders`, contact submission and any
CloudWatch mutation. Add those only after defining resettable test data,
side-effect limits and review evidence. Current `evaluation` supports named
checks, JSON decoding/predicates and instructor review; the nested
`assert_json`, `allow-approved-handtime-targets-only`, and some module
parameters above are proposals and need catalogue/schema support. If the
current evaluator cannot express a JSON assertion, have the module return
structured assertion results and evaluate its exit code/check output.

## Implementation prerequisites and open decisions

1. Define and qualify the runner's shared-session lifecycle, serialization,
   isolation, cookie policy and cleanup. `requires` only orders tests; it does
   not currently define cookie state sharing.
2. Extend sandbox networking with explicit per-project destination controls.
   The present Alpine student-test policy denies network access, and unrestricted
   internet egress is inappropriate for a roster of remote student hosts.
3. Decide how the roster/assignment import supplies a normalized site and API
   base URL, and how endpoints are authenticated/validated without retaining
   personal data in reports.
4. Agree on stable API response schemas, test credentials, synthetic data,
   cleanup/reset strategy and permissible mutation requests with the activity
   owner.
5. Decide the evidence workflow for AWS-only properties and dashboards. The
   current instructor review flow remains pending until review storage exists;
   use a controlled worksheet/artifact reference during a pilot.
6. Keep module catalogue specs, output bounds, capability declarations,
   packaging, focused contract tests and the synthetic fixture in sync as the
   implementation evolves.

## Agile implementation plan

Work in short, demonstrable sprints. Each sprint should end with a runnable
vertical slice, a reviewed demonstration and an updated decision log. Keep the
first slice limited to a controlled local fixture; add access to student
endpoints only after destination controls and privacy handling are in place.
The sequence below is ordered so the first useful assessment can be tried
before cookie sharing, complex API assertions or AWS evidence are available.

### Sprint 0 — Contract and test fixture

**Status:** completed in the planning/fixture slice. The synthetic fixture and
acceptance cases are in [`examples/handtime/fixture/README.md`](../../examples/handtime/fixture/README.md)
and [`server.py`](../../examples/handtime/fixture/server.py). They establish the
development target and transport cases; they do not implement Thot operations.

**Goal:** agree on observable behavior and make a repeatable target.

- Confirm the HandTime phase/API variants, endpoint ownership, response
  examples, safe request methods, and what counts as an infrastructure failure.
- Create a synthetic local HTTP fixture with a static home page and deterministic
  `/products` responses; use fake data and no AWS credentials.
- Specify a minimal JSON observation format and approved target policy.
- Write acceptance examples for success, timeout, DNS/connect failure,
  unexpected status, oversized response and malformed JSON.

**Exit:** instructors can run the fixture locally and agree on expected results;
no student endpoint or real student data is used.

### Sprint 1 — First HTTP smoke assessment

**Status:** implementation slice delivered. The GET operation, package
declaration, example configuration and fixture instructions are in
[`examples/handtime`](../../examples/handtime/README.md). Project execution
through KVM remains gated on approved guest networking; the module is exercised
directly against the synthetic fixture until that qualification is complete.

**Goal:** make the earliest end-to-end Thot assessment useful.

- Implement one `http/request` operation for GET over HTTP(S), bounded timeout
  and response size, status/final URL/timing metadata, and safe diagnostics.
- Package/catalogue the module and add a minimal `examples/handtime` project
  configuration targeting only the synthetic fixture.
- Add one check for site availability and an instructor-facing report with
  transport failures separated from student-visible HTTP outcomes.
- Demonstrate `thot validate` and one complete run with passing and failing
  fixture variants.

**Exit:** a professor can run a first smoke check from a documented project;
the result is reproducible and does not require cookie state, REST assertions
or AWS access.

### Sprint 2 — HTTP assertions and controlled student targets

**Goal:** assess observable website behavior against approved endpoints.

- Add selected response-header and bounded body assertions, redirect reporting,
  and structured JSON observation output.
- Add destination allowlisting and verify behavior for redirects to a
  non-approved host, private/link-local addresses and disallowed ports.
- Configure normalized per-student `handtime_url` assignments and test missing
  or malformed endpoints.
- Run a pilot against a small set of explicitly approved student instances.

**Exit:** homepage availability/content checks work against approved targets;
egress controls, data redaction and pending/failure semantics are demonstrated.

### Sprint 3 — REST read operations

**Status:** implementation slice delivered. `thot.test.rest` provides a
read-only GET/HEAD operation with bounded JSON decoding, JSONPath type/value
assertions and status/header evidence. It shares the HTTP module's public-host
allowlist and DNS pinning policy; cookie state remains out of scope until
Sprint 4.

**Goal:** verify the catalog API without side effects.

- Add `rest/request` for GET/HEAD and bounded JSON parsing, query parameters,
  selected headers, expected status and JSON shape/value assertions.
- Add fixture cases for product list, product detail, missing product, malformed
  JSON and API errors.
- Build checks for `/products` and `/products/{id}` using a per-student API URL.
- Keep mutation verbs disabled in the pilot until test-data isolation is agreed.

**Exit:** product list/detail checks produce structured, explainable evidence;
error responses are gradable without being mistaken for module/infrastructure
failures.

### Sprint 4 — Cookie sessions and safe stateful flows

**Status:** cookie sharing is implemented for HTTP and REST operations. A
run/student/session-keyed store under guest `/tmp` persists bounded `Set-Cookie`
records with mode `0600`; the cookie jar applies domain, path, expiry and secure
rules. Requests sharing a session take an OS lock that releases when the module
exits, and the disposable student guest cleanup removes the store. Observations report cookie names only;
REST response JSON is omitted when a session is active, while assertion
booleans remain available. The synthetic fixture includes start/check routes.
Native modules share the guest test UID with test commands, so cookie sessions
must only be used in projects that do not execute student-controlled programs
in that guest.

**Goal:** support multi-request workflows while isolating student state.

- Define and implement a run-local session store, cookie jar semantics, expiry
  and domain/path rules, serialization for shared jars, and cleanup.
- Extend the fixture with a session-protected cart endpoint and tests proving
  that a cookie set by one operation is sent by a dependent operation.
- Verify student/run isolation, cookie redaction, invalid cookie handling and
  cleanup after both success and failure.
- Enable the cart add/read flow with unique synthetic data and explicit
  `requires` ordering.

**Exit:** session tests pass across dependent operations, while concurrent
students cannot see each other's cookies and reports reveal no cookie values.

### Sprint 5 — Mutations, order flow and evidence review

**Status:** REST now supports bounded POST requests with JSON or form bodies;
the synthetic fixture supports contact, session cart and order routes and resets
its state on process restart. Instructor evidence collection is documented in
[`review_worksheet.md`](../../examples/handtime/review_worksheet.md). Live
student-target mutations remain disabled pending the activity owner's approval
of test payloads, idempotency, data reset and cleanup.

**Goal:** add only the side-effecting checks needed for agreed milestones.

- Agree reset/cleanup strategy, idempotency, test identities and permitted
  contact/order behavior with the activity owner.
- Add POST JSON/form requests and validation of contact/cart/order responses.
- Enable order checks only in resettable fixture or isolated assessment data;
  otherwise use instructor review evidence.
- Add a review worksheet/process for Elastic IP, RDS persistence, AWS setup,
  CloudWatch metrics/logs/dashboard and conceptual explanations.

**Exit:** side effects are bounded and repeatable; AWS-only criteria have a
defined evidence source and do not silently become zero when unobservable.

### Sprint 6 — Pilot, rubric calibration and release

**Status:** implementation and synthetic KVM qualification completed for the
read-only pilot. `examples/handtime/configuration.thot.yaml` assesses a home
page marker and product-list JSON shape, with a 2/8 weighted rubric and
infrastructure errors left pending. The qualification roster uses
`example.com` and `dummyjson.com`; no student records or mutations are involved.
The test host required an Alpine agent update to advertise the
`network.http-request` capability when student-test networking is enabled.
The first qualification attempts exposed missing delivery-directory setup,
that capability gap, and a host binding type mismatch; those setup errors were
corrected before the passing run. The test host is running Thot and agent
version 0.1.75 with the HTTP/REST module catalogue installed.

The pilot qualifies guest outbound DNS/HTTPS, native module dispatch, bounded
assertions and guest cleanup. It does not qualify AWS evidence, live student
hosts, cart/order mutations, privacy calibration against real records, or
grading alignment with instructors. Broad guest egress is acceptable only in
the controlled test network described in the example README. Workspace tests
were also run: all passed except the existing
`compact_ova_project_preserves_grading_and_resolves_technical_defaults`
expectation in `apps/thot-alpine-poc` (expected 100, got 160); focused Alpine
agent tests and example project validation passed.

**Goal:** validate the complete assessment with instructors before course use.

- Run the full project against synthetic fixtures and a small authorized pilot;
  check network restrictions, rate limits, response bounds, logs and cleanup.
- Compare automated results with instructor review for representative cases;
  calibrate rubric weights and document ambiguous outcomes.
- Verify reports redact personal data and secrets; test unavailable endpoints
  and AWS services as pending/infrastructure cases.
- Publish the example README, configuration, fixture instructions, limitations
  and operational runbook; retain a rollback path to the smoke-only project.

**Exit:** the synthetic technical path is reproducible and the supported test
environment is documented. Instructor rubric approval and a live authorized
student pilot remain follow-up work before course use.

At sprint review, decide whether to proceed, adjust scope or hold the next
feature. Prefer delivering a smaller usable check over carrying unreviewed
scope forward. Keep sprint acceptance criteria tied to observable evidence and
record any endpoint/schema changes before updating the tests.

Related project guidance: [creating a project](../guides/creating_project.md),
[test reference](../reference.md), [native module development](../guides/module-developer.md),
[parameter bindings](../architecture/test-parameter-bindings.md), and
[KVM runtime policy](../implementation/kvm-alpine-runtime.md).
