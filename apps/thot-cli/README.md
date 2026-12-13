# Thot CLI

Run `thot validate` and `thot run` from a v1 project containing `project.yaml`, `definition/assessment.yaml` and `instances/GROUP/instance.yaml`. Use `--group ID` when there is more than one group. See the [Bash reference project](../../examples/bash-hello-world/README.md) and [configuration reference](../../docs/configuration.md).

The run command compiles and freezes the selected group, starts the systemd user agent and one engine, then detaches once running. `thot status --watch` watches progress; `thot cancel` stops work. When an explicit risk is present, authorization applies to the exact run, plan digest and risk set. Use `thot authorize --approve` or `--refuse` while pending.

`thot report [RUN_ID]` reads committed evidence directly, including after shutdown or changes to the live definition. `thot cleanup [RUN_ID]` removes verified inactive disposable runtime while preserving historical grades and originals. Inspection never starts the agent or a VM. See [operation and recovery](../../deploy/ON_DEMAND.md).

For v1 Drive assignments, set `THOT_GDRIVE_CLIENT_ID` and `THOT_GDRIVE_CLIENT_SECRET` for a Google Desktop OAuth client. Before launching an unattended run, `thot run` verifies or interactively refreshes consent for Drive sources. `thot deliveries list PROJECT GROUP SOURCE` lists direct files; `get` downloads a selected provider ID without overwriting an existing file; `guess` prints only a unique exact-name match. `thot assignments import PROJECT GROUP STUDENT_ID DELIVERY_ID SOURCE_ID LOCATOR [NAME]` shows a proposal and writes only after confirmation. The Drive read-only scope grants account-wide read visibility. Tokens remain in the invoking user's private Thot config directory, outside the project. On remote hosts the CLI prints the loopback SSH tunnel needed for browser consent.

Legacy daemon, VirtualBox and delivery-management commands are retired. A project containing only legacy configuration receives a migration error; there is no fallback reader.
