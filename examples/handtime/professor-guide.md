# HandTime professor guide

## Prepare the assessment host

Use a KVM host with libvirt, a working default network and virtiofs. Follow
the [main professor guide](../../docs/guides/professor.md) for host setup
and the [Alpine runtime guide](../../docs/implementation/kvm-alpine-runtime.md)
for agent and artifact transport requirements.

Install the CLI, Alpine guest agent and native HTTP and REST modules from
the same compatible build. The v0.1.76 installer used for the earlier
pilot lacked the HTTP and REST modules and its guest agent lacked their
network capability. The expanded project also requires the catalogue
entries and output declarations for `http/collect`, `rest/collect` and
`rest/request_from_result`. Package the native binaries and manifests
with [the catalogue generator](../../packaging/native-tests/catalogue.py).
The project enables virtiofs to retrieve response files from the guest.

## Prepare the project

Copy the [project configuration](configuration.thot.yaml) and
[assignments file](assignments.yaml) to a private project directory, and
create an empty `deliveries/` directory. Put the roster in `students.csv`.
Use the course's usual identity fields and one delivery column,
`handtime_url`, as in this illustrative row:

```csv
student_id,Nom,Cognoms,Adreça electrònica,handtime_url
sample,Sample,Student,student@example.invalid,http://203.0.113.10
```

Replace the example address with the authorized public endpoint. If an
older roster has `handtime_ip`, derive `handtime_url` from it and remove
the per-page URL columns. Set the request paths and virtual host in
`configuration.thot.yaml`. The Host header does not change the connection
destination or TLS server name. Guest outbound access is broad, so use the
assessment network and instructor-assigned destinations.

The suite creates anonymous sessions, modifies a cart, places a test
order, and submits a synthetic contact message. Use disposable assessment
data and enough stock for the cart and checkout checks. Reset stock and
remove synthetic records between runs using the deployment's tooling.

## Run and inspect

From the project directory, run:

```sh
thot validate
thot run
thot status
thot log
thot report
```

The first run prepares an Alpine baseline. Review results in the project
`results/` directory. Unreachable sites remain pending for infrastructure
review. Each collection operation records response status, headers and a
bounded body preview in stdout. The full body and metadata are available
as `response.body` and `response.json` artifacts, with credential headers
redacted and an 8 MiB body limit. Keep the results private because response
bodies can contain application data.

The [coverage table](README.md) lists the automated checks. Use the
[review worksheet](review_worksheet.md) for AWS setup, database
persistence and monitoring. The earlier remote pilot used nine checks
and a ten-point rubric. The current workspace configuration has 26 checks
and requires the updated modules and artifact transport described above.
