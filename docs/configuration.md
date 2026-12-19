# Thot configuration architecture

## 1. Introduction

This document defines the YAML configuration contract for the on-demand architecture. The examples below show the `thot.project/v1`, `thot.instance/v1`, and `thot.assessment/v1` project split. Flat `thot.dev/v4` and legacy daemon configurations describe older entry paths; the on-demand first release targets v1 and does not promise coexistence or an automatic conversion tool. Migration work for an existing project must preserve its source and be reviewed before it is replaced.

**For professors.** Start with [the assessment](#the-assessment). A project initializer should create the project marker, select the standard platform and create the first group. Roster and assignment tools should maintain the group file. For routine changes to tests, resources, criteria or grades, edit only `definition/assessment.yaml`. Reuse it next term by creating another group.

**For operators.** Install the release defaults and platform profiles together. Put workstation preferences in the system file. A professor can keep personal preferences across projects. The [precedence rules](#2-files-and-precedence) explain which settings a project can change.

**For developers.** The [field reference](#4-reference) defines a closed set of core properties. [Validation and acceptance cases](#5-validation-and-acceptance-cases) describe how independent tools and the engine should agree. The file split, property spelling, bounds and example operations below are proposed decisions where the existing [architecture policies](architecture-questions.md#closed-implementation-policies) leave details open.

## 2. Files and precedence

| File | Presence and owner | Scope |
| --- | --- | --- |
| `/etc/thot/defaults.yaml` | Required, release-managed | Baseline values for every project |
| `/etc/thot/platforms/<profile>.yaml` | Required for each selected profile, installed by release or operator | One provider, pinned guest image and reusable platform defaults |
| `/etc/thot/system.yaml` | Optional, operator | Machine-wide overrides and host capabilities |
| `$XDG_CONFIG_HOME/thot/config.yaml` | Optional, professor, fallback `~/.config/thot/config.yaml` | Preferences for this account on the host |
| `<project>/project.yaml` | Required, initializer or project maintainer | Project identity and defaults shared by groups |
| `<project>/instances/<group-id>/instance.yaml` | Required for the selected group, roster and assignment tools or professor | Group defaults, students, sources and assignments |
| `<project>/definition/assessment.yaml` | Required, professor | Highest-priority defaults, platform instances, workflow and grading |

The last three files are the portable configuration. A single group needs no selection argument. With multiple groups require an explicit group ID. Use an explicitly supplied project root or walk up from the working directory to the nearest `project.yaml`. An invalid nearest marker is an error. Read only the chosen group. Independent definition validation may omit group resolution and must report which checks remain.

### Resolution algorithm

1. Load each document separately. Check its own version, expand includes, and validate the shape of the resulting document. An absent optional file contributes an empty mapping. Report unreadable files and malformed YAML even if a higher layer would replace a value.
2. Select each platform's profile from its explicit `profile`, otherwise from `settings.default_profile` in defaults → system → user → project → instance → assessment, taking the last supplied value. Profile names come from filenames. Profiles cannot select other profiles.
3. For each platform merge **release defaults → selected profile → system → user → project → selected instance → assessment → platform entry → individual test**. Apply only fields legal at each scope. A platform entry can override `platform` and `test` settings. A test can override test settings. Profile settings apply only to platforms using it. Resolve common settings once. A more specific value in a lower file never defeats a higher file's override of the same leaf.
4. Recursively merge mappings. Replace sequences and scalars wholesale. An explicit empty list clears an inherited list. An empty map inherits its existing keys. Omission inherits. Reject null except where the reference explicitly allows it. Treat each parameter binding, source and filter expression as one value when merging includes. Reject conflicting variant keys after composition.
5. Apply the reference fallback for any still absent optional value. Check the effective configuration against host capabilities, operation contracts, resource limits and references. Fail with the field path and source file when incompatible. Never silently lower the requested resources or change providers.
6. Freeze the selected execution configuration and its origins before authorization. Execute that plan until completion. Later execution changes affect subsequent runs; assessment-only changes can be applied to a terminal run with `thot run checks` under the digest rule below. The CLI and Web backend use the same resolver. Launch arguments select a project, group or approval for a particular plan. Environment variables and `.env` files supply no additional v1 assessment overrides.

Run snapshots separate test execution from assessment. `snapshots/effective-plan.yaml` contains the immutable execution plan and its `digest`; `snapshots/evaluation-plan.yaml` contains the evaluation definitions, compiled rules and its independent `digest`. Evaluation can be recomputed in place after execution with `thot run checks [RUN_ID]`: Thot compiles the current project assessment, requires the workflow nodes, roster, and delivery assignments to match the run, then updates the evaluation snapshot and derived results from already captured observations. The original execution plan and digest remain unchanged. Current host binary hashes and platform setup do not block reevaluation because the command uses saved evidence and does not dispatch tests. The command does not rerun tests or create another run. Legacy combined snapshots remain readable; their first reevaluation writes the v2 execution snapshot and separate evaluation snapshot.

The selected profile kind must appear in the system-owned `host.providers` allowlist and have an installed platform catalog entry. Project and assessment layers cannot grant provider or sharing capabilities. Provider-specific operation implementations are selected from that kind; an operation absent from the provider map is rejected during planning. This check is independent of whether the operator has enabled the provider. Provider enablement never installs or qualifies a provider by itself. `host.allow_sharing: true` is required when the effective `platform.input_mode` is `share`; the provider must also implement read-only sharing. Unsupported profiles, operations, firmware, network mappings, resource ceilings, or sharing requests fail before guest allocation.

**Scope boundaries.** The assessment has the final say on every shared configuration value. Project identity, provider implementation, installed capabilities, roster data and approval records each have a single owner. They are outside the override chain. For example, an assessment can request a supported network policy or a larger disk. It cannot grant host privileges, enable unavailable capabilities, change a binary digest or approve its own risks. Reject an unsupported request before starting a guest.

**Worked override.** In the examples below the test timeout goes from 60 seconds in the release to 90 in the profile, 120 on the host, 100 for the user, 150 in the project, 180 for the group and 200 in the assessment. The platform sets 210 and the observation sets 15. The copy node has 210 seconds. Its 3600-second transfer limit cannot extend that deadline. Removing the observation override restores 210. Removing the platform override as well restores 200. The group changes RAM while preserving the inherited disk size.

### Composition and paths

Every root accepts an optional `include` list, default `[]`. Each item has exactly one required string `path`, for example `include: [{path: common.yaml}]`. Resolve relative to the declaring file. Stay within the project root for project files, the account configuration directory for user files and `/etc/thot` for installed files. Reject absolute paths, escapes through links, cycles and duplicate keys in one YAML mapping. Expand depth-first in list order, then merge the declaring file last. Fragments inherit the enclosing schema and may contain nested includes. Only the root declares the version. Include is composition within one layer. It does not import another layer's authority.

Use UTF-8 YAML 1.2, one mapping per file. Reject custom tags, merge keys, aliases and unknown fields. Quote IDs with leading zeros, versions, regexes and values resembling booleans. Use project-relative paths for project assets unless specified otherwise. Never resolve a student-provided string as a host path. Keep raw credentials outside YAML, snapshots and logs. Private token stores, binary manifests, JSON component messages, run records and generated reports are runtime data. All editable configuration in this design is YAML. CSV roster data can be imported into the group by a tool.

## 3. File examples and property summaries

### Delivery source catalogue and roster

Delivery intake inputs are kept separate from the generated group instance. `sources.yaml` defines reusable delivery sources; `students.csv` is the professor-provided roster. The CLI infers the project from the current directory and the group only when there is one group. When either inference is ambiguous, pass `--project PATH` or `--group ID`; when no unique source can be inferred, select one with `--source ID`.

```yaml
schema_version: thot.sources/v1
sources:
  submissions:
    kind: gdrive
    folder_url: https://drive.google.com/drive/folders/REPLACE_WITH_FOLDER_ID
    extensions: [.ova]
```

`thot deliveries guess [--project PATH] [--group ID] [--source ID] [--student ID]`
inventories the configured sources and writes `instances/<group>/instance.yaml`.
Local sources default to the group's `deliveries/` directory and inventory it
recursively without following symlinks. Drive inventory covers ordinary files
directly in the configured folder. Use `--source` to inventory just one source.
An existing instance is backed up as `instance.bak_<date>_<time>` before replacement.

The command matches filenames against student IDs, names, and email addresses.
Use a delivery ID that matches the extension, such as `ova` or `pdf`, or set
`sources.<id>.delivery` to a logical delivery for a source dedicated to one role.
If the assessment declares only one delivery, that role is the default.
A source's optional `extensions` limits automatic matching. Files outside that
filter still appear in the instance and the review list.

The command reports unassigned files with reasons and lists students with no
assignment. Every inventoried file appears once in `assignments`. To review an
unassigned file, replace its empty `student_id` with a roster ID. If its resource
key is empty, replace that with the intended delivery ID as well. A student can
receive several different delivery roles, including in separate rows. For two
files competing for the same role, select one and leave the other blank.
Blank rows remain in the instance for review and produce no student assignment.
`--student` keeps the selected student in the generated roster and limits
automatic assignments to that student, while retaining other inventoried
files as unassigned. Review the backup before rerunning a guess over manual edits.

Roster CSV headers may identify student ID, name, and email using common English, Spanish, or Catalan labels. If the CSV omits a dedicated full-name field, given name and surname columns are combined. Keep the CSV as the only authored roster source; do not copy roster data into a second hand-maintained file.

Use these examples together. The release image identity is taken from the repository's [sandbox defaults](../deploy/sandbox-defaults.yaml). The example assumes a release providing the proposed delivery operations and an instructor-supplied executable that prints the file's line count as text. No real student data or credentials are required.

### Release defaults

`/etc/thot/defaults.yaml` gives a small workstation a conservative starting point. Upgrades replace this file. Keep local changes in the following layers.

```yaml
schema_version: thot.defaults/v1
settings:
  default_profile: alpine
  language: en
  test: {timeout_seconds: 60, retries: 0}
  delivery: {max_bytes: 134217728, max_files: 10000}
  platform:
    resources: {cpus: 1, memory_mib: 512, disk_gib: 8}
    network: {student_tests: allow}
```

| Section | Properties and purpose |
| --- | --- |
| Root | Required version and settings, optional includes |
| Settings | Profile ID, language, runtime, delivery limits, platform and test defaults. See [shared settings](#shared-settings). |

### Sandbox profile

`/etc/thot/platforms/alpine.yaml` describes a reusable guest. Operators can install another profile under a distinct filename, for example `debian-libvirt.yaml` for guestfs work. A profile is shared across courses. Keep course scripts in the project.

```yaml
schema_version: thot.platform/v1
kind: kvm-alpine
image:
  distribution: Alpine Linux
  release: "3.24.1"
  architecture: x86_64
  url: https://dl-cdn.alpinelinux.org/alpine/v3.24/releases/cloud/generic_alpine-3.24.1-x86_64-bios-cloudinit-r0.qcow2
  sha512: "8d756f6fc7653daa4fb4e2e213d8a66007bcb1e5a846e28891af62c47b90685c694486c2746099ad99e9e8f5278db76b69d11dfe1e9361aa4c8406df16929a9c"
firmware: bios
settings:
  platform:
    preparation: {packages: [bash]}
  test: {timeout_seconds: 90}
```

| Section | Properties and purpose |
| --- | --- |
| Root | Version, include, provider kind, image, firmware, template packages and settings |
| Image | Distribution, release, architecture, HTTPS URL and SHA-512 pin |
| Settings | Platform and test defaults for this profile |

### System configuration

`/etc/thot/system.yaml` describes the host. This example restricts selection to the installed Alpine provider. Host capability declarations require verification during preflight. Set `allow_internet: false` to reject assessments requesting `student_tests: internet`. The default is `true`, but Internet access still requires explicit assessment configuration and run approval.

```yaml
schema_version: thot.system/v1
host:
  providers: [kvm-alpine]
  allow_internet: true
  max_cpus: 4
  max_memory_mib: 8192
  max_disk_gib: 100
settings:
  test: {timeout_seconds: 120}
```

| Section | Properties and purpose |
| --- | --- |
| Root | Version, include, host, supervisor and shared settings |
| Host | Providers, CPU, memory and disk ceilings, sharing, guest token and Internet capabilities |
| Supervisor | Approval timeout and restart budget |

### Personal configuration

`~/.config/thot/config.yaml` lets a professor choose the report language, normal timeouts and service restart preferences once.

```yaml
schema_version: thot.user/v1
supervisor: {restart_attempts: 3}
settings:
  language: es
  test: {timeout_seconds: 100}
```

| Section | Properties and purpose |
| --- | --- |
| Root | Version, include, supervisor and shared settings |
| Supervisor | Account overrides of authorization timeout and restart attempts |

### Project configuration

`project.yaml` identifies the project and supplies defaults across semesters. Standard paths are fixed so a copied project remains discoverable.

```yaml
schema_version: thot.project/v1
project_id: text-lab
name: Text processing lab
settings:
  test: {timeout_seconds: 150}
  platform:
    resources: {disk_gib: 8}
```

| Section | Properties and purpose |
| --- | --- |
| Root | Version, include, stable project ID, display name and shared settings |

### Group instance

`instances/autumn/instance.yaml` binds a reusable logical input to each student's source. The professor places one file at `instances/autumn/deliveries/001/answer.txt`. The second assignment intentionally references an absent file so the missing-work rule can be checked.

```yaml
schema_version: thot.instance/v1
group_id: autumn
settings:
  test: {timeout_seconds: 180}
  platform:
    resources: {memory_mib: 1024}
sources:
  inbox: {kind: local}
students:
  - {student_id: "001", name: Example One}
  - {student_id: "002", name: Example Two}
assignments:
  - student_id: "001"
    resources:
      answer: {source: inbox, locator: "file:001/answer.txt"}
  - student_id: "002"
    resources:
      answer: {source: inbox, locator: "file:002/answer.txt"}
```

| Section | Properties and purpose |
| --- | --- |
| Root | Version, include, group ID, settings, sources, students and assignments |
| Sources | Named local directory or Drive folder |
| Students | ID, display name, email and custom properties |
| Assignments | Student or group, named resources with source, locator and optional display name |

### The assessment

`definition/assessment.yaml` is the professor's main file. The question is whether a submitted file has exactly three lines. The test measures the count. The check decides whether it meets the criterion. Change the regex to change the criterion, or the rubric scale to change the points available. The file remains independent of student names and source locations.

```yaml
schema_version: thot.assessment/v1
settings:
  test: {timeout_seconds: 200}
deliveries:
  answer: {kind: file}
extern:
  count:
    path: definition/extern/count-lines
    parameters:
      input: {kind: file, required: true}
platforms:
  - id: lab
    profile: alpine
    platform:
      network: {student_tests: deny}
    test: {timeout_seconds: 210}
    tests:
      - id: fetch
        test: delivery/acquire
        parameters: {delivery: answer}
      - id: copy
        test: delivery/transfer
        requires: [{delivery: answer}]
        parameters: {delivery: answer}
      - id: count-lines
        test: extern/count
        requires: [copy]
        parameters: {input: {delivery: answer}}
        timeout_seconds: 15
checks:
  length:
    tests: [count-lines]
    operation: regex
    parameters: {field: stdout, pattern: '^3\s*$'}
marks:
  correct: {inputs: [length]}
rubrics:
  content:
    scale: 10
    criteria:
      - {input: correct, weight: 1}
grades:
  final: {rubrics: [content], scale: 10, not_delivered_mark: null}
```

| Section | Properties and purpose |
| --- | --- |
| Root | Version, include, name, settings, deliveries, extern, platforms, checks, marks, rubrics, grades and reports |
| Deliveries and extern | Logical input kinds, executable path and digest, typed parameters and declared artifacts |
| Platforms | ID, profile, platform overrides, test defaults and ordered tests |
| Tests | ID, operation, parameters, prerequisites, timeout, retries, stream limits and filters |
| Checks and marks | Observations, operations, parameters, applicability, inputs, calculation, weights, formula and rounding |
| Rubrics and grades | Criteria, rubrics, calculation, weights, scale, applicability, rounding and missing-work policy |
| Reports | Formats, projection and language through shared settings |

For a different course using only packaged operations omit `extern`. For an observation-only trial omit all four scoring sections. Adding an explicit final `delivery/release` node permits early host cleanup after the last consumer. Without it the acquired copy survives until explicit cleanup.

## 4. Reference

| File | Detailed property tables |
| --- | --- |
| All files | [Root properties](#root-schemas), [shared settings and limits](#shared-settings) |
| System and personal files | [Host capabilities and service preferences](#system-and-account) |
| Sandbox profiles | [Image and firmware](#profile-identity-and-guest-construction), [resources, preparation and networking](#platform-settings) |
| Project and group | [Project identity](#root-schemas), [roster, sources and assignments](#instance-data-and-source-identities) |
| Assessment workflow | [Inputs and external operations](#assessment-inputs-and-external-operations), [platforms and tests](#ordered-workflow-and-test-settings), [bindings](#parameter-bindings) |
| Assessment scoring | [Checks and marks](#checks-and-marks), [rubrics, grades and reports](#rubrics-grades-and-reports) |

**Reading the tables.** R means required, C means required under the stated condition, and O means optional. For an optional mapping, omission inherits the mapping, then uses its child defaults. A dash means no default is applicable. Each property in a grouped row has the same rule unless individually specified. Empty lists and mappings are written `[]` and `{}`. All ranges are inclusive. Byte counts are integers, MiB and GiB are binary units, and timeouts are whole seconds.

An **ID** is a case-sensitive string of 1–64 ASCII letters, digits, underscores or hyphens starting with a letter or digit. Map keys naming profiles, groups, projects, resources, tests, outputs or evaluation items are IDs. Student IDs are nonempty Unicode strings up to 256 UTF-8 bytes. Preserve their original spelling and encode them reversibly for filenames. Reject collisions with reserved paths. A **label** is a nonblank string of up to 256 characters. A **digest** is lowercase hexadecimal, 64 characters for SHA-256 or 128 for SHA-512. A **duration** is 1–86400 seconds. Reject negative, nonfinite and out-of-range numbers.

### Root schemas

The following lists are exhaustive. Each root also accepts the common include list. Use the exact version literal shown. Unknown versions fail before applying defaults.

| File | Property | Rule and fallback | Purpose and valid values |
| --- | --- | --- | --- |
| All | `schema_version` | R | Exact schema identifier for this file |
| All | `include[].path` | O list `[]`, R per item | Relative YAML fragment path, subject to composition rules |
| Defaults | `schema_version`, `settings` | R both | `thot.defaults/v1`, shared settings mapping |
| Profile | `schema_version` | R | `thot.platform/v1`, fields below |
| System | `schema_version`, `host`, `supervisor`, `settings` | R version, O others `{}` | `thot.system/v1`, host availability, service preferences, common overrides |
| User | `schema_version`, `supervisor`, `settings` | R version, O others `{}` | `thot.user/v1`, override system service and runtime preferences |
| Project | `schema_version`, `project_id` | R both | `thot.project/v1`, stable ID used in plan and resource ownership |
| Project | `name`, `settings` | O project ID, `{}` | Display label and shared overrides |
| Instance | `schema_version`, `group_id`, `students` | R all | `thot.instance/v1`, ID matching directory, roster list |
| Instance | `settings`, `sources`, `assignments` | O `{}`, `{}`, `[]` | Shared overrides, source map and assignment list |
| Assessment | `schema_version`, `platforms` | R both | `thot.assessment/v1`, nonempty platform list |
| Assessment | `name`, `settings` | O project name, `{}` | Report title and highest shared overrides |
| Assessment | `deliveries`, `extern`, `checks`, `marks`, `rubrics`, `grades`, `reports` | O each `{}` | Named declarations and output preferences defined below |

### Shared settings

All roots except profiles accept the full `settings` mapping. Profiles accept only `settings.platform` and `settings.test`. Keep common settings independent of any guest. With two platforms, overriding a platform's resources leaves the other's effective resources intact.

| Property under `settings` | Rule and fallback | Values and use |
| --- | --- | --- |
| `default_profile` | O `alpine` | Installed profile ID used when an entry omits its profile |
| `language` | O `en` | `en`, `es`, `ca` for localized reports and messages. Preserve observation bytes in their original language |
| `runtime`, `delivery`, `platform`, `test` | O each `{}` | Execution deadlines, intake bounds, sandbox settings and per-operation defaults |
| `runtime.host_command_timeout_seconds` | O 300 | Duration for a host provider command |
| `runtime.agent_idle_seconds` | O 120 | Duration without a heartbeat before treating the guest agent as unreachable |
| `runtime.guest_boot_timeout_seconds` | O 180 | Duration to obtain an authenticated guest connection |
| `runtime.transfer_timeout_seconds` | O 3600 | Duration per input or artifact transfer, in addition to the enclosing node deadline |
| `delivery.max_bytes` | O 134217728 | 1–68719476736 bytes per delivery, sum regular files for a directory |
| `delivery.max_files` | O 10000 | 1–100000 regular files per delivery, reject symlinks and special files |

The earliest active deadline wins. For a multi-gigabyte submission increase both the delivery limit and relevant test/transfer timeouts. A 25 GiB operation limit still applies if intake permits 64 GiB. Resource limits apply independently of capacity checks. Put writable runtime under `runs/<run-id>/runtime/`, shared immutable assets under `~/.cache/thot/` and temporary service sockets and locks under `$XDG_RUNTIME_DIR`. These locations follow [ADR 0012](decisions/0012-project-local-runtime-and-shared-caches.md). Legacy storage overrides have no equivalent in this schema.

Platform disk capacity is independent of delivery limits. Generic defaults reserve the platform's configured disk requirement only; they do not add the maximum possible student delivery size. Projects with disk-heavy operations should explicitly size `platform.resources.disk_gib` for their expected working set, while keeping `settings.delivery.max_bytes` as a separate intake bound.

### System and account

| Property | Rule and fallback | Values and use |
| --- | --- | --- |
| `host.providers` | O installed supported providers | Nonempty unique list of `kvm-alpine`, `kvm-debian`. Verify each selected provider on this host |
| `host.max_cpus` | O host logical CPU count | Positive integer, maximum vCPUs per guest |
| `host.max_memory_mib` | O half physical RAM rounded down | Positive integer MiB ceiling per guest. Also check currently available RAM |
| `host.max_disk_gib` | O 128 | Positive integer GiB ceiling per writable guest disk. This is a platform capacity ceiling; delivery limits are separate project settings |
| `host.allow_sharing` | O false | Boolean, permits supported read-only input shares |
| `host.allow_guest_credentials` | O false | Boolean, host authorization required with `platform.guest_credentials` before SSH guest credentials can be read |
| `supervisor.authorization_timeout_seconds` | O 300 | Duration to receive run-specific authorization. Expiry records a failed startup |
| `supervisor.restart_attempts` | O 5 | 0–20 automatic restarts per recovery episode. Zero disables automatic retry |

Only system and user files set supervisor preferences. The service must read them before starting an engine. The professor manages systemd lingering separately. Enforce one active assessment per professor account per host. A clean terminal exit ends recovery attempts. See [ADR 0014](decisions/0014-detached-run-supervision-and-recovery.md).

### Profile identity and guest construction

| Profile property | Rule and fallback | Values and use |
| --- | --- | --- |
| `kind` | R | `kvm-alpine` or `kvm-debian`, selects an installed provider |
| `image` | R | Complete image identity mapping, required before provisioning |
| `image.distribution` | R | Label identifying the guest OS, consistent with kind |
| `image.release` | R | Nonempty release string for cache identity and diagnostics |
| `image.architecture` | R | `x86_64` for these initial providers |
| `image.url` | R | Absolute HTTPS image URL without embedded credentials |
| `image.sha512` | R | Expected SHA-512 digest, verify before use |
| `firmware` | O `bios` | `bios` or `uefi` when supported by the image and host |
| `template_packages` | O `[]` | List of guest package names required by every use of this image |
| `settings` | O `{}` | Only platform and test defaults |

A profile selects the outer sandbox. An imported VM has separate settings supplied by its import operation. Use Debian for libguestfs inspection. Apply the Alpine kernel policy only to Alpine baselines. Pin the guest agent and provider implementation through the installed catalog. Use a fresh disposable student clone from the prepared baseline. Include image, provider, agent, firmware, packages, preparation scripts and effective preparation settings in cache identity. See [ADR 0006](decisions/0006-kvm-debian-provider-for-multiboot.md) and [ADR 0008](decisions/0008-alpine-no-kvmapf-kernel-policy.md).

### Platform settings

These are the complete children of `settings.platform` and `platforms[].platform`. Package names are nonempty strings accepted by the selected guest package manager. Pass them as package arguments. Reject options and shell expressions.

| Property | Rule and fallback | Values and use |
| --- | --- | --- |
| `resources`, `preparation`, `network` | O each `{}` | Guest capacity, course dependencies and phase policies |
| `resources.cpus` | O 1 | Positive integer up to host CPU ceiling |
| `resources.memory_mib` | O 512 | Positive integer up to host RAM ceiling. Check provider minimum |
| `resources.disk_gib` | O 8 | Positive integer up to host disk ceiling. Sets the writable platform guest disk and provider storage preflight; it does not include or infer student delivery sizes |
| `preparation.timeout_seconds` | O 900 | Duration for the entire preparation phase |
| `preparation.packages` | O `[]` | Ordered unique package names installed after template packages |
| `preparation.scripts` | O `[]` | Ordered list of preparation script mappings |
| `preparation.scripts[].path` | R per item | `builtin/<name>` installed script or project-relative file under `definition/`. Installed and personal layers may reference only built-ins |
| `preparation.scripts[].sha256` | O resolved file digest | Expected SHA-256, reject mismatches. Always record the resolved digest |
| `preparation.scripts[].timeout_seconds` | O 180 | Duration within the overall preparation deadline |
| `network.template_install`, `network.preparation` | O each `mirrors` | `mirrors` permits configured provider package mirrors only, `allow` enables sandbox connectivity, `deny` disables it |
| `network.student_tests` | O `allow` | `deny` disables guest networking. `allow` attaches an explicitly named isolated network when a network operation requires it. `internet` requests unprivileged userspace networking for the outer KVM guest, including Bash and external tests. Internet requests require `host.allow_internet: true`, reject named network defaults, and require per-run approval |
| `network.mappings` | O `{}` | Map logical OVA network labels to provider-approved sandbox network IDs. Reject unknown destinations |
| `network.default` | O disconnected | Selects the isolated sandbox network used by `allow` and OVA fallback mappings. `internet` requires this to be absent or `disconnected` |
| `student_timeout_seconds` | O 3600 | Duration per student on this platform, including retries |
| `input_mode` | O `transfer` | `transfer` requires a transfer node for each acquired guest input. `share` exposes verified staging read-only, subject to host and provider support |
| `guest_credentials` | O false | Boolean; requires system host authorization for `ssh/get_host_info` protected key references |

A higher-level package list replaces the whole lower list. Include all preparation dependencies still required by the course. Reject unsupported phase restrictions. Keep broker credentials on the host by default. `ssh/get_host_info` requires both credential settings and produces a `guest-credentials` plan risk. Its opaque references resolve to root-owned, read-only files provisioned in the guest baseline; the private key is group-readable only by the operation-specific `thot-credentials` group. Do not place credential contents in project configuration. Other guest token modes remain unavailable. See [ADR 0013](decisions/0013-acquisition-boundary-and-risk-authorization.md).

Script paths are resolved by their declaring layer. Project-authored scripts must be below `definition/`; system, account, profile, and release layers can name installed `builtin/<name>` scripts only. Reject symlinked path components and hard links, require a regular file, verify an optional declared digest, and always freeze the resolved bytes, SHA-256 digest, origin, order, and timeout in the run plan. Editing the source after planning does not alter that run.

### Instance data and source identities

A roster may be empty during authoring. Require at least one student to run. Resolve assignments per student even when a group submits one shared file. The source name identifies the configured inventory. The locator identifies the object inside it. The resource key identifies its role in the assessment.

| Property | Rule and fallback | Values and use |
| --- | --- | --- |
| `sources.<id>.kind` | R per source | `local` for a directory tree or `gdrive` for a Drive folder |
| `sources.<id>.path` | O `deliveries` for local only | Directory relative to the selected instance, either `deliveries` or a subdirectory such as `deliveries/moodle` |
| `sources.<id>.folder_url` | C Drive only | HTTPS Drive folder URL. Use the user's separately authorized account |
| `students[].student_id` | R | Unique student ID string, used to join assignments |
| `students[].name` | O student ID | Display label |
| `students[].email` | O absent | Single email address for identification and matching |
| `students[].properties` | O `{}` | Map of IDs to strings, booleans, finite numbers or lists of those scalars. Expose through `$.student.properties` |
| `assignments[].student_id` | C | Existing roster ID or blank for review. Exclusive with `student_ids` |
| `assignments[].student_ids` | C | Nonempty unique list of roster IDs for a shared assignment. Each student belongs to at most one assignment |
| `assignments[].resources` | R | Nonempty mapping from logical delivery ID to one source reference. The key may be blank on an unassigned row |
| `resources.<id>.source` | R | ID from this instance's sources |
| `resources.<id>.locator` | R | `file:<relative-path>` or `gdrive:<provider-id>` matching source kind. Reject traversal, ambiguous names and arbitrary URLs |
| `resources.<id>.name` | O inventory name when resolved | Display label. If supplied, check consistency with locator before acquisition |

**Local resolution.** Resolve the source path from `instances/<group-id>/` regardless of the working directory or include location. Resolve the part after `file:` from that source. For example, with `path: deliveries/moodle`, `file:team A/src/divide.sh` selects `instances/autumn/deliveries/moodle/team A/src/divide.sh` in autumn. Never search another instance or the project root. Drive IDs remain opaque.

Use literal UTF-8 names separated by `/` at arbitrary depth, including spaces and Unicode. Reject absolute or drive-qualified paths, backslashes, empty components, `.`, `..`, NUL and symbolic links in any component. Apply confinement to both source and locator, including directory contents during acquisition. Validate syntax when compiling and enforce confinement again while opening files. Preserve the full relative path. A basename alone cannot disambiguate submissions.

Inventory lists one directory at a time with complete source-relative locators. Exact acquisition requires no recursive inventory. A directory assignment covers its tree within the configured limits. A file assignment grants no access to siblings. Several resources can use one source, for example:

```yaml
resources:
  script: {source: inbox, locator: "file:student-01/divide.sh"}
  report: {source: inbox, locator: "file:student-01/docs/report.pdf"}
```

**Assessment boundary.** Only the instance stores source mappings. The assessment declares logical IDs and kinds, uses literal IDs in lifecycle parameters and binds inputs through `{delivery: script}`. Reject physical submission paths, locators and selectors used to bypass delivery bindings. Availability requires a verified acquisition for this run, student and delivery. Keep read-only originals outside staging and evidence. See [ADR 0015](decisions/0015-instance-deliveries.md).

Drive folder URLs are validated offline as canonical `https://drive.google.com/drive/folders/<ID>` links. Assignment locators carry only opaque IDs (`gdrive:<ID>`); the engine does not fetch files during validation. At run time, the host broker checks direct folder membership, expected name, ordinary-file MIME type, size and available revision metadata before bounded streaming into an exclusive temporary file. `thot deliveries list|get|guess` and reviewed `thot assignments import` are standalone CLI operations and require no guest or database. OAuth credentials are configured with `THOT_GDRIVE_CLIENT_ID` and `THOT_GDRIVE_CLIENT_SECRET`; the private token cache is stored outside project and run data.

An absent assignment can represent a missing submission. An unknown source or resource key is a configuration error. A failed inventory request is an operational problem. Preserve source, locator, acquisition attempt and digest separately. Avoid publishing private locators in student views. For Drive, a minimal source is `inbox: {kind: gdrive, folder_url: "https://drive.google.com/drive/folders/EXAMPLE"}` with a resource such as `answer: {source: inbox, locator: "gdrive:EXAMPLE_FILE_ID"}`. See [Drive setup](guides/delivery-agents.md#google-drive-professor-setup).

### Assessment inputs and external operations

| Property | Rule and fallback | Values and use |
| --- | --- | --- |
| `deliveries.<id>.kind` | R | `file` or `directory`, verified during acquisition |
| `deliveries.<id>.required` | O true | Boolean. A missing required input invokes the relevant grade policy. Optional absence skips consumers and makes their criteria inapplicable |
| `extern.<id>.path` | R | Project-relative executable under `definition/extern/`, run inside the sandbox using the Thot test CLI contract |
| `extern.<id>.flags` | O `[]` | Supported short switches, each a distinct single ASCII letter. The invocation chooses a subset. |
| `extern.<id>.sha256` | O computed digest | Expected executable SHA-256. Freeze and verify before dispatch |
| `extern.<id>.parameters`, `extern.<id>.outputs` | O each `{}` | Maps from parameter or output ID to its specification |
| `parameters.<id>.kind` | R in external specification | `any`, `text`, `url`, `account`, `query`, `integer`, `boolean`, `file` or `directory` |
| `parameters.<id>.cardinality` | O `one` | `one` or `many`. Preserve list order |
| `parameters.<id>.required` | O false | Boolean, require a bound value before dispatch |
| `parameters.<id>.default` | O absent | Scalar or list matching declared type and cardinality. Only optional value parameters accept defaults |
| `parameters.<id>.max_bytes` | O delivery limit for files/directories, 65536 for scalar values | Positive integer per value, bounded by applicable intake and provider limits |
| `outputs.<id>.kind` | O `file` | `file` or `directory` under the test output root |
| `outputs.<id>.path` | R | Relative output path within that root. Reject symlinks, overlapping outputs and escapes |
| `outputs.<id>.required` | O true | Boolean, missing required output produces a diagnostic and an unavailable artifact |
| `outputs.<id>.max_bytes` | O 67108864 | 1–2147483648 bytes per output, subject to provider limits |
| `outputs.<id>.max_files` | O 1024 for directories | 1–100000 regular files, directories only |

Professors supply interpreters and dependencies through preparation and ensure external tests can safely repeat after interruption. Collect only declared artifacts. The provider must enforce storage limits during execution where hard bounds are promised. Post-write checks alone cannot prevent disk exhaustion.

### Ordered workflow and test settings

The planner accepts `flags` for a standalone operation and validates project declarations under `extern`. Both KVM agents can dispatch the standalone interface. Directory input acquisition and artifact-to-input bindings remain pending. Under the [standalone CLI](reference/tests-reference.md#from-assessment-yaml-to-command-line-arguments), declare allowed switches in the installed operation or `extern.<id>.flags`. Select them only on the node. Pass resolved parameters as `--parameter_name value`, repeating the pair for lists. Preserve underscores. Flags precede parameters. Reserve `output_dir` for agent-managed artifacts. No execution context is supplied on stdin.

For example, given an executable declaring `h`, `c` and an integer `min_lines`, the node fragment `{flags: [h, c], parameters: {min_lines: 2}}` yields `-h -c --min_lines 2`. See the [exit-code contract](reference/tests-reference.md#exit-codes) before configuring checks on process results.

| Property | Rule and fallback | Values and use |
| --- | --- | --- |
| `platforms[].id` | R | Unique platform ID |
| `platforms[].profile` | O effective default profile | Installed profile ID, chosen before merging defaults |
| `platforms[].platform`, `platforms[].test` | O each `{}` | Platform settings and test defaults for this entry |
| `platforms[].tests` | R | Ordered, nonempty list of nodes |
| `tests[].id` | R | Unique test ID across the entire assessment, used by prerequisites and checks |
| `tests[].test` | R | Installed operation ID, lifecycle operation below or `extern/<id>` |
| `tests[].parameters` | O `{}` | Map of declared parameter names to bindings. Supply every required parameter |
| `tests[].flags` | O `[]` | Executable tests only. Ordered list of distinct declared ASCII letters, case-sensitive. `[h, c]` emits `-h -c`. No dashes, bundles or attached values. |
| `tests[].requires` | O `[]` | List of prerequisites, all must hold |
| `tests[].filter_jsonpath`, `tests[].filter_grep` | O each absent | Structured extraction then text filtering. Each accepts one expression, an ordered list or a label-to-expression map |
| `timeout_seconds` | O 60 | Duration per attempt, including acquisition or transfer when used |
| `retries` | O 0 | 0–10 additional attempts for retryable operational failures. Keep attempt history |
| `stdout_bytes`, `stderr_bytes` | O each 16384 | 1–67108864 bytes per captured stream. Flag truncation separately for each |

The four timeout, retry and stream-limit properties are legal in `settings.test`, `platforms[].test` and directly on each test. A catalog operation may supply its own timeout and retry fallback before configuration layers are applied. A configured release-wide value therefore overrides that fallback. Capture bounded raw streams separately. Derived filters operate on captured data and produce YAML views. A failed filter records a processing diagnostic. Preserve original evidence and leave dependent results pending when required information was lost to truncation.

**Prerequisites.** Each entry is one of the following forms. Reject forward references, cycles and cross-platform test references. The initial implementation can support one platform and reject additional entries with a clear diagnostic.

| Form | Fields, values and semantics |
| --- | --- |
| `fetch` | Required earlier test ID. Continue on successful completion, normally exit 0 |
| `{test: inspect, jsonpath: '$.ok'}` | Both fields required. Apply JSONPath to the earlier observation and require at least one truthy match |
| `{delivery: answer}` | Required declared delivery ID. Require verified availability for this student and run following an earlier acquisition |

**Lifecycle operations.** These proposed catalog entries each require the single parameter `delivery`, a literal logical delivery ID. The engine resolves the source from the frozen assignment. Preserve professor-managed originals in all paths.

| Operation | Contract |
| --- | --- |
| `delivery/acquire` | Request host staging through the broker, or approved guest acquisition on a capable platform. Publish availability after verification. Distinguish confirmed absence, invalid input and source/platform faults |
| `delivery/transfer` | Require host availability and transfer mode. Copy to this student's guest and verify the digest. Guest-acquired inputs already reside in that guest and need no transfer |
| `delivery/release` | Optional final node for a host copy. Validate ordering after all consumers. Wait for them to finish or skip, verify ownership, record release or cleanup failure. Retain staging on cancellation |

### Parameter bindings

A supplied scalar is literal except a whole string beginning with `$.student`, which selects from the student record, including `properties` and assigned `resources`. Queries stay literal. A list is legal for a many-valued input. A mapping must match exactly one form below.

| Binding property | Rule and fallback | Values and use |
| --- | --- | --- |
| `literal` | R in literal form | Scalar escaped from selector processing, for example `{literal: "$.student.name"}` |
| `delivery` | R in delivery form | Logical delivery ID for a staged file or directory of matching kind |
| `artifact.test`, `artifact.output` | R both in artifact form | Earlier producer ID and declared output ID. Use the same student and platform, or an explicitly published read-only shared artifact |
| `from_result.test` | R in result form | Earlier test ID on the same platform for this student |
| `from_result.field` | R | `$.stdout`, `$.stderr` or `$.exit_code` |
| `from_result.jsonpath`, `from_result.regex` | C exactly one | JSONPath on structured content or regex on text. Convert exit status to decimal text for regex |
| `from_result.group` | O 0 with regex only | Nonnegative capture index, 0 means the whole match. Validate index at compile time |
| `from_result.on_missing` | O `error` | `error` or `skip` for a valid expression with zero matches |

The planner supports dotted and inventory-filter JSONPath bindings. The regex and artifact binding forms are pending. A probe can set `on_missing: skip` to skip when a successfully recorded observation has no matching row. Malformed input and ambiguous scalar selections remain errors. Paired disk and partition selectors must use the same source, row filter, and missing-result policy. Independent work continues. Pass resolved scalar values as text to the test for semantic validation. File and directory inputs require explicit delivery or artifact bindings. Reject cross-platform artifacts until a provider supports explicit publication and provenance.

### Checks and marks

Evaluation reads persisted observations. Use unique IDs across checks, marks, rubrics and grades. Reject cycles and unknown references. Check values are 0 or 1. Marks are finite values from 0 to 1. Pending carries a reason and a null value. Inapplicable items are excluded from aggregation.

| Property | Rule and fallback | Values and use |
| --- | --- | --- |
| `checks.<id>.tests` | R | Unique test ID list. Empty only for instructor review or independent CSV import |
| `checks.<id>.operation` | O `exit_code` | `exit_code`, `regex`, `jsonpath`, `review`, `import/csv` or a compatible installed check |
| `checks.<id>.parameters` | O `{}` | Operation-specific map below. Required children depend on operation |
| `checks.<id>.decode` | O `none` | `none` or `stdout`. JSONPath checks require `stdout` and parse the test's complete stdout as JSON |
| `checks.<id>.match` | O `all` | `all`, `any`, `one`, `none` or `majority` across selected tests. Strict majority exceeds half |
| `marks.<id>.tests` | R | Unique test IDs whose observations provide numeric values |
| `marks.<id>.calculation` | O `formula` | Only `formula` is supported for marks |
| `marks.<id>.values` | R | Map formula variable names to a numeric literal or `{test: TEST_ID, jsonpath: $.field.path}` selecting a finite number from that test's JSON stdout |
| `marks.<id>.formula` | R | Safe arithmetic expression over declared variable names. Supports decimal constants, parentheses, `+ - * /`, unary signs, `abs(x)`, `min(x, y, ...)`, and `max(x, y, ...)`; executable code is never evaluated |
| `applicable_if` | O always | On any evaluation item, ID of a prerequisite check. False excludes this item, pending propagates |
| `round_digits` | O no rounding | On marks, rubrics and grades, 0–10 decimal places, ties to even after calculation |

Marks use test observations directly. For example, `values: {actual: {test: disk-probe, jsonpath: $.disk.bytes}, required: 100}` can be paired with `formula: max(0, 1 - abs(actual - required) / required)` to score relative size error. All mark values must resolve to `0..=1`; unresolved tests, invalid JSON, missing numeric paths, and invalid arithmetic yield pending results. `applicable_if` and `round_digits` are specified for later work and are rejected during planning today.

| Check operation | Complete built-in parameter contract |
| --- | --- |
| `exit_code` | Optional integer `equals`, default 0, range 0–255. Compare with the observed exit status, preserving submitted child statuses. Infrastructure failures leave dependent results pending |
| `regex` | Required string `pattern`, compiled regex. Optional `field` defaults to `stdout`, also accepts `stderr`. Pass on a match |
| `jsonpath` | Required string `predicate`, supported JSONPath filter against complete JSON stdout. Pass when at least one array row matches. Filters support `&&`, scalar `==`/`!=`, and numeric `>`, `>=`, `<`, `<=`; for example `$.partitions[?(@.size_bytes >= 104857600 && @.size_bytes <= 524288000)]` |
| `review` | Optional label `prompt`, default check ID. Await a durable instructor verdict; use `thot review RUN_ID STUDENT_ID CHECK_ID pass|fail [NOTE]` after the run becomes terminal |
| `import/csv` | Required `file` under `definition/` and `column` header. Optional `key` defaults to `student_id`, also accepts `external_id` from student properties. Require one matching row with 0 or 1 |

A zero divisor, out-of-range mark, missing review or unresolved required observation yields pending with a diagnostic. Check failure on complete evidence can yield zero. Infrastructure failures propagate pending to dependent results. Missing submission, timeout and operational failure remain distinct. JSONPath checks parse the raw complete stdout stream as JSON; they do not depend on a human-readable report or a separate observation wrapper.

For a terminal run, `thot run checks [RUN_ID]` recomputes all checks, marks, rubrics, and grades from the run's frozen evaluation rules and committed test evidence. It updates that existing run and does not execute workflow tests or create another run. Existing instructor review decisions are retained and cannot be changed by reevaluation. Without an ID, the project-selected run is used. Changes to live project checks do not rewrite an older run's frozen evaluation rules; they apply to subsequently planned runs.

### Rubrics, grades and reports

| Property | Rule and fallback | Values and use |
| --- | --- | --- |
| `rubrics.<id>.criteria` | R | Nonempty list of distinct criterion inputs |
| `criteria[].input` | R | Check or mark ID |
| `criteria[].weight` | O 1 | Finite positive relative weight for `weighted_avg` or points for `weighted_sum`. Omit for unweighted calculations |
| `grades.<id>.rubrics` | R | Nonempty unique rubric ID list, one grade per overall score or learning outcome |
| `grades.<id>.weights` | O all 1 | Positive finite numbers aligned with rubrics for weighted calculations only |
| `calculation` | O `weighted_avg` | On rubrics or grades, `avg`, `weighted_avg`, `weighted_sum`, `sum`, `min`, `max`, `median`, `p1`–`p99` or compatible installed calculation |
| `scale` | O 10 | Positive finite maximum score per rubric or grade |
| `applicable_if`, `round_digits` | O always, no rounding | Same semantics as marks |
| `grades.<id>.not_delivered_mark` | O null | Null holds the grade for review. A number from 0 through the grade scale explicitly assigns that score for confirmed missing required work on which this grade depends |
| `reports.formats` | O `[terminal]` | Nonempty unique list of `terminal`, `yaml`, `json`, `csv`, `html`, `pdf`. These select output formats only |
| `reports.view` | O `instructor` | `instructor`, redacted `student` or `export`. Select a projection appropriate to the recipient |

For grades, divide each rubric score by its scale first. For averages, extrema, median and percentiles multiply the normalized result by the destination scale. Weighted averages divide by the sum of included weights. Median averages the middle pair for even counts. Percentiles use linear interpolation at index `(n−1) × p/100` in ascending order. Sums add normalized inputs as points, multiplying by weights for weighted sums. Validate that maximum possible points fit the scale. With no applicable inputs the result is inapplicable. Propagate operational pending before applying missing-work policy. Do not silently clamp or round.

In the example, `count-lines` returning the text `3` yields check 1, mark 1, rubric 10 and final grade 10. A measured count of 2 yields 0. Confirmed absence leaves the grade unset with a missing-submission reason. A failed transfer also leaves it unset with an infrastructure reason. A projection does not authenticate the reader. Keep signed full-evidence archives for instructors and exclude credentials, disposable runtime and staged copies.

## 5. Validation and acceptance cases

Use a single resolver for validation, effective configuration inspection, run planning and recovery. Provide the effective YAML and a way to explain the origin of any leaf, including included file and line. Diagnostic output should identify the group, platform, test, field path, rejected value when safe and a corrective action. Keep secret values out of diagnostics.

| Trial | Expected result |
| --- | --- |
| Resolve the seven examples | Profile `alpine`, language `es`, one CPU, 1024 MiB RAM, 8 GiB disk, student network denied, fetch and copy 210 seconds each, count 15 seconds |
| Replace preparation packages with `[]` in the assessment | Effective preparation list is empty. Image template packages are separate |
| Request 8 CPUs on the example host | Reject the assessment field and report the host ceiling of 4 |
| Include a cycle, duplicate a key or misspell a property | Identify the file and offending path before guest allocation |
| Assign the same basename under two folders and repeat the paths in another group | Each acquisition uses the selected group and full assigned path |
| Attempt traversal, a symlinked parent or a physical script binding | Reject without reading unassigned content |
| Release staging after acquisition | Original files and recorded evidence survive |
| Leave the second file absent or deny access to the first | Distinct missing and operational outcomes with the agreed grade reasons |
| Change the assessment after starting | The active plan and stored results retain the original configuration |
| Rename an earlier test without updating references | Reject dangling prerequisites, bindings and check inputs together |

**Extension contract.** Keep operation-specific parameter names, required flags, types, defaults, ranges, output schemas, provider compatibility and risk predicates in the versioned release catalog. Generate matching help and reference tables from that metadata. The [existing native operation reference](development-and-operations.md#41-native-test-catalogue) describes current modules. A new module extends only its declared parameter mapping. Reject unknown operation parameters. A new provider needs a validated profile schema, supported capability list, image policy, user-space qualification and documentation. Direct HTTP, SCP and FTP intake, archive extraction, additional providers and multi-platform publication need their own declared contracts before they are accepted. Reject unsupported features explicitly.

**OVA migration status.** Sprint 6 adds source-level `thot-test-libvirt` and `thot-test-disk` binaries for bounded OVA import and read-only facts. Until their operation contracts are admitted to the active catalog and the engine supports native offers and deferred bindings, project validation must continue to reject those OVA operations before allocating a guest.

The installed native catalog carries each operation's declared output roles, paths, required flags, and byte limits into the frozen plan. For `libvirt/boot_capture`, the authenticated Debian agent exposes only bounded reads under the attempt output directory; the engine checks the manifest, declaration, byte count, and digest, then the run writer stores immutable artifact streams and references with the attempt before acknowledging it. Missing required, undeclared, duplicate, linked, oversized, or corrupt outputs fail the operation as an infrastructure error. Guest-local files that are not declared and committed are not Thot evidence. Artifact retrieval and durable storage have workspace test coverage; disposable KVM capture and interruption/replay fault qualification remain pending.

**Migration boundary.** The on-demand target uses the v1 project, group instance, and assessment files defined here. Flat v2–v4 projects and legacy daemon configurations belong to existing legacy entry paths and are not part of the target project contract. No automatic converter is required by this contract. For a manually migrated project, retain its original separately until the instructor reviews the new file split, assignments, missing-work behavior, host settings, and credential boundary. A breaking change to a file's meaning requires a new version of that file and a documented migration.
