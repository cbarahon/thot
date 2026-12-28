# Test migration map

[Tests reference](../reference/tests-reference.md) · [Sprint 12 release evidence](on-demand-architecture-migration/sprint-12-release-evidence.md)

Use the case-sensitive operation IDs below in `platforms[].tests[].test`. The old SDK/daemon module names are not fallback inputs to the on-demand planner. Frozen legacy plans keep their recorded interface and historical evidence remains readable. New projects use typed `parameters`, an optional ordered `flags` list and standalone named arguments. See each linked operation page for the full input, output, status and dependency contract.

## Operation names and evidence

| Legacy operation or node | On-demand operation | Interface change | Result and detailed reference |
| --- | --- | --- | --- |
| Legacy acquisition step | `delivery/acquire` | Engine-owned node; set `delivery` to a declared delivery ID. No executable or flags. | Availability and verified source identity; [acquire](../reference/tests/delivery-acquire.md) |
| Legacy guest copy step | `delivery/transfer` | Engine-owned node; depends on successful acquisition and names the same `delivery`. | Staged verified copy; [transfer](../reference/tests/delivery-transfer.md) |
| Legacy guest release step | `delivery/release` | Engine-owned node; use an explicit final workflow node. | Release outcome; [release](../reference/tests/delivery-release.md) |
| `bash/run` | `bash/run` | Positional script invocation becomes `script` plus ordered repeated `args`; node arguments are typed and sent without a shell. | Raw stdout/stderr and the child exit observation; [Bash](../reference/tests/bash-run.md) |
| `output_fixture` | `test/output_fixture` | `size_bytes` is typed; output location is supplied by the agent as `--output_dir`. | Declared deterministic `fixture.bin` and digest; [fixture](../reference/tests/test-output_fixture.md) |
| Legacy `stats` regex branch | `stats/regex_extract` | Supply ordered source test IDs in repeated `tests`; select `property`, `regex` and optional conversion fields. | Selected and converted summary with source observations; [data operations](../reference/tests/data-operations.md#statsregex_extract) |
| Legacy `stats` YAML/JSONPath branch | `stats/yaml_extract` | Supply ordered `tests`, `property` and the case-sensitive `JSONPath` selector. | Extracted typed scalar summary; [data operations](../reference/tests/data-operations.md#statsyaml_extract) |
| Legacy result selector | `aggr/select` | Use committed source IDs and explicit property/filter parameters; source tests must be dependencies. | One selected earlier observation; [data operations](../reference/tests/data-operations.md#aggrselect) |
| Legacy result join | `aggr/join` | Use repeated source IDs and explicit filters instead of concatenated selectors. | Ordered, separate source streams; [data operations](../reference/tests/data-operations.md#aggrjoin) |
| Legacy CSV import | `import/csv` | Choose exactly one of `external_id` and `delivery_name`; provide staged CSV as `input`. | One bounded imported observation; [data operations](../reference/tests/data-operations.md#importcsv) |
| Legacy network scanner | `network/nmap` | Declare target and explicit port selections; access is restricted by the isolated-lab policy. | Bounded network findings; [nmap](../reference/tests/network-nmap.md) |
| Legacy SSH host probe | `ssh/get_host_info` | Use typed host/port/account and verified host-key configuration. Do not pass passwords in arguments or inherit legacy context paths. | Host, OS, kernel, memory and disk observations; [SSH](../reference/tests/ssh-get_host_info.md) |
| Legacy HTTP request | `http/request` | Name request properties explicitly and use approved network policy. | Status, response facts and assertions; [HTTP](../reference/tests/http-request.md#httprequest) |
| Legacy HTTP capture | `http/collect` | Declare bounded output artifacts; artifact paths are relative to the agent-provided output root. | Response body and redacted metadata; [HTTP](../reference/tests/http-request.md#httpcollect) |
| Legacy REST request | `rest/request` | Use explicit method, URL, headers, body and assertions; session inputs are ordinary typed bindings. | HTTP result and JSON/header assertions; [REST](../reference/tests/rest-request.md#restrequest) |
| Legacy REST capture | `rest/collect` | Declare bounded response outputs and explicit session/query/body semantics. | Body and redacted metadata artifacts; [REST](../reference/tests/rest-request.md#restcollect) |
| Legacy REST follow-up from prior output | `rest/request_from_result` | Bind one value from a committed result with `requires`; the engine applies the value only to the declared path/body destination. | Follow-up response and assertion evidence; [REST](../reference/tests/rest-request.md#restrequest_from_result) |
| Legacy OVA inspection | `ova/inspect_disks` | Choose exactly one imported workspace or OVA input; imported identity is a logical owned workspace name. | Disk, partition and OS-root inventory; [OVA inventory](../reference/tests/ova-inspect_disks.md) |
| Legacy disk inventory | `libguestfs/disk_info` | Supply a staged `disk_path`; optional `disk_name` is a label, not a host path. | Bounded disk and filesystem inventory; [disk info](../reference/tests/libguestfs-disk_info.md) |
| Legacy Tiny Core probe | `libguestfs/linux_tinycore_info` | Supply a staged disk and optional label; discovery is bounded and read-only. | Tiny Core release, architecture, users and groups; [Tiny Core](../reference/tests/libguestfs-linux_tinycore_info.md) |
| Legacy Linux root probe | `libguestfs/linux_rootfs_info` | Identify an owned imported VM, stable `disk_id` and positive `partition_number`. | Offline Linux release and mount facts; [Linux root](../reference/tests/libguestfs-linux_rootfs_info.md) |
| Legacy Windows probe | `libguestfs/windows_system_info` | Identify an owned imported VM, stable `disk_id` and positive `partition_number`. | Offline Windows version and registry facts; [Windows](../reference/tests/libguestfs-windows_system_info.md) |
| Legacy OVA import | `libvirt/import_ova` | `ova` is a verified staged input and `name` is a logical workspace ID; resource limits are typed. | Owned, powered-off VM identity; [libvirt import](../reference/tests/libvirt-import_ova.md) |
| Legacy VM start | `libvirt/start_vm` | Supply the logical owned `name`; start is a separate dependency-gated node. | Verified running state; [libvirt lifecycle](../reference/tests/libvirt-vm-lifecycle.md#libvirtstart_vm) |
| Legacy VM stop | `libvirt/stop_vm` | Supply the same logical `name`; shutdown is explicit and bounded. | Verified stopped state and shutdown method; [libvirt lifecycle](../reference/tests/libvirt-vm-lifecycle.md#libvirtstop_vm) |
| Legacy boot capture | `libvirt/boot_capture` | Supply the imported workspace and bounded capture settings; artifacts use `--output_dir`. | Boot/menu observations and declared frames; [boot capture](../reference/tests/libvirt-boot_capture.md) |
| Legacy VM destroy | `libvirt/destroy_vm` | Supply the logical owned `name`; verify ownership before deletion. | Cleanup state; [destroy](../reference/tests/libvirt-destroy_vm.md) |
| `VirtualBox/import_ova`, `VirtualBox/start_vm`, `VirtualBox/stop_vm`, `VirtualBox/destroy_vm` | Same IDs retained as contracts | No migration target is installed. Do not enable a VirtualBox node based on contract presence. | Unavailable pending qualified isolation; [VirtualBox lifecycle](../reference/tests/virtualbox-vm-lifecycle.md) |
| Project script or module path | `extern/<id>` | Place a frozen executable under `definition/extern/`, declare typed parameters and outputs, then call by stable ID. A script has no implicit SDK or host context. | Process status, raw streams and declared artifacts; [external tests](../reference/tests/extern.md) |

The contract registry has 28 test-operation IDs, including the four unavailable VirtualBox entries. The current release bundles the 24 registered native executables and the three engine-owned delivery nodes. The qualification-only fixture is `test/output_fixture`; it is a packaged operation, not a student submission or a second implementation of another ID.

## External example dispositions

| Legacy example | Disposition | Compatibility and evidence |
| --- | --- | --- |
| `examples/kvm-alpine-poc/extern/tests/check-syntax.sh` | Project external executable | Convert its file input and expected findings to a declared `extern/<id>` payload and ordinary assessment checks; host validation never executes the script. See [external tests](../reference/tests/extern.md). |
| `examples/kvm-alpine-poc/extern/tests/check-sum.sh` | Project external executable | Preserve argument order and raw child status as process evidence; grade expected values in checks. See [external tests](../reference/tests/extern.md). |
| `examples/kvm-alpine-poc/extern/modules/sum-check/entrypoint.sh` | Project external executable | Replace the legacy module manifest/entrypoint with a frozen external declaration and one node. No SDK adapter or module process metadata is required. |
| `examples/ova-screening-kvm-debian/extern/modules/libvirt-vm/entrypoint.sh` | Engine workflow plus owned native operations | Replace the wrapper with `libvirt/import_ova`, `start_vm`, `stop_vm`, `boot_capture` and `destroy_vm` nodes. Keep staging/release in `delivery/*`; see the [OVA assessment](../../examples/ova-screening-kvm-debian/definition/assessment.yaml). |
| `examples/vm-activity-poc/extern/tests/vm_start_time.py` | HTTP readiness observation | Named `--vm_name`, `--url`, `--timeout_seconds` and `--output_dir`; does not call VBoxManage. Startup and shutdown are separate gated nodes. The four VirtualBox nodes remain unavailable. |
| `examples/handtime/` | HTTP/REST workflow over an explicit service endpoint | Keep mutations on the included synthetic fixture or another controlled disposable service. The included instance uses a placeholder URL and is not a production target. See the [HandTime fixture guide](../../examples/handtime/README.md). |
| `examples/linux-competition/` | Legacy-only assessment retained for source comparison | Its VirtualBox import/start/stop and SSH forwarding workflow is not runnable on the on-demand catalog. Replace it only after an owned VM provider and reachable isolated guest endpoint are qualified. |
| `examples/sandbox-contracts/extern/tests/binding-fixture.sh` | Qualification-only external fixture | Verifies argument boundaries and typed bindings; it is not included in the release operation catalog. |

## Compatibility and release gates

Standalone module binaries retain the no-selector SDK launch path where declared, so frozen plans can continue to use their selected interface. New launches use the frozen standalone interface. Legacy daemon services, VirtualBox agents, name-derived machine identities, `THOT_ARTIFACT_DIR` and `name=value` argument parsing are not new-plan compatibility paths. Historical snapshots and evidence remain readable. See [ADR 0016](../decisions/0016-standalone-test-cli.md) and the [Sprint 12 release record](on-demand-architecture-migration/sprint-12-release-evidence.md) for what has and has not been qualified.
