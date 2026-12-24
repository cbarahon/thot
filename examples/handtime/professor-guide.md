# HandTime professor guide

## Prepare the assessment host

Use an approved KVM host and isolated network. Install the CLI, Alpine guest
agent and native HTTP and REST modules from one compatible build. The
`network.student_tests: allow` setting and an explicit network are both
required. The default profile does not make loopback or port 8080 reachable
from the guest. The fixture's local server is for direct service testing; the
module's fake transport covers client behavior without relaxing address
policy.

## Prepare the project

The project is a v1 assessment in `definition/assessment.yaml`, selected through
`project.yaml`. The demo instance contains one synthetic student. In a real
private instance, supply an instructor-approved `properties.handtime_url` for
each student:

```yaml
students:
  - student_id: student-01
    name: Example Student
    properties:
      handtime_url: https://handtime.com
```

The planner accepts this property only as an HTTP(S) URL without credentials,
query or fragment. It is an instructor-managed property, not submitted by the
student. Keep the assessment's paths, allowed hosts, methods, expected results
and network policy fixed. A URL-only activity requires no delivery assignment.

The workflow collects pages, reads the catalog, creates separate named
sessions, mutates disposable cart state, creates and reads one test order, and
submits one synthetic contact. Use disposable data. Before retrying a real
write after interruption, reconcile its result with the service. The included
fixture uses deterministic idempotency for cart, order and contact writes.

## Run and inspect

From the project directory, run `thot validate`, `thot run`, `thot status`,
`thot log` and `thot report`. Collections publish `response.body` and redacted
`response.json` artifacts, bounded to 8 MiB and 1 MiB respectively. Keep
response artifacts private because they can contain application data.

The [coverage table](README.md) lists the automated checks. The [REST
reference](../../docs/reference/tests/rest-request.md) describes request
construction and deferred result values.
