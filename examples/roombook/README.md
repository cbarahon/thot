# RoomBook deployment assessment

The [statement](definition/statement/roombook.html) and supplied materials are
reference files. The demo assesses a running service without file acquisition.
Thot populates runs/ and grades/ during execution and reporting.

1. Replace the documentation IP in [instance.yaml](instances/demo/instance.yaml)
   with the approved public origin. The planner currently accepts only
   `handtime_url` for a student URL. This example assumes the frontend and API
   share an origin. For a separate API, replace the REST nodes' base_url values
   with the literal API origin and prefix each REST path with any required
   stage, e.g. /prod/rooms. Absolute paths discard base URL paths.
2. Set `platform.network.student_tests: internet` in
   [assessment.yaml](definition/assessment.yaml) for outbound access from the
   guest. Thot asks for per-run approval, and the system administrator can
   disable this with `host.allow_internet: false`. Guest programs may reach
   private and VPN-accessible destinations through the workstation. Built-in
   HTTP and REST probes restrict targets to public addresses and standard
   ports. Replace the documentation IP in [instance.yaml](instances/demo/instance.yaml)
   with the deployed public origin before running. The placeholder cannot be
   probed.
3. Use a disposable deployment with the supplied five rooms and no bookings
   on May 20–21, 2030. The suite writes two bookings for room 2 on May 20,
   from 10–11 and 11–12. A failed baseline check does not prevent writes.
   Reset test data before rerunning, including after interrupted runs.
   The backend has no delete route and ignores idempotency keys. Keep real
   user data out of the database because the unfiltered list is retained.
4. From this directory run `thot validate`, `thot run`, `thot status --watch`
   and `thot report`. Use `thot run checks` to regrade saved evidence without
   repeating writes.

## Reading the grade

Each rubric is out of ten. The final grade weights frontend files 20%,
room catalogue and lookup 20%, booking and readback 40%, and validation
and overlap handling 20%. Inspect the before, create, list-bookings and
on-date results together. A stale record can earn readback credit even if
creation fails. Checks match the supplied backend's serialized fields and
synthetic booking details. They do not compare generated numeric IDs across
responses. Review truncated captures before assigning a grade.

Separately verify the configured API URL against the deployment, exercise
the UI in a browser including cross-origin requests, restart components and
check persistence, inspect monitoring and logs, and review the submitted
service address and resource identifiers. These items are outside the
automated score. The REST collector cannot issue OPTIONS preflights.
