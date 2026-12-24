# Step 6 execution evidence

Recorded on 2026-12-12 for E01, D01, D02, B01 and B02. See the commit adding this file. Grading and instructor reporting remain assigned to step 7, and recovery and final distribution qualification remain assigned to step 8.

## Implementation

The engine executes each student's frozen nodes sequentially: acquire-script, transfer-script, divide, divide-by-zero and invalid-format. Eligibility is committed through the local agent before dispatch. Delivery availability and successful test completion have separate gates. Each failed prerequisite has a recorded reason. A nonzero Bash child status is completed observation data and does not suppress independent invocations.

The first eligible acquisition creates the baseline and student guest. Preparation and boot have their resolved phase limits within the student's total deadline. The node work deadline starts when the guest is ready, remains fixed across retries and is bounded by the student deadline. Transfer also obeys its resolved runtime limit. Retries consume only the operational-failure budget and retain separate attempts. A replacement guest restores verified input from retained staging. It never fetches other students' work. Cancellation stops dispatch and closes the active channel, and boot waits observe cancellation.

The authenticated guest requests acquisition with logical IDs. The engine matches those IDs to the current node and frozen assignment, and the local agent independently checks the running run, student, source, delivery, eligibility and attempt. The request contains no physical path or command. Acquisition opens the exact assigned path, holding directory descriptors and refusing symlinks, directories and special files. It enforces size and time limits, verifies the copied digest and publishes a read-only staged file atomically. Source unavailability, invalid input and platform errors remain separate from confirmed missing work. An acknowledged acquisition replay verifies and returns its retained copy even if the original changes. The confined browsing API lists one directory and returns source-relative locators without recursively inventorying the source.

Transfer uses the shared acknowledged chunk protocol and verifies retained size and SHA-256 before sending. The guest publishes the read-only destination only after complete size and digest verification. The engine binds the handle only after acknowledgment and keeps bindings inside the authenticated student's session. Host staging survives guest removal.

The Bash SDK module runs `/bin/bash -- SCRIPT ARG…` with separate argv entries as UID 1001 in a fresh working directory. Both pipes drain concurrently into separate bounded raw files, continuing to drain excess bytes. SDK stdout carries capture metadata. Student bytes travel through sealed opaque capture handles and digest-checked chunks before durable host publication. Thus invalid UTF-8 is preserved. The Bash child has its own process group, which is killed at its deadline and after invocation completion. Child statuses including 75 and 99 remain observation data. Missing interpreters and module failures remain infrastructure failures.

## Actual Alpine runs

Host: `thot-ondemand.lan`, Debian 13.7, Linux 6.12, libvirt 11.3 and QEMU 10.0.13, ordinary `sysadmin` user with KVM and VSOCK access, `qemu:///session`. Alpine 3.24.1 uses the pinned image and mirror-only preparation qualified in [step 5](provider-evidence.md). Student domains have no NIC.

The five-student reference run is retained at:

```text
/home/sysadmin/thot-step6/examples/bash-hello-world/runs/run_20261212_131832_072
```

Frozen plan digest: `ec356e6e19e218de17f5fd89576cbada733ac7e6a09233604ab5bbca65a7b11f`.

It completed with 25 committed attempts and no remaining guest domains. Every student has all five node records. All 15 Bash observations completed, including the syntax failures. The separate streams' byte counts and SHA-256 values were checked against the retained files after engine exit.

| Student | Normal stdout / exit | Zero stderr / exit | Invalid stderr / exit |
| --- | --- | --- | --- |
| 01 | `4\n` / 0 | `Division by 0\n` / 99 | `Incorrect parameter format\n` / 1 |
| 02 | `4\n` / 0 | `Division by 0\n` / 2 | `Incorrect parameter format\n` / 1 |
| 03 | `36\n` / 0 | `Division by 0\n` / 99 | `Incorrect parameter format\n` / 1 |
| 04 | `4\n` / 0 | `Division by 0\n` / 99 | empty / 2 |
| 05 | empty / 2 | syntax diagnostic / 2 | syntax diagnostic / 2 |

Student 05 also has a syntax diagnostic on normal division. These observations match the grading contract. Evaluation fields remain null until step 7.

The provider qualification harness additionally ran four native capture probes in each of two fresh guests. Both students passed literal shell-looking arguments with child exit 75, stderr with exit 99, simultaneous 20,000-byte invalid-UTF-8 streams retained at 16,384 bytes with separate truncation flags, and a 100 ms timeout that killed descendants holding pipes. Hashes and exact returned bytes were verified. Ownership and the console log remain under `/home/sysadmin/thot-step6/probes`, with output in `/home/sysadmin/thot-step6/probes.log`. Both guests were removed, and warm cache verification passed.

The fault run uses an isolated copy with three students, a one-second node limit, one configured retry and 127-byte stream limits:

```text
/home/sysadmin/thot-step6/thot-step6-faults/runs/run_20261212_132632_286
```

Frozen plan digest: `63a89f6403888eca9b3f8807e1fcfb0546ddb3988f7ab78dda331c5779c319fc`.

Student 01 recorded missing acquisition and four blocked dependents. Student 02's normal node exhausted its limit during initial module staging, then its independent invocations completed with exits 75 and 99. The invalid-format invocation retained 127 `fe` bytes with stderr truncation set. Student 03 used a separately configured source directory with read access removed. Its acquisition was inaccessible, followed by four blocked dependents. The run failed with the timeout and inaccessible-source reasons, retained 15 committed attempts and left no guests. No student nonzero, timeout or source permission failure consumed the configured retry. A separate five-second test below allows module staging to complete and exercises running Bash timeout capture.

The final installed-build smoke used the same student 02 fault script with a five-second node limit:

```text
/home/sysadmin/thot-step6/thot-step6-final-smoke/runs/run_20261212_133753_437
```

Frozen plan digest: `c61c2eda83c0146068e7967f5a0bc6b776529573414111907a7d24bf71c3ed11`.

All five attempts were committed once. Acquisition and transfer completed. Normal division started Bash, retained the exact byte `ff`, terminated the process group and recorded timeout with no exit code. The independent zero invocation completed with exit 75 and its full stderr. Invalid format completed with exit 99, retaining exactly 127 `fe` bytes with stderr truncation set. All stream sizes and digests verified after engine exit. The run failed with the single timeout reason and left no guests. The final implementation permits a bounded two-second capture collection window after the execution deadline, so timeout evidence survives sealing and transport.

## Local checks

The focused test selection passed 114 tests across core contracts, local delivery, the engine library, the Alpine agent and the Bash binary. The shared-module integration test also passed. It includes a real Unix-socket scheduler fault test proving durable command ordering, lazy preparation, separate operational attempts, independent continuation and blocked dependents. Repository tests cover frozen identity mismatches and replay after original modification. Transfer tests verify that interrupted or wrong-digest input never becomes a published destination. Bash tests cover literal argv, child statuses 75 and 99, missing interpreter, raw bytes, concurrent draining and process-group timeout. A protocol regression test verifies that expired execution time cannot discard raw timeout output during the bounded two-second collection window. This window permits sealing and downloading completed capture files. It grants no additional child execution budget.

Validation commands:

```sh
make fmt
cargo test -p thot-core -p thot-delivery -p thot-engine --lib \
  -p thot-alpine-agent --bin thot-alpine-agent \
  -p thot-test-modules --bin thot-test-bash
cargo test -p thot-alpine-agent --test shared_module_contract
cargo clippy -p thot-core -p thot-delivery --lib \
  -p thot-alpine-agent --bin thot-alpine-agent \
  -p thot-test-modules --bin thot-test-bash -- -D warnings
cargo clippy -p thot-provider-alpine --example qualify -- -D warnings
cargo build -p thot-cli -p thot-engine --bin thot --bin thot-engine
cargo build --target x86_64-unknown-linux-musl \
  -p thot-alpine-agent -p thot-test-modules \
  --bin thot-alpine-agent --bin thot-test-bash
```

Builds use temporary Cargo target directories, disabled incremental compilation and debug information to fit this workstation. `make test` and `make lint` were also attempted. Workspace validation remains blocked by pre-existing missing `image` imports/dependency in the legacy libvirt test binary. Engine-wide Clippy also reports existing warnings in daemon-era execution and VirtualBox modules. The focused changed targets pass Clippy. No unrelated capabilities were ported to clear those failures.
