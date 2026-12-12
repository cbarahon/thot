# Thot CLI

Run `thot validate` and `thot run` from a v1 project containing `project.yaml`, `definition/assessment.yaml` and `instances/GROUP/instance.yaml`. Use `--group ID` when there is more than one group. See the [Bash reference project](../../examples/bash-hello-world/README.md) and [configuration reference](../../docs/configuration.md).

The run command compiles and freezes the selected group, starts the systemd user agent and one engine, then detaches once running. `thot status --watch` watches progress; `thot cancel` stops work. When an explicit risk is present, authorization applies to the exact run, plan digest and risk set. Use `thot authorize --approve` or `--refuse` while pending.

`thot report [RUN_ID]` reads committed evidence directly, including after shutdown or changes to the live definition. `thot cleanup [RUN_ID]` removes verified inactive disposable runtime while preserving historical grades and originals. Inspection never starts the agent or a VM. See [operation and recovery](../../deploy/ON_DEMAND.md).

Legacy daemon, VirtualBox and delivery-management commands are retired. A project containing only legacy configuration receives a migration error; there is no fallback reader.
