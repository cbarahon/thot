# Architecture review, December 2026

Reviewed revision: `6732bfe` (2026-12-24). Review date: 2026-12-26.

This review covers the on-demand architecture as it now exists in code. The earlier [architecture review](history/architecture-review-poc.md) covers the proof of concept, and the [migration closure plan](history/on-demand-architecture-migration/007-migration-closure.md) holds decisions C01–C14. This document refers to those records where they overlap.

[Decisions](#5-decisions) keeps the options, the maintainer's answers and the discussion. The [summary table](#6-decision-summary) lists the results on one page.

## 1. Conclusions

> **Status: closed on 2026-12-26, accepted with changes.** All 17 decisions are taken; the work in [section 7](#7-suggested-order-of-work) has not started. Where the original recommendation and the final rule differ, the [decision summary](#6-decision-summary) applies.

**The core architecture is sound and should be kept.** Observation is separate from grading, plans are frozen before execution, evidence is saved durably, and student code runs in disposable guests. The code follows these principles consistently.

**Four problems should be settled before new features are added:**

1. **One student's problem marks the whole run as failed, and there is no way to rerun only that student.** The other students are still graded, but a transient fault means either accepting a gap or repeating the class.
2. **A submission that times out can never receive a grade.** An infinite loop, a common student error, stays pending permanently.
3. **A run only works fully at its original path.** After a project is moved or copied, its reports can be read but it cannot be reviewed or regraded. This contradicts the portability promised in ADR 0001.
4. **The documentation describes three systems at once:** the retired daemon, the planned target and the current product. A professor who follows the main guide will run commands that no longer exist.

**A release tag would currently fail.** The release workflow runs `make lint`, which reports one error. No workflow runs on ordinary pushes, so nothing flagged it.

**Recommended direction:** pause feature expansion, settle D1–D5, keep publishing `v0.x` test releases, and add the new platforms and the web interface step by step towards `v1.0.0`.

## 2. Basis and limits

I read the README, architecture, requirements, domain model, configuration reference, ADRs 0001–0017, guides and migration records, then compared them with the active code.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Pass |
| `cargo test --workspace --locked` | 324 passed, 0 failed, 5 ignored |
| `make lint` | **Fails**: too many arguments in [`match_candidate`](../apps/thot-cli/src/deliveries.rs#L247) |
| Relative Markdown links | 5 missing targets |
| Persistence cost, using synthetic classes | See [R5](#r5-saving-progress-gets-slower-as-the-class-grows) |

The review machine has no `/dev/kvm` or `/dev/vhost-vsock`, so **I ran no guests**. I also did not test Google Drive, network operations, the installer or a release build.

Each finding states how it was established:

- **Measured**: I ran it.
- **Code**: I read the behaviour in the code but did not reproduce it.
- **Inferred**: it follows from the design and still needs a test.

## 3. What to keep

| Design choice | Why it matters |
| --- | --- |
| Observations are recorded separately from checks, marks, rubrics and grades | Rules can be corrected without running student code again |
| Plans are frozen, with separate execution and evaluation digests | Shows which inputs and rules produced a grade |
| Unknown results stay pending or null instead of becoming zero | Infrastructure faults do not silently penalise students |
| Commits are durable and safe to repeat, with a journal of owned resources | Allows recovery after a crash and conservative cleanup |
| Guest hardening, with credentials kept on the host | Limits what a hostile submission can reach |
| Test programs run standalone | Tests can be developed and debugged without a VM |

The Bash case has been qualified end to end, including crash and reboot trials. A real OVA run has also succeeded. Both results come from earlier revisions, not `6732bfe`.

## 4. Findings

### 4.1 High: affects grades or everyday use

#### R1. One student's problem fails the whole run

*Code.* Any final platform error, test error, timeout or inaccessible input is added to a [run-wide list](../crates/thot-engine/src/execution.rs#L1207). If that list is not empty, the [run ends as `Failed`](../crates/thot-engine/src/execution.rs#L1234), even though every student was processed.

The CLI [selects work](../apps/thot-cli/src/jobs.rs#L66) by project, instance or saved plan. It has no option to select a student or retry unfinished work in a finished run. In a class of 30, some student-level problem is likely, so `Failed` may become the normal result and stop being informative.

Decisions: [D1](#d1-what-should-failed-mean), [D2](#d2-how-can-one-student-be-rerun).

#### R2. A timeout can never be graded

*Code.* [Grading](../crates/thot-engine/src/grading.rs#L601) treats every attempt that did not complete as pending. `thot review` only accepts checks declared for review, and changing the rules does not help. The requirements say that checks, marks or the instructor can classify timeouts.

The caution has a reason: a timeout can also be caused by a slow host. The professor still needs a way to decide.

Decision: [D3](#d3-how-should-timeouts-be-graded).

#### R3. Runs are tied to an absolute path

*Code.* Each run records its project's absolute path. [Reopening a run for writing](../crates/thot-engine/src/sandbox_repository/on_demand.rs#L1854) is refused if the path differs, which affects review and regrading. The [regrading digest](../crates/thot-engine/src/planning/mod.rs#L401) also includes that path. Reading status and reports is unaffected.

Moving to a new laptop, restoring a backup or renaming a course folder therefore freezes its grades.

Decision: [D4](#d4-what-identifies-a-run).

#### R4. Unrelated edits block regrading

*Code.* The same digest includes every student field and every workflow setting. Correcting an email address, adding a CSV column, enrolling a late student or changing a timeout all prevent `thot run checks`, although none of them changes the saved evidence. Cancelled runs cannot be regraded at all.

Decision: [D5](#d5-which-changes-should-block-regrading).

#### R5. Saving progress gets slower as the class grows

*Measured, in a release build with 15 workflow nodes per student.* Every step re-reads the whole frozen plan, rewrites the student's saved streams and reads every student's record. External executables are stored inside that plan as lists of integers.

| Students | External executable | Total persistence time | Time per node |
| ---: | ---: | ---: | ---: |
| 10 | none | 2.0 s | 19 ms |
| 30 | none | 13.2 s | 49 ms |
| 60 | none | 48.2 s | 93 ms |
| 120 | none | 183.2 s | 182 ms |
| 30 | 64 KiB | 72.4 s | 180 ms |
| 5 | 1 MiB | 192.0 s | 2,561 ms |

These times use a memory-backed filesystem, so a real disk will be slower. The cost is tolerable for ordinary classes with small scripts. It is severe for compiled external tests of 1 MiB or more.

Decision: [D6](#d6-how-should-large-data-be-stored).

### 4.2 Medium: reliability, security and operation

#### R6. A retry can run without its imported VM

*Code; needs a guest test.* When a step is retried, the engine [closes the guest](../crates/thot-engine/src/execution.rs#L1195) and creates a new one. Deliveries are copied again, but a VM imported by an earlier step is not. Rebuilding the workspace exists only for [recovery after an engine restart](../crates/thot-engine/src/recovery.rs#L85).

A retry of `boot_capture` or `start_vm` would then fail for a misleading reason. The shipped OVA example retries only the import step, so it avoids this. Decision: [D7](#d7-what-should-a-retry-restore).

#### R7. A downloaded program runs on the host without a pinned digest

*Code.* Building an Alpine baseline downloads `apk-tools-static` over HTTPS and [runs it under the professor's account](../crates/thot-provider-alpine/src/cache.rs#L310). Its hash is recorded afterwards but not compared with an expected value. The base image itself is pinned by SHA-512.

The package version is also fixed in code, and Alpine removes old versions from its mirrors. This already caused a 404 during Sprint 12. **An ordinary mirror update can therefore break new installations of an already published release.** Decision: [D8](#d8-how-should-baselines-be-supplied).

#### R8. Throughput is sequential

*Code; the total is extrapolated.* Students run one at a time, with one active run per account. The recorded OVA run took 1,016 seconds for one student, or about 8.5 hours for a class of 30. This makes R1 more costly.

Related: baseline preparation is charged to the [first student's time limit](../crates/thot-engine/src/execution.rs#L344), so a cold cache can make that student time out. Decision: [D9](#d9-is-sequential-execution-acceptable).

#### R9. A long download may block the local agent

*Inferred.* The agent handles one command at a time, and Drive acquisition runs inside that loop. Status and cancel requests may have to wait for a multi-gigabyte download. The engine also [retries a lost agent connection forever](../crates/thot-engine/src/control/mod.rs#L184), with no limit or warning.

Test this with a slow source before choosing a fix. It belongs with C11 (limits and deadlines).

#### R10. Personal data has no lifecycle

*Code and documentation.* Every CSV column is copied into the instance, the snapshots and each run. I found no policy for retention, anonymisation or encryption. `thot cleanup` keeps all evidence, and no command deletes a run. The guides do advise removing sensitive columns first. Decision: [D10](#d10-how-long-should-student-data-be-kept).

#### R11. Some failures are misdiagnosed

*Code.*

- Exit code 101 means "required program missing", but it is also Rust's default exit code for a crash. A bug in an internal test is therefore reported as a missing dependency. The grade stays pending, so it is not wrong.
- Some retry classification still [depends on English error text](../crates/thot-core/src/run_files.rs#L29). This is the remaining part of C06.

Decision: [D11](#d11-how-should-test-crashes-be-reported).

#### R12. Release integrity depends on one source

*Code.* The installer runs as root and checks the archive against `SHA256SUMS` from the same GitHub release. That detects a damaged download, but not a compromised release. There is no signature. Decision: [D12](#d12-what-is-in-the-first-production-release).

### 4.3 Low: maintainability

- **R13. The main function carries too much.** [`execute`](../crates/thot-engine/src/execution.rs#L62) is about 1,150 lines and mixes scheduling, retries, transfer, dispatch and persistence over untyped JSON. New operations need changes in several places. This is C09.
- **R14. The storage format depends on `serde_yaml` 0.9.** To my knowledge it is no longer maintained; I did not check its current status online. Replacing it gets harder once professors have saved runs.
- **R15. Upgrading during a run prevents resuming it,** because the binaries must match. This is documented, but the installer should warn about active runs.
- **R16. The project has one contributor.** All 312 commits share one author, against roughly 55,000 lines of Rust and 6,900 lines of documentation. Scope is the main lever for keeping this sustainable.

### 4.4 Documentation incoherences

| Topic | What the documents say | What the code does | Proposed correction |
| --- | --- | --- | --- |
| Professor workflow | [Professor](guides/professor.md), [project](guides/creating_project.md) and [delivery](guides/delivery-agents.md) guides largely teach the old v4 layout and commands such as `thot assignments guess` | Those commands and the daemon are retired | Rewrite around one tested walkthrough |
| Finished work called pending | README, docs index, professor guide and configuration reference describe the standalone CLI, instance workflow or directory acquisition as pending | They are implemented | Remove the claims |
| Engine capability | Sprint 5–8 paragraphs in [architecture](architecture.md) and [requirements](requirements.md) say dispatch is Bash-only | 24 operations ship | Move sprint history to migration records |
| Signed evidence archive | Architecture, requirements and ADR 0010 say it is available | No archive or signing code exists in the active crates | See [D13](#d13-build-or-drop-unbuilt-promises) |
| Default network | [ADR 0002](decisions/0002-userspace-first-and-sandbox-isolation.md), domain model and architecture questions say enabled | No network card unless a network operation asks for one | Correct the documents; the code is safer |
| Risk authorization | [ADR 0013](decisions/0013-acquisition-boundary-and-risk-authorization.md) covers local execution | Code covers student network, Internet and guest credentials | Update the ADR |
| Authorization timeout | [ADR 0014](decisions/0014-detached-run-supervision-and-recovery.md) says the run is cancelled | The run fails | Choose one term as part of D1 |
| Debian support | [Deployment notes](../deploy/ON_DEMAND.md) say not to use `kvm-debian` for students yet | It ships, and an OVA run has passed | See D12 |
| Contributor rules | [AGENTS.md](../AGENTS.md) names `thot-api`, `thot-runner`, `thotd` and VirtualBox | None are in the active workspace | Update it |
| ADR status | ADRs 0001–0009 have no status section; 0011–0014 are labelled as targets | Much of 0011–0014 is built | Add a uniform status and "superseded by" field |
| Broken links | `on-demand-architecture-migration/migration-plan.md` is linked from many pages; `deploy/sandbox-defaults.yaml` and three other files are also missing | The general plan is at [`docs/migration-plan.md`](history/migration-plan.md) | Fix the links and check them in CI |

Vocabulary also varies: *group* and *instance*, *test* and *workflow node*, *delivery* and *deliverable*. The [domain model](domain-model.md) should choose one term for each.

## 5. Decisions

Tick one box per decision. To choose something other than the recommendation, tick **Other option** and name it in the comments.

### What "release" means here

A release is any version published with a tag, such as `v0.2.1`. There are two kinds:

| | Test release (`v0.x`) | Production release (`v1.0.0` and later) |
| --- | --- | --- |
| Purpose | Your own trials with real work | Use by any professor |
| Features | Whatever is ready, even if incomplete | The full list in D12 |
| Saved runs | The format may change between versions | Newer versions can still read them |
| Evidence needed | Automated checks pass | Every feature also tested on real hosts |

The next version is a test release. The workspace is already numbered `0.2.1`.

Two consequences:

- **Changes to saved files are easiest before `v1.0.0`.** If a test run holds grades you need, export its reports before updating Thot.
- **The installer does not know the difference.** The release workflow marks every version as "latest", and the installer downloads the latest by default. Anyone who installs Thot today gets a test release, so the README and release notes should say so.

### Settle first

#### D1. What should "failed" mean?

Addresses R1.

- **A.** Keep the current rule: any student-level problem fails the run.
- **B.** Reserve `Failed` for runs that could not process the class. Otherwise finish as `Completed`, with a visible count of students who need attention.

**Recommendation: B.** The run state should tell the professor whether the run finished; each student's record should say what happened to that student. Scripts that rely on the exit status will need a distinct code for "completed with issues".

- [ X ] Approve B
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments:

#### D2. How can one student be rerun?

Addresses R1 and R8.

- **A.** Keep whole-class reruns.
- **B.** Add `--student` to start a new, smaller run.
- **C.** Add a retry command that starts a linked run for unresolved students, with reports combining both runs.

**Recommendation: B now, then C.** B is small and useful for trying an assessment. C needs a rule for which result wins, and it must never replace the original evidence.

- [ X ] Approve B, then C
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments:

> **Changed, 2026-12-26 (after closing):** the maintainer replaced C. There are no linked runs: a retry completes the same run with pending tests, new students, new submissions and new tests. See [Sprint 8](v1.0.0-sprint-plan.md#sprint-8-complete-an-existing-run).

#### D3. How should timeouts be graded?

Addresses R2.

- **A.** Keep them pending.
- **B.** Let a check state explicitly how to treat a timeout of the student's program. Pending remains the default.
- **C.** Give zero automatically.

**Recommendation: B.** It keeps the safe default and lets the professor decide in advance. The record must first distinguish a timeout of the student's program from one during boot, transfer or preparation; only the former should be gradable. Instructor review should also be able to resolve a pending timeout.

- [ ] Approve B
- [ X ] Other option: distinguish infrastructure timeouts from test timeout. Infrastructure timeout leaves the  result pending, test timeout must be addressed by checks or marks.
- [ ] Reject
- [ ] Defer

Comments:

**Reply:** Recorded. One case is still open: a test times out, and no check or mark says what to do. For example, Ana's script contains an infinite loop, and the assessment has no rule for timeouts. I propose that Thot warns before the run starts and leaves Ana's result pending, so that she does not receive an accidental zero.

- [ ] Approve this proposal
- [ X ] Change it

Comments:
It is professor's responsability to configure checks correctly. A test that times out and is not checked is the same case as a test which finishes correctly (or with error) and no check says what to to... thot cannot warn of every possible casuistic.  A simple check could watch if test exit_code is 0, or if stdout is 'hello world' if professor wants to evaluate only if output is correct independently if it is because a time out or a syntax error. In other activity maybe professor wants to evaluate independently if test fails for time out o for an incorrect output or syntax error.

**Final rule:** Agreed, and my proposal is withdrawn. A test timeout is a normal test result, and Thot gives no special warning. The checks decide:

| What the professor checks | Ana's script prints `hello world` and then loops forever |
| --- | --- |
| `stdout` is `hello world` | Met: the output saved before the timeout matches |
| Exit code is 0 | Not met: the program never finished |
| The test timed out | Met: a new kind of check, needed for your last example |
| Nothing | The timeout does not affect the grade |

Only infrastructure timeouts, such as a guest that does not start, leave the result pending. Thot must therefore record which kind of timeout occurred.

#### D4. What identifies a run?

Addresses R3.

- **A.** Keep the absolute path and document that projects cannot move.
- **B.** Use the project and run identifiers, and treat the path as information only.

**Recommendation: B.** Keep the ownership check, but compare identifiers and the run's location inside the project. Active runs should still refuse to move. Do this before `v1.0.0`, because it changes saved files.

- [ ] Approve B
- [ X ] Other option: use relative paths. Use absolute paths only when needed in communications between components when running, but never store them as project data. Professor owns the data and should be able to move, backup or drop it under its own responsability.
- [ ] Reject
- [ ] Defer

Comments:

#### D5. Which changes should block regrading?

Addresses R4 and extends C05.

- **A.** Keep blocking on any roster or workflow change.
- **B.** Block only on changes that affect the saved evidence: student identity, delivery assignments, and values or settings used during execution.

**Recommendation: B.** Name and email corrections would be accepted, and late students would be listed as not executed. Every accepted difference should be recorded in the new evaluation revision.

- [ X ] Approve B
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments:

### Settle before v1.0.0

#### D6. How should large data be stored?

Addresses R5 and R14, and relates to C10.

- **A.** Keep the current format and set a size limit for external executables.
- **B.** Store each external executable once, as its own file, and save only what changed after each step.
- **C.** Move run storage to a database such as SQLite.

**Recommendation: B.** It removes most of the measured cost and keeps runs readable as files. A database would be a larger change than the evidence justifies.

##### What this means

After each workflow step, Thot saves its progress so that a crash loses nothing. That is correct and stays. The problem is how much unrelated work each save repeats. Three examples:

**1. Your own test program is stored in a very bulky way.** Suppose you write a test, `extern/check_network`, compiled to a 1 MiB file. Thot copies it into `effective-plan.yaml` so the run always uses that exact version. YAML is a text format, so each byte becomes a line of text:

```yaml
project_executable:
- 127
- 69
- 76
# ...about one million more lines
```

The 1 MiB program becomes roughly 10 MiB of text, and Thot reads that text again at every step. With 5 students and 15 steps each, that is 75 steps. In my measurement, saving alone took 192 seconds; the time to run the tests would come on top.

With option B, the program is an ordinary file inside the run, and the plan holds only a reference:

```yaml
project_executable:
  file: files/check_network
  sha256: 9f2c...
```

The digest (`sha256`) is a fingerprint of the file. If someone changes the file, the fingerprint no longer matches and Thot rejects it. The guarantee is the same, but the plan stays small.

**2. Counting progress reads the whole class.** After each step, Thot opens every student's record to count the completed steps. It is like recounting every exam in the pile each time you finish marking one question:

| Class | Steps (15 per student) | Student records read |
| ---: | ---: | ---: |
| 30 students | 450 | 450 × 30 = 13,500 |
| 120 students | 1,800 | 1,800 × 120 = 216,000 |

Four times more students means sixteen times more reading. With option B, Thot adds one to a saved counter. It recounts everything only when it reopens a run, for example after a crash.

**3. Old results are copied again.** Test output is saved in separate files and copied again into the student's YAML file. When Ana finishes step 15, Thot also rewrites the output of her steps 1–14, which has not changed. With option B, it writes only step 15.

**How the options compare for you:**

| Option | What you would notice |
| --- | --- |
| A | Nothing changes for small scripts. Thot refuses large compiled tests. Large classes remain slow. |
| B | Large tests and large classes work normally. You can still open and copy a run as a folder of files. |
| C | Also fast, but results are inside a database file, so you need Thot or a database tool to read them. |

If you only use small scripts and classes of about 30, this is not urgent: saving took 13 seconds in total. It is still easier to change before `v1.0.0`, because it changes the format of saved runs.

- [ X ] Approve B
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments: 
yaml files should not include embedded files, only references to them with its relative path. stdout & stdout are included in student expedient yaml file.

**Reply:** You are right, and I have corrected example 3. The student YAML file contains the full `stdout` and `stderr` text, although the same output is already saved in its own files. Your rule becomes part of option B: **YAML files contain only references, with relative paths.** For example:

```yaml
# Today
- id: ping_server
  exit_code: 0
  stdout: |
    PING 10.0.0.1 ...
    (hundreds of lines)

# With your rule
- id: ping_server
  exit_code: 0
  stdout: ana/ping_server/stdout
  stderr: ana/ping_server/stderr
```

> **Correction, 2026-12-26 (after closing):** the next sentence is wrong about the PDF. The report already reads the separate `stdout` and `stderr` files, so it does not need to change. The decision is not affected.

One consequence: the PDF report currently takes the output from the YAML file, so it must be changed to read the referenced file. If you open the YAML yourself, you will need to open a second file to see the output.

#### D7. What should a retry restore?

Addresses R6.

- **A.** Reject retries on steps that depend on an imported VM.
- **B.** Rebuild the imported VM before retrying, as recovery already does.

**Recommendation: A now, B if real use shows a need.** A is a small planning check that replaces a misleading failure with a clear message. Confirm the behaviour on a KVM host first.

- [ X ] Approve A
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments:

#### D8. How should baselines be supplied?

Addresses R7.

- **A.** Keep downloading from the mirror.
- **B.** Pin the helper's digest in the code and check it before running it.
- **C.** Do B, and also ship the helper with the release.

**Recommendation: C.** B closes the security gap, but a removed mirror file would still break installation. Packages for the baseline also come from mirrors, so each release should record which versions it was tested with.

##### What this means

A **baseline** is the clean Alpine disk that Thot prepares once and reuses for every student. To prepare it, Thot must install packages such as `bash`. It uses a small Alpine program, `apk.static`, called the **helper** here. Thot downloads the helper from Alpine's public server (the **mirror**) and runs it on your computer, under your account and outside any VM.

There are two separate problems.

**Problem 1: Thot does not check what it downloaded.** Suppose the mirror is compromised and serves a modified helper:

- **Today:** Thot runs it. It could read anything your account can read, including student files.
- **With B:** Thot already knows the fingerprint of the genuine helper. The modified file has a different one, so Thot stops with an error and never runs it.

"Pin the digest" means writing that expected fingerprint in Thot's code. Thot already does this for the Alpine disk image, but not for the helper.

**Problem 2: the file can disappear.** Thot asks for one exact version, and Alpine deletes old versions when it publishes new ones. This has already happened:

1. Thot was written to download version `3.0.12-r0`.
2. Alpine replaced it with `3.0.13-r0` and removed the old file.
3. Preparing a new baseline failed with "404, not found" until the code was changed.

Now imagine that you publish Thot in January and Alpine updates the helper in March. A colleague who installs your January release in April cannot run any Alpine assessment. Your own computer still works, because its baseline is already prepared, so you may not notice.

With C, the helper is inside the Thot release, so there is nothing to download and nothing that can disappear.

| Option | Modified helper | Helper removed from mirror |
| --- | --- | --- |
| A | Runs on your computer | Installation breaks |
| B | Rejected | Installation breaks |
| C | Rejected | Still works |

**What C does not solve:** `bash` and the other packages still come from the mirror, so the first preparation needs Internet access. Thot asks for them by name and gets the current version, so they do not cause the 404 above. Alpine's signatures protect them from modification. Their versions can differ between two installations, which is why each release should record the versions it was tested with.

**Cost of C:** the release is slightly larger, and updating the helper requires a new Thot release. The helper's open-source licence must also be respected when you redistribute it; check its terms first.

- [ ] Approve C
- [ X ] Other option
- [ ] Reject
- [ ] Defer

Comments: 
Whenever possible, use always last available version for baselines versions (alpine/debian). In any case, a platform configuration parameter should allow professor to use a specific URL when needed.
Packages are specific to each project and configured by professor. It is not possible for thot to know them in advance, so their signatures cannot be downloaded. For the list of packages, standard package management tools (apk or apt) should be used and considered secure.

**Reply:** I agree about the packages. Thot does not need to know them or their signatures in advance: `apk` and `apt` check each package with the keys of their distribution. My concern was only the **helper**, the program that Thot runs on your computer to download Alpine packages.

Your comment points to a better solution than option C: **use `apk` inside the Alpine disk image, as Thot already uses `apt` inside the Debian one.** Then no helper is needed on your computer, and both problems disappear: nothing unchecked runs under your account, and there is no fixed helper version to disappear.

For the images, part of what you ask already exists:

| Your requirement | Today | Change needed |
| --- | --- | --- |
| Specific URL | The platform profile, such as `/etc/thot/platforms/alpine.yaml`, has `image.url` and a mandatory `image.sha512` | Make the digest optional for your own URL, with a warning |
| Latest version | Not available; the profile names one exact image | Add it as the default |

"Latest" needs one precaution. Suppose group A takes an exam on Monday and group B on Thursday, and Debian publishes a new image on Wednesday. The two groups would be tested on different systems, and a command might behave differently. I therefore propose:

1. A new run uses the latest image of the tested branch, for example Debian 13 but not automatically Debian 14.
2. Each run records the exact image it used, and does not change it if the run is resumed.
3. If the server cannot be reached, Thot uses the last prepared image and says so.
4. When all groups must use the same system, the professor sets a specific URL.

**The cost:** Thot can no longer compare the latest image with a fingerprint in its own files. It must trust the one published by Alpine or Debian. This is the same trust you already accept for packages.

- [ ] Approve this proposal
- [ ] Change it

Comments:
By default the latest version is always used. If a specific version needs to be used, professor should configure the specific URL of the baseline. This URL can be part of the frozen image of each run so professor can always consult which image was used for the run (maybe add specific version downloaded if possible).
Another platform will be added: kvm-custom. kvm-custom will allow professor to provide its own ova so a customized sandbox environment will be used for tests.

**Final rule:** Agreed. The latest version is always the default, with no limit to a tested branch. To fix a version, the professor configures its URL. Each run records the URL, the exact version when it can be identified, and the digest of the image. A resumed run keeps its original image.

One thing to know when building this: the Debian preparation has the name of version 13 (`trixie`) written in its code. It must read the version from the image instead, or Debian 14 would receive packages from Debian 13.

**`kvm-custom`** is added to the `v1.0.0` list in D12. It needs a short design record that answers:

- What must the OVA contain? At least a supported Linux system in which Thot can install its agent.
- Who installs the packages: the professor beforehand, or Thot?
- How is it told apart from a **student's** OVA? The professor's OVA is trusted and is the test environment; a student's OVA is the work being tested.

#### D9. Is sequential execution acceptable?

Addresses R8.

- **A.** Accept it for now and document expected durations.
- **B.** Run several students in parallel, with a configurable limit.

**Recommendation: A.** Parallel guests affect timeouts, memory, recovery and the scheduler, so they should follow D1, D2 and C09. Separately, stop charging baseline preparation to the first student; that is a contained fix.

- [ X ] Approve A and the preparation fix
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments:

#### D10. How long should student data be kept?

Addresses R10.

- **A.** Leave it to the professor and document the risk.
- **B.** Freeze only the CSV columns the assessment uses, and add an explicit command to delete a run.
- **C.** Do B, and add automatic expiry.

**Recommendation: B.** Collecting less data is the simplest protection. Automatic deletion of grading evidence is risky. Check your institution's retention rules, including appeal periods, before choosing.

- [ X ] Approve A
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments (institutional retention period, if known): professor is owner and responsible for student data. thot can warn but never impose a policy.

#### D11. How should test crashes be reported?

Addresses R11.

- **A.** Leave code 101 as it is.
- **B.** Catch crashes in internal tests and return a separate reserved code.

**Recommendation: B.** The published meaning of 101 stays the same. Finish C06 in the same change so that no decision depends on error text.

- [ X ] Approve B
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments:

#### D12. What is in the first production release?

Addresses R12 and the qualification gaps, and supports C14.

| Capability | Evidence available | Proposed status |
| --- | --- | --- |
| Bash on Alpine, local files | Qualified, with crash and reboot trials | Supported after rerunning on the release revision |
| Google Drive delivery | Expiry and interruption not tested | Experimental |
| OVA on Debian | One successful run; recovery and isolation not qualified | Experimental |
| HTTP, REST and student Internet access | Not tested against live services | Experimental |
| VirtualBox | Not available in the current product | Excluded |

**Recommendation: adopt this table,** publish it in the README and have the CLI warn when an experimental feature is used. Sign the release archive, and verify the signature in the installer.

- [ ] Approve table and signing
- [ X ] Other option
- [ ] Reject
- [ ] Defer

Comments (changes to the table):
1st release (production version) should include:
- kvm-alpine, kvm-debian, local platforms
- All currently implemented tests (including ova,http, rest, virtualbox)
- Google delivery
- Web CLI (same funcionality as CLI)

**Reply:** Understood: this is the list for `v1.0.0`, not for the next release. It replaces the table above. What remains for each item:

| Feature | Situation today | Needed for `v1.0.0` |
| --- | --- | --- |
| `kvm-alpine` | Works; qualified on an earlier revision | Repeat the tests on the final version |
| `kvm-debian`, OVA tests | Work; one real OVA run | Test recovery and isolation |
| HTTP and REST tests | Work with simulated services | Test with real services |
| Google Drive | Implemented | Test expired access and interrupted downloads |
| VirtualBox tests | **Not available:** the four operations are not in the current product | Design the isolation, build and test |
| Local platform | Not built | Build, with a warning on each use |
| `kvm-custom` platform (D8) | Not built | Design, build and test |
| Container platform (D13) | Not built | Build and test |
| Web interface | Only a placeholder page in `web/` | Build, using the same engine as the CLI |

**Local platform, decided:** it is intended for two situations, and Thot shows a warning whenever it is used.

| Situation | Example |
| --- | --- |
| The tests do not run student programs | Analysing submitted PDFs |
| Thot itself runs inside a sandbox | Thot installed in a VM used only for grading |

Thot cannot verify either condition, so the professor is responsible for choosing this platform correctly. The warning should say: "Tests run directly on this computer. Do not use this platform to run student programs unless Thot is inside a VM." Even a PDF is a file from a student, so the programs that read it should be kept up to date.

ADR 0013 currently requires explicit approval for each run on the local platform. It must be changed to a warning.

The next test release can include what already works. Signing the release archive can wait until `v1.0.0`.

### Settle alongside

#### D13. Build or drop unbuilt promises?

Several documents promise features that do not exist: the signed evidence archive, container and local platforms, and the guest credential template in ADR 0013.

- **A.** Build them for this release.
- **B.** Remove them from the current documents and keep them in one list of future ideas.

**Recommendation: B.** A signed archive may be worth revisiting for grade appeals, but it needs a named use and a plan for managing keys.

- [ ] Approve B
- [ X ] Other option
- [ ] Reject
- [ ] Defer

Comments (features to keep):
Container and local platforms should be included in this release. The rest are future ideas.

**Reply:** Recorded as "included in `v1.0.0`", together with the web interface from D12. The signed evidence archive and the guest credential template move to the list of future ideas. Until each feature exists, the documents should mark it as "planned for `v1.0.0`".

#### D14. How should the documentation be organised?

Extends C13.

- **A.** Correct individual errors as they are found.
- **B.** Separate three kinds of document: the current product, decisions and history. Current documents describe only what works at that revision.

**Recommendation: B.** Start with the professor guide, because its errors affect users directly. Test its commands from a clean installation.

- [ X ] Approve B
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments:

#### D15. When should automated checks run?

- **A.** Only when a release is tagged, as now.
- **B.** On every push, on GitHub: formatting, lint, tests and documentation links.
- **C.** On your computer, before each commit or push.

**Recommendation: C, with B as a safety net,** after fixing the current lint error. KVM qualification stays a manual step on a suitable host.

##### What this means

An automated check is a set of commands that GitHub runs for you on its own computers. Thot already has one, but it starts only when you create a version tag such as `v0.2.1`, at the moment you want to publish.

**A real example from this repository:**

1. On 23 December, commit `50120a2` added an eighth parameter to the function `match_candidate`. The project's lint rules allow seven.
2. The code compiles and its tests pass, so nothing looked wrong.
3. The error is still there. I found it only because I ran `make lint` for this review.

| | Option A: only on a tag | Option B: on every push |
| --- | --- | --- |
| When you find out | On release day, when publication fails | Minutes after pushing the commit |
| What you must search | Every commit since the last tag, currently 119 | The commits you just pushed |
| State of your memory | You may have written it weeks ago | You have just written it |

**What would run on each push:**

| Check | Example of what it catches |
| --- | --- |
| Formatting | Code not formatted with `make fmt` |
| Lint | The `match_candidate` error above |
| Tests | A grading change that turns a pending result into zero |
| Documentation links | The five missing files listed in section 4.4 |

**What would not change:**

- You can still commit and push as you do now. By default, a failed check shows a red mark on GitHub and does not block or undo anything.
- Nothing is published. Releases still need a tag.
- No student VMs are started, so tests with real VMs remain manual.

**Cost:** one small configuration file and some GitHub computing time per push. If the repository is private, check your account's limits for that time.

- [ X ] Approve C and B
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments: is it possible to check that kind of errors locally before commiting?

**Reply:** Yes. I have added it as option C and now recommend it. The same commands work on your computer without GitHub:

| Command | What it does | Time measured here |
| --- | --- | ---: |
| `cargo fmt --all -- --check` | Reports badly formatted code without changing it | 1 s |
| `make lint` | Finds errors such as the one in `match_candidate` | 22 s |
| `make test` | Runs all the tests | 62 s |

These times reuse earlier compilation. The first run takes longer, and `make lint` currently stops at its error, so a complete pass may also take longer.

You do not need to remember them. Git can run a script automatically at certain moments, called a **hook**. I propose:

| When | What runs | Why |
| --- | --- | --- |
| `git commit` | Formatting | It takes a second, so it does not interrupt you |
| `git push` | Formatting, lint and tests | About a minute and a half, before the code leaves your computer |

If a check fails, Git stops the commit or push and shows the error. In an emergency, `git push --no-verify` skips the checks.

**Example:** with this in place, pushing commit `50120a2` would have stopped with "this function has too many arguments (8/7)", and you would have fixed it that day.

The scripts would be stored in the repository, but each new copy of the repository needs one command to activate them. That is why B is still useful: GitHub catches the cases where the hook is not active or was skipped.

#### D16. When should the engine be restructured?

Addresses R13 and gives C09 a place in the order of work.

- **A.** Before any other change.
- **B.** After D1–D5 have tests, and before adding operations or parallel execution.

**Recommendation: B.** D1–D5 will define the behaviour that the restructuring must preserve.

- [ X ] Approve B
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments:

#### D17. What if a failed test blocks the next one?

Added during the final review, while checking the consequences of D3. It follows from the [grading code](../crates/thot-engine/src/grading.rs#L841); I did not reproduce it with a run.

**Example:** an assessment has two tests, and the second one requires the first:

1. `compile`: compiles Ana's program.
2. `run`: runs it. Requires `compile`.

Ana's program has a syntax error, so `compile` finishes with exit code 1. Thot does not start `run`, which is correct. But the check on `run` then stays **pending**, and so does every grade that uses it. Nothing failed in the infrastructure: Ana's program simply does not compile.

After D3, a test timeout would cause the same problem. So does a check that expects JSON when the student's program prints something else.

- **A.** Keep the result pending.
- **B.** If the cause is the student's work, the check is not met. If the cause is the infrastructure, the result stays pending.

**Recommendation: B.** It applies the principle you set in D3: a student's failure is a normal result, and only infrastructure problems leave a grade pending. A missing submission keeps its current treatment.

- [ X ] Approve B
- [ ] Other option
- [ ] Reject
- [ ] Defer

Comments:

## 6. Decision summary

| ID | Decision | Recommendation | Your decision | Date |
| --- | --- | --- | --- | --- |
| D1 | Meaning of a failed run | Separate run state from student problems | Approved | 2026-12-26 |
| D2 | Rerunning one student | Add `--student`, then linked retries | Approved: B, then C. C changed after closing: retry inside the same run | 2026-12-26 |
| D3 | Grading timeouts | Explicit rule per check, pending by default | Infrastructure timeouts stay pending; a test timeout is a normal result for the checks | 2026-12-26 |
| D4 | Run identity | Identifiers instead of absolute path | Store only relative paths | 2026-12-26 |
| D5 | Changes that block regrading | Only those affecting evidence | Approved | 2026-12-26 |
| D6 | Large data storage | Separate files, incremental progress | Approved; YAML holds only relative references | 2026-12-26 |
| D7 | Retries with an imported VM | Reject during planning | Approved | 2026-12-26 |
| D8 | Baseline supply | Use `apk` inside the image; no helper on the host | Always the latest image, or a specific URL; use `apk` and `apt`; add `kvm-custom` | 2026-12-26 |
| D9 | Sequential execution | Accept for now; fix preparation time | Approved | 2026-12-26 |
| D10 | Student data | Keep fewer columns; add run deletion | Option A: the professor decides; Thot may warn | 2026-12-26 |
| D11 | Test crashes | Separate reserved code | Approved | 2026-12-26 |
| D12 | First production release | Bash on Alpine supported; signed archive | Own list for `v1.0.0`; next release is a test release | 2026-12-26 |
| D13 | Unbuilt promises | Remove from current documents | Containers and local (with a warning) in `v1.0.0`; the rest are future ideas | 2026-12-26 |
| D14 | Documentation | Separate current, decisions and history | Approved | 2026-12-26 |
| D15 | Automated checks | Run locally before pushing, and on GitHub | Approved | 2026-12-26 |
| D16 | Engine restructuring | After D1–D5 | Approved | 2026-12-26 |
| D17 | Tests blocked by a failed test | Count as not met | Approved | 2026-12-26 |

The register in the [closure plan](history/on-demand-architecture-migration/007-migration-closure.md) also needs attention. C01–C07 have no box ticked, although C01–C05 are recorded there as implemented.

## 7. Suggested order of work

This order follows your decisions. Test releases can be published after any step.

| Step | Work | Done when |
| --- | --- | --- |
| 1 | Fix lint, add automated checks (D15) | All checks pass on `main` |
| 2 | Run state, `--student`, timeouts, blocked tests, relative paths, regrading (D1–D5, D17) | A synthetic class with one timeout and one platform fault can be finished, graded, moved and regraded |
| 3 | References in YAML, baselines, retries, test crashes, preparation time (D6–D9, D11) | The R5 measurements no longer grow with class size, and Alpine is prepared without a host helper |
| 4 | Rewrite the professor guide and correct the documents (D13, D14) | A new user completes the walkthrough from a clean installation |
| 5 | Restructure the engine (D16) | Existing evidence and grades are unchanged |
| 6 | Add the `v1.0.0` features one by one: local, containers, `kvm-custom`, VirtualBox, web interface (D12) | Each one has its own design decision and tests |
| 7 | Test the exact `v1.0.0` version on real hosts and sign it (D12, C14) | Every feature in the D12 list links to passing evidence |

Step 5 comes before step 6 because adding a platform to the current engine requires changes in several places. Steps 2 and 3 change saved files, so complete them before `v1.0.0`.

## 8. Closing check

Closing this review means that the decisions are taken. It does not mean that the problems are fixed: no code has changed.

| Condition | State |
| --- | --- |
| Every decision has an answer | Yes, D1–D17 |
| Decisions do not contradict each other | Yes |
| Every finding has a decision or a place in the plan | Yes, with the table below |
| Sign-off by the maintainer | Yes, in section 9 |

Four findings had no decision of their own. They are assigned as follows:

| Finding | Where it goes |
| --- | --- |
| R9. Long downloads may block the agent | Test in step 3, together with C11 |
| R14. `serde_yaml` may be unmaintained | Check in step 3, when the saved format changes |
| R15. Upgrading during a run | Add an installer warning in step 3 |
| R16. One contributor | No action; it is a reason to add features one at a time |

**After closing,** the decisions must be copied to the documents that developers follow, as part of step 4:

| Document | Change |
| --- | --- |
| [ADR 0013](decisions/0013-acquisition-boundary-and-risk-authorization.md) | Local platform: a warning instead of approval for each run |
| [ADR 0014](decisions/0014-detached-run-supervision-and-recovery.md) | Meaning of a failed run (D1) |
| [Domain model](domain-model.md) | YAML files refer to `stdout` and `stderr` instead of containing them (D6) |
| [Requirements](requirements.md) | Timeouts and blocked tests (D3, D17), and the `v1.0.0` list (D12) |
| [Configuration](configuration.md) | Latest image by default, optional digest (D8) |
| New ADRs | One for each new platform, and one for the web interface |

## 9. General comments and sign-off

**Findings you disagree with:**

**Missing risks or context:**

**Other comments:**

**Outcome:**

- [ ] Accepted
- [ X ] Accepted with changes
- [ ] Needs another review

**Reviewer and date:**
Carlos Barahona, 26/12/2026
