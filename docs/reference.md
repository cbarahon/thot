# Tests, checks, rubrics and marks
This reference describes the operations packaged in release 0.1.58. Parameters marked required must be supplied or resolved by the project. Preparation must install the tools and services needed by each operation. File limits are bytes. VirtualBox and libvirt are separate modules.
## Native test catalogue

### `thot.test.http` (workspace build)

`http/request` accepts an optional text parameter `host_header` to override
the HTTP Host header for the original URL's origin. The URL and `allowed_hosts`
still determine the connection destination; TLS server name verification uses
the URL host. The override also applies to same-origin redirects, and is not
forwarded to a different origin. For example, use `host_header: handtime.com`
to reach a virtual host through an assigned IP address.

`rest/request` in the workspace build also accepts `host_header` for its
single request. Its `headers` parameter selects response headers to capture.

### `thot.test.disk`

Executable: `thot-test-disk`. Capabilities: none declared.
#### `libguestfs/disk_info`

Inspect a disk image and report its disk and partition information.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `disk_path` | file (one) | yes | — | 137438953472 |
| `disk_name` | text (one) | no | — | — |

Delivery parameter: `disk_path`.

#### `libguestfs/linux_rootfs_info`

Inspect a Linux disk image and report its root filesystem information.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `disk_path` | file (one) | yes | — | 137438953472 |
| `disk_name` | text (one) | no | — | — |

Delivery parameter: `disk_path`.

#### `libguestfs/linux_tinycore_info`

Inspect a Tiny Core Linux disk image and report its configuration.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `disk_path` | file (one) | yes | — | 137438953472 |
| `disk_name` | text (one) | no | — | — |

Delivery parameter: `disk_path`.

### `thot.libvirt.ova-vm`

Executable: `thot-test-libvirt`. Capabilities: `libvirt.system`.
#### `libvirt/import_ova`

Import an OVA into guest-local libvirt, subject to CPU and memory limits. When `ova` is omitted because a student selector matched nothing, the operation completes with exit code `2` and stderr `required OVA was not supplied`. Invalid OVA content uses exit code `1`; infrastructure failures are reported separately. A check can inspect this observation, for example:

```yaml
missing_ova:
  tests: [import]
  predicate: '$[?(@.exit_code == 2)]'
```

Sandbox weighted-sum rubrics currently award numeric points based on checks; detecting this code does not itself assign a null mark.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `ova` | file (one) | yes | — | 21474836480 |
| `name` | text (one) | yes | — | — |
| `max_vcpus` | integer (one) | no | 32 | — |
| `max_memory_mib` | integer (one) | no | 65536 | — |

Delivery parameter: `ova`.

#### `libvirt/start_vm`

Start the named libvirt VM and inspect its state.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `name` | text (one) | yes | — | — |

#### `libvirt/stop_vm`

Stop the named libvirt VM, forcing power off if shutdown times out.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `name` | text (one) | yes | — | — |

#### `libvirt/destroy_vm`

Undefine the named libvirt VM and remove its owned files.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `name` | text (one) | yes | — | — |

### `thot.test.network`

Executable: `thot-test-network`. Capabilities: `network.tcp-connect`, `network.nmap`.
#### `network/nmap`

Scan the requested host and ports using nmap.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `host` | text (one) | yes | — | — |
| `ports` | text (one) | no | — | — |
| `top_ports` | integer (one) | no | 1000 | — |
| `exclude-ports` | text (one) | no | — | — |

### `thot.test.output-fixture`

Executable: `thot-test-output-fixture`. Capabilities: none declared.
#### `test/output_fixture`

Produce a bounded deterministic output file for testing artifact collection.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `size_bytes` | integer (one) | yes | — | — |

Output `fixture`: `fixture.bin`, maximum 65011712 bytes.

### `thot.test.ssh`

Executable: `thot-test-ssh`. Capabilities: `network.tcp-connect`, `network.ssh-password-auth`.
#### `ssh/get_host_info`

Connect using SSH and collect host information.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `host` | text (one) | no | 127.0.0.1 | — |
| `port` | integer (one) | no | 2222 | — |
| `user` | text (one) | yes | — | — |
| `pass` | text (one) | yes | — | — |

### `thot.stats`

Executable: `thot-test-stats`. Capabilities: none declared.
#### `stats/regex_extract`

Extract a typed value from selected earlier test results using a regular expression.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `tests` | text (many) | yes | — | — |
| `property` | text (one) | yes | — | — |
| `data_type` | text (one) | no | text | — |
| `regex` | text (one) | yes | — | — |

Reads earlier results selected by `tests`.

#### `stats/yaml_extract`

Extract a typed value from selected earlier test results using JSONPath.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `tests` | text (many) | yes | — | — |
| `property` | text (one) | yes | — | — |
| `data_type` | text (one) | no | text | — |
| `JSONPath` | query (one) | yes | — | — |

Reads earlier results selected by `tests`.

#### `aggr/select`

Select a prior result matching a condition.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `tests` | text (many) | yes | — | — |
| `property` | text (one) | no | exit_code | — |
| `condition` | text (one) | no | == | — |
| `value` | any (one) | no | 0 | — |

Reads earlier results selected by `tests`.

#### `aggr/join`

Join output from selected earlier results, optionally filtering them.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `tests` | text (many) | yes | — | — |
| `filter_property` | text (one) | no | — | — |
| `filter_condition` | text (one) | no | — | — |
| `filter_value` | any (one) | no | — | — |

Reads earlier results selected by `tests`.

#### `import/csv`

Import per-student test data from a CSV file.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `filepath` | file (one) | yes | — | 16777216 |
| `external_id` | text (one) | no | — | — |
| `delivery_name` | text (one) | no | — | — |

### `thot.virtualbox.ova-vm`

Executable: `thot-test-virtualbox`. Capabilities: `virtualbox.manage`.
#### `VirtualBox/import_ova`

Import an OVA with VBoxManage in a prepared sandbox.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `name` | text (one) | yes | — | — |
| `ova` | file (one) | yes | — | 21474836480 |

Delivery parameter: `ova`.

#### `VirtualBox/start_vm`

Start the named VirtualBox VM.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `name` | text (one) | yes | — | — |

#### `VirtualBox/stop_vm`

Stop the named VirtualBox VM.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `name` | text (one) | yes | — | — |

#### `VirtualBox/destroy_vm`

Remove the named VirtualBox VM and its owned files.

| Parameter | Kind | Required | Default | Limit |
|---|---|---|---|---|
| `name` | text (one) | yes | — | — |

## Checks, rubrics and marks

For sandbox projects, each named check in `evaluation` lists test IDs.
`decode: stdout` parses bounded completed stdout as JSON and exposes it under
the observation used by `predicate`. Malformed output fails with a diagnostic;
missing or unavailable observations remain pending. `review: instructor`
requires a human verdict and can use `tests: []` for external evidence such as
a PDF. Until review records are stored, instructor checks and the automatic
mark remain pending; use the example's worksheet to record verdicts and artifact
references. Reports include check assessment and diagnostics in the instructor
projection, while student reports redact check evidence. Test dependencies are
expressed with `requires`, and infrastructure problems remain pending rather
than silently becoming zero marks.

The daemon's VM activity engine has additional named checks, rubrics and
assessment operations. Their parameters, supported aggregation functions and
examples are documented in the [VM activity reference](implementation/vm-activity-reference.md).
The two execution paths do not accept identical project syntax.

In `thot.dev/v4` native parameters, a whole string beginning with `$.student`
can bind a value from the student record. Parameter kind and cardinality are
checked against the catalogue. Assignment-selected delivery files work in the
OVA example. Arbitrary JSONPath-selected file materialization is not yet
integrated into the Alpine exchange; see the [binding reference](architecture/test-parameter-bindings.md).

### HTTP and REST response evidence

Both request operations accept either `url` or `base_url` with an
origin-relative `path`. In the second form, the base URL's host is the
default allowed host. The public-address and port restrictions still apply.

Use `http/collect` or `rest/collect` to return a successful operation result whenever a
response is collected, regardless of its HTTP status. Use an evaluation check
with `decode: stdout` and a JSONPath predicate to grade the observation.
Stdout includes status, headers, timing, a bounded text preview and parsed
JSON when the preview contains a complete JSON document. The response body
bytes and response metadata are available as `response.body` and
`response.json` artifacts. Credential headers are redacted. Responses over
8 MiB fail evidence collection. Response bodies may contain application data,
so restrict access to the results.

REST supports GET, HEAD, POST, PATCH and DELETE. POST and PATCH may send a
JSON or form body. In `rest/request_from_result`, `source_test` selects an earlier result and
`value_selector` selects one string from its decoded stdout. By default,
the string is appended as one URL path segment. With `value_body_field`,
it is inserted into that field of the JSON body instead. Use `requires` to
declare the dependency and `session` to reuse cookies across calls.
