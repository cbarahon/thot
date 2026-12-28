# RoomBook deployment assessment

The [statement](definition/statement/roombook.html) and supplied materials are
reference files. The assessment checks a running service and does not acquire
student files. `instances/demo/students.csv` is a synthetic 18-row fixture;
its generated `instance.yaml` is committed as a reproducible example of the
CSV workflow. The extra `web_ip` and `api_ip` columns are imported as student
properties without declarations in the assessment.

The fixture has 14 students with both origins, one with only a frontend origin,
and three without either origin. The five frontend nodes use
`$.student.properties.web_ip`; the eleven REST nodes use
`$.student.properties.api_ip`. Blank URL cells keep their keys with a null value. A missing or invalid origin blocks only nodes that depend on it. Every host uses the reserved
`.invalid` domain, so the fixture cannot reach a student deployment.

## Prepare and review

From this directory:

```sh
thot instance list
thot validate --instance demo
thot instance prepare --instance demo --dry-run
thot instance prepare --instance demo
thot instance review --instance demo
thot validate --instance demo
thot run --instance demo --plan
```

A normal new `thot run --instance demo` safely prepares or refreshes the
CSV-backed instance before it freezes the launch plan. `thot validate` and
`thot run --plan` are read-only. Preparation does not contact student URLs.
The regular run path still requires the host risk authorization prompted by
Thot; preparation never approves network access. The demo assessment includes
booking writes, so only run it against a disposable isolated RoomBook instance
after confirming the exact target origins, resetting its data, and explicitly
approving the run. The `.invalid` fixture URLs are intentionally unusable.

The five frontend requests target the frontend origin. All REST requests target
the API origin, which can differ from the frontend. Replace the synthetic
values in the instructor's CSV with approved service URLs before a real run.
Check the deployed `/config.js` setting `API_BASE_URL` and verify the API
routes independently. For student tests that need internet access, the platform
requests per-run approval; host policy can disable internet access entirely.
Built-in HTTP and REST probes restrict targets to public addresses and standard
ports. The REST collector does not issue browser CORS preflights.

Use a disposable deployment with the supplied five rooms and no bookings on
May 20–21, 2030. The suite creates two bookings for room 2 on May 20, from
10–11 and 11–12, and failed baseline checks do not prevent writes. Reset test
data before every rerun, including after interrupted runs. The backend has no
delete route and ignores idempotency keys. Keep real user data out of the
database because the unfiltered list is retained.

Review should show 14 ready, one missing only api_ip and three missing both
origins. The frontend-only row has five eligible tests. The last three have
none. Check the warning for repeated write destinations before approving
network access. After a run, use `thot report --instance demo --json` to
inspect individual input diagnostics. Use `thot run checks RUN_ID` only
when the execution inputs still match the saved run.

## Troubleshooting

Open `runs/<run-id>/<student-id>.yaml` and inspect `evaluation`. The
`id-<student-id>/` directory holds detailed evidence for simple IDs. Prefer the
plain YAML summary when both plain and prefixed summaries exist. A completed
test means the collector ran. HTML 404 responses from the frontend have
`json: null` and fail REST checks. Inspect `effective_url`, `status` and
`json_valid` in captured stdout. Correct a target, check the
test data and use `thot run retry`; regrading cannot change recorded responses.

## Reading the grade

Each rubric is out of ten. The final grade weights frontend files 20%, room
catalogue and lookup 20%, booking and readback 40%, and validation and overlap
handling 20%. Inspect the before, create, list-bookings and on-date results
together. A stale record can earn readback credit even if creation fails.
Checks match the supplied backend's serialized fields and synthetic booking
details; they do not compare generated numeric IDs across responses. Review
truncated captures before assigning a grade.

Separately verify the configured API URL against the deployment, exercise the
UI in a browser including cross-origin requests, restart components and check
persistence, inspect monitoring and logs, and review submitted service
addresses and resource identifiers. These items are outside the automated
score.
