# Creating a project

**Approved on-demand instance flow, pending implementation.** Keep one reusable assessment for all instances. Reference CSV extras directly in test and evaluation data parameters, e.g. `base_url: $.student.properties.web_ip`. Preserve the header exactly. Use bracket notation for punctuation and spaces. No property declarations are required. See the [complete CSV, test and check example](../configuration.md#csv-and-student-jsonpath). Only declare deliveries when the assessment needs files.

The [approved assessment syntax](../configuration.md#ordered-workflow-and-test-settings) adds node-level `flags: [h, c]` for declared switches and maps each resolved parameter to `--parameter_name value`. The installed planner still rejects `flags` and project-defined `extern/<id>`. Use the [tests reference](../reference/tests-reference.md) to check provider compatibility.

> **On-demand v1.** Keep originals in `instances/<group-id>/deliveries/`. Assign nested paths such as `file:student-01/divide.sh` in the instance and use only logical delivery IDs in the assessment. Staging and evidence belong to the run. See the [v1 source rules](../configuration.md#instance-data-and-source-identities). The released workflows below use their existing intake rules.

The target project is a self-contained directory with reusable assessment definition, group instances, read-only original deliveries, and immutable run history. This page documents the concrete `thot.dev/v4` sandbox project format used by the example; it is an implementation-oriented guide, not the canonical target layout. Keep credentials outside project files.

Thot prepares a sandbox, executes tests for each student, records their results and evaluates checks and a rubric. A test refers to an installed operation or a project operation; its parameters are specific to that operation. Tests can depend on earlier tests. The sandbox is an execution environment, not the student's own VM: for example, an OVA can be imported into libvirt inside the sandbox.

## A typical project

Start with a working example such as [OVA screening](../../examples/ova-screening-kvm-debian/README.md), adapt its resource sizes and preparation to your host and tests, then run `thot validate`. Use `thot config show --effective` to inspect expanded defaults and the parameter plan. Configure a delivery source, import a roster, and review `thot assignments guess` before importing its output. See [delivery agents](delivery-agents.md) for local and Google Drive setup and the [professor guide](professor.md) for the workflow.

The following excerpt imports a resource named `ova` and starts the resulting VM. It requires the libvirt tools and services to be prepared in the sandbox; the complete example supplies that preparation.

```yaml
schema_version: thot.dev/v4
project_id: example
name: Example OVA assessment
delivery_folder: deliveries
sandbox_platforms:
  - id: screening
    kind: kvm-debian
    profile: debian-libvirt
    resources: {cpus: 4, memory_mib: 6144, disk_gib: 100}
    tests:
      - id: import
        test: libvirt/import_ova
        parameters: {ova: "$.student.ova", name: student-vm}
        timeout_seconds: 3600
      - id: start
        test: libvirt/start_vm
        parameters: {name: student-vm}
        requires: [import]
    evaluation:
      import_ok: {tests: [import]}
      rubric:
        calculation: weighted_sum
        scale: 10
        criteria:
          - {check: import_ok, points: 10}
```

`thot assignments guess` suggests resource properties based on file extensions: an OVA is assigned to `ova`. Review and import the proposed assignments. A single OVA property can be selected with `$.student.ova`; if multiple files of the same type cause the property to be a list, select the intended entry, for example `$.student.ova[0]`, after reviewing its order. Existing legacy assignments using only `deliverable` do not themselves define the `ova` property: generate or add the resource assignment before relying on this selector. See [architecture parameter bindings](../architecture.md#dependency-and-parameter-binding) for the target binding model; this example demonstrates the current format. Selected file resources are staged from the configured delivery source; validate the complete workflow on your host.

## Reference

The installed sandbox defaults and profiles supply many values omitted below. Project mappings override defaults recursively; lists replace the default list. Inspect the effective configuration because installed profiles can differ. The following describes the sandbox project format; the older VM activity format has different fields, documented in the [VM activity reference](../development-and-operations.md#42-legacy-vm-activity-engine-reference-configurationyaml).

### Project properties

| Property | Meaning |
| --- | --- |
| `schema_version` | Use `thot.dev/v4` for student parameter selectors. v2 and v3 treat parameter strings literally. |
| `project_id` | Project identifier, used in generated sandbox identities. |
| `name` | Human-readable project name. |
| `language` | Report language; defaults to `en`. |
| `students_file` | Roster path; defaults to `students.yaml`, or `students.csv` if the YAML file is absent. |
| `assignments_file` | Assignment path; defaults to `assignments.yaml`. |
| `delivery_folder` | Local delivery root. Relative paths resolve under the project. |
| `delivery_agent` | Delivery source: `{kind: local, path: ...}` or `{kind: gdrive, folder_url: ...}`. When omitted, local delivery is used. See [delivery agents](delivery-agents.md). |
| `delivery_limits` | `max_bytes` per delivery (default 134217728) and `max_files` (default 10000). |
| `sandbox_platforms` | List of sandbox configurations and their tests and evaluation. |
| `runtime` | Host runtime overrides; see below. |

### Sandbox platform

`id` identifies the platform and `kind` selects the backend, such as `kvm-debian` or `kvm-alpine`. `profile` selects a matching installed profile such as `debian-libvirt` or `alpine-ova`. `resources` is shorthand for `cpus`, `memory_mib`, and `disk_gib`; `preparation` is shorthand for the corresponding lifecycle preparation mapping. Do not define the same resource in both shorthand and `lifecycle.template_vm`. Profile and system defaults are expanded before validation.

`preparation.timeout_seconds` bounds preparation. `packages` lists packages to install; `scripts` lists mappings with `path`, optional `sha256` and optional `timeout_seconds`. Project paths and `builtin/` scripts must be available to the runner. Preparation runs before student tests.

Advanced platform settings include:

| Property | Purpose |
| --- | --- |
| `isolation_scope` | Isolation provided by the backend, e.g. `kvm-guest`. |
| `lifecycle.template_name` | Template VM name. |
| `lifecycle.template_image` | `distribution`, `release`, `architecture`, `image_url`, `sha512`: pinned base image identity and integrity. |
| `lifecycle.template_vm` | `vcpu`, `memory_mib`, `disk_gib`, `firmware`: template VM resources and firmware. |
| `lifecycle.template_packages` | Packages installed in the template. |
| `lifecycle.agent` | `install_from`, `version`, `listen`: guest agent installation and connection policy. |
| `lifecycle.project_clone` | `name`, `linked`, `source_snapshot`: prepared project clone. |
| `lifecycle.preparation` | Preparation timeout, packages and scripts described above. |
| `lifecycle.student_clone` | `name_prefix`, `linked`, `reset_from`, `cleanup`: per-student clone and cleanup policy. |
| `limits` | `vcpu`, `memory_mib`, `disk_gib`, `preparation_timeout_seconds`, `student_timeout_seconds`, `stdout_bytes`, `stderr_bytes`: resource, time and output bounds. |
| `network` | `template_install`, `preparation`, `student_tests`: network policies for each phase. |
| `inputs` | List of input mappings: `role`, optional `path_template` or `path`, `copy_to`, and `read_only`. |
| `extern` | Declarations for external operations, including `parameter_specs` and `output_specs`. See [module developer guide](module-developer.md). |
| `tests` | Ordered test list, described below. |
| `evaluation` | Checks and grading, described below. |

For supported values and platform constraints, consult [sandbox defaults](../../deploy/sandbox-defaults.yaml) and provider-specific runtime notes such as the [KVM-Alpine policy](../../deploy/README.md). Generated names and derived limits are visible in the effective configuration.

### Tests and parameters

Each authoring test has `id` (unique identifier), `test` (operation such as `libvirt/import_ova` or `extern/tests/inspect.sh`), optional `parameters` mapping, optional positive `timeout_seconds`, and optional `requires` list. A requirement is an earlier test ID, or `{test: ID, JSONPath: expression}` to apply a predicate to its result. Forward and cross-platform references are rejected. Consult the [operation reference](../development-and-operations.md#41-native-test-catalogue) for each operation's parameters, defaults, types and size limits.

In v4, a complete parameter string beginning `$.student` selects from the student context. A selector with no matches is omitted from the test invocation; the operation reports its missing input. Multiple matches for a scalar parameter leave that test and the affected grade pending for review. Independent tests and other students continue; tests requiring the unresolved test remain pending. Many-valued parameters preserve match and list order. Use bracket notation for unusual property names, e.g. `$.student['website-url']`. To pass a literal beginning with the reserved prefix, use `{literal: "$.student.name"}`. Parameters declared as `query` remain literal. Selectors do not interpolate into longer strings or recursively evaluate selected values. See [parameter binding](../architecture.md#dependency-and-parameter-binding) for types and restrictions.

The expanded execution form also supports `action`, `builtin`, `argv`, `deliverable_filter`, `expect_exit_code`, `expected_stdout`, `capture`, `comparison`, and `module` (`runtime`, `manifest`, `package`). Prefer the authoring form above for new projects; its fields cannot be mixed arbitrarily with this execution form.

### Evaluation

Under `evaluation`, named checks contain `tests`, a list of test IDs, and optionally `predicate`. `decode: stdout` parses each completed test's bounded stdout as JSON and makes it available as `observation` while the predicate is evaluated. Malformed JSON is reported as a failed check with a diagnostic; missing or infrastructure-unavailable observations remain pending. `review: instructor` keeps the check pending for a human verdict. An instructor review may use `tests: []` for evidence collected outside Thot, such as a PDF. This pilot reports review evidence and pending states; record verdicts and artifact references in the example's review worksheet. The automatic mark remains pending until review storage is available. `rubric` contains `calculation`, `scale`, and `criteria`; each criterion contains a `check` name and integer `points`. The expanded form also has `items` (each with `id`, `title`, `calculation`, `scale`, `criteria`) and `infrastructure_errors` (`grade`, `never_convert_to_zero`); infrastructure failures remain pending. See the [evaluation reference](../development-and-operations.md#evaluation-and-runtime) and effective configuration for supported operations and policies.

### Runtime

In this current-format example, the project `runtime` mapping can override host settings including `storage_root`, `temp_dir`, `host_command_timeout_seconds`, `agent_idle_seconds`, `guest_boot_timeout_seconds`, `transfer_timeout_seconds`, `virtiofs_enabled`, `virtiofs_output_bytes`, and `virtiofs_output_inodes`. Installed defaults are overridden by the project, then project `.env`, then process environment where supported. Paths used for storage and temporary files must be absolute. Virtiofs is disabled by default; consult [runtime policy](../../deploy/README.md) before enabling it.
