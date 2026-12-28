# Bash grading contract evidence

On 2026-12-12, a disposable Alpine 3.24.4 guest (kernel `6.18.60-0-virt`, Bash 5.3.9, BusyBox awk 1.37.0) booted under QEMU 10.0.13 with KVM on `thot-ondemand.lan` (Debian 13.7, kernel `6.12.113+deb13-amd64`). QEMU ran with `-nic none` and the guest reported only `lo`. The harness invoked `bash --` with literal arguments as UID 65534. It separately captured the exit code and both streams for every invocation and powered off the guest after all samples.

This is the fixture gate for F01–F03. The harness resolved the demo instance and independently evaluated the [checks and rubric](../../../examples/bash-hello-world/definition/assessment.yaml) from the guest observations using the workspace's Rust regex library. Step 8 covers execution through the migrated Thot engine, provider and report.

## Input identities

All five roster entries resolved to distinct regular files under the instance's default `deliveries/` source. The root-owned read-only guest copies matched the original SHA-256 values before invocation. The original hashes stayed the same after the guest shut down.

| Student | Locator | SHA-256 |
| --- | --- | --- |
| student-01 | `file:student-01/divide.sh` | `6936156e34d3d639cc9c4d89c58ab1ce734ef7cfb8ab3f92e956a296a5155da2` |
| student-02 | `file:student-02/divide.sh` | `b3ccc31ba1a981c0deb320483875856675ff29785f00991ec12971062d823100` |
| student-03 | `file:student-03/divide.sh` | `6884dc38104d388dadc1ad0ae0a5700390bebff8c629ac5aef113b222bf2552e` |
| student-04 | `file:student-04/divide.sh` | `054fac67ee3d1d7897242c28c2616c7ab9aea72bd8fb28fe9e3806cb89ae67f5` |
| student-05 | `file:student-05/divide.sh` | `d075869e037b9e694dca6fd0516bf078ac38b25230c22aaa5e2da5f043f736f0` |

## Guest observations

Streams are shown as JSON strings. The [example guide](../../../examples/bash-hello-world/README.md#expected-results) records the expected results.

| Student | Invocation | Exit | Stdout | Stderr |
| --- | --- | ---: | --- | --- |
| student-01 | divide | 0 | `"4\n"` | `""` |
| student-01 | divide-by-zero | 99 | `""` | `"Division by 0\n"` |
| student-01 | invalid-format | 1 | `""` | `"Incorrect parameter format\n"` |
| student-02 | divide | 0 | `"4\n"` | `""` |
| student-02 | divide-by-zero | 2 | `""` | `"Division by 0\n"` |
| student-02 | invalid-format | 1 | `""` | `"Incorrect parameter format\n"` |
| student-03 | divide | 0 | `"36\n"` | `""` |
| student-03 | divide-by-zero | 99 | `""` | `"Division by 0\n"` |
| student-03 | invalid-format | 1 | `""` | `"Incorrect parameter format\n"` |
| student-04 | divide | 0 | `"4\n"` | `""` |
| student-04 | divide-by-zero | 99 | `""` | `"Division by 0\n"` |
| student-04 | invalid-format | 2 | `""` | `""` |
| student-05 | divide | 2 | `""` | `"/fixture/student-05/divide.sh: line 4: syntax error: unexpected end of file from \u0060if' command on line 2\n"` |
| student-05 | divide-by-zero | 2 | `""` | `"/fixture/student-05/divide.sh: line 4: syntax error: unexpected end of file from \u0060if' command on line 2\n"` |
| student-05 | invalid-format | 2 | `""` | `"/fixture/student-05/divide.sh: line 4: syntax error: unexpected end of file from \u0060if' command on line 2\n"` |

## Calculated grades

| Student | Failed checks | Final |
| --- | --- | ---: |
| student-01 | None | 10 |
| student-02 | `zero-status` | 9 |
| student-03 | `division` | 5 |
| student-04 | `format-status`, `format-text` | 8 |
| student-05 | All six | 0 |

Student 01 also returned exit 99 with empty stdout and `"Division by 0\n"` on stderr for each of `-0`, `0.00`, `00`, and `-000.000` as the divisor. Regex checks accepted the expected text with and without a single trailing newline and rejected extra text, a literal backslash-n, or an extra newline.
