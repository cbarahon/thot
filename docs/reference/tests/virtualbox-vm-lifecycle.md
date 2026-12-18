# VirtualBox lifecycle operations

[Tests reference](../tests-reference.md) · Sprint 11 migration status

These operation contracts are retained for compatibility analysis. **They are unavailable in distributed Thot builds:** there is no VirtualBox executable, provider registration, planner capability or deployment profile. A declaration using one of these IDs must not be treated as runnable. The ownership model described here is simulated test code; it does not operate a hypervisor.

The former `vm-activity-poc` project is still a legacy-format example and is not a runnable on-demand assessment. Its Python readiness probe now measures only an HTTP endpoint. Start, stop and destroy must be separate, explicitly gated lifecycle operations. Do not give the probe or submitted code access to `VBoxManage`, a VirtualBox socket, the host VM directory or host credentials.

## Shared safety requirements

A future provider requires a qualified isolated environment and a documented trust boundary before registration. It must create an opaque VM UUID for an isolated workspace, durably record workspace-to-UUID ownership before dependent operations, and verify that record before every command. Caller-provided names and UUIDs are not ownership proof. Management commands must use only the verified UUID; cleanup must refuse unrelated machines and files. Tool exit status maps to the [test process codes](../tests-reference.md#exit-codes), while tool diagnostics stay in stderr.

### `VirtualBox/import_ova`

Contract parameters are `name` and `ova`. A future implementation must validate the staged appliance, unique workspace identity, resource limits and isolation settings, then persist an ownership record before dependent work. Partial import recovery and malformed archives remain unqualified.

### `VirtualBox/start_vm`

Contract parameter is `name`. A future implementation must resolve the name through the workspace ownership record, start only that UUID headlessly, and verify the resulting running state. Already-running behavior and failed-start recovery remain unqualified.

### `VirtualBox/stop_vm`

Contract parameter is `name`. A future implementation must verify ownership, request graceful shutdown, use a bounded force fallback, and confirm the stopped state. Timeout and interruption cleanup remain unqualified.

### `VirtualBox/destroy_vm`

Contract parameter is `name`. A future implementation must verify ownership and owned paths before unregistering or deleting files. It must refuse unrelated UUIDs and preserve unrelated machines. Partial-import and restart cleanup remain unqualified.

## VM readiness example

`examples/vm-activity-poc/extern/tests/vm_start_time.py` accepts named `--vm_name`, `--url`, `--timeout_seconds` and `--output_dir` arguments. It records monotonic readiness time, HTTP status, a bounded response body and a JSON observation. A completed timeout is an observation (`status: not_ready`), not an infrastructure exit status. Use a synthetic local HTTP server to verify the timer without starting a VM. The caller must gate this observation on a successful owned-VM start and gate shutdown separately.

Sprint 11 has simulated ownership and state coverage only. No VirtualBox host was qualified, no provider is enabled, and libvirt evidence does not establish VirtualBox parity. See [Sprint 11 evidence](../../on-demand-architecture-migration/sprint-11-virtualbox-evidence.md).
