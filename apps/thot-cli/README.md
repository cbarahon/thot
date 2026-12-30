# Command line

This crate builds the `thot` command. To learn how to use it, follow the [professor guide](../../docs/guides/professor.md).

| Command | Use | Changes files |
| --- | --- | --- |
| `thot validate`, `thot run --plan` | Check the project and show what would run | No |
| `thot instance list`, `show`, `review` | See the groups, their students and the assigned files | No |
| `thot instance prepare`, `set`, `assign` | Create or correct the assignments. `prepare --dry-run` only shows the changes | Yes |
| `thot deliveries list`, `guess`, `get` | See, match or copy submissions | `guess` and `get` |
| `thot run` | Start a run. `--student ID` limits it to some students | Yes |
| `thot status [--watch]`, `thot cancel`, `thot authorize` | Follow, stop or approve a run | Yes, the last two |
| `thot run retry`, `thot run checks` | [Complete](../../docs/guides/professor.md#complete-a-run) or regrade a finished run | Yes |
| `thot review` | Answer a question that only the professor can grade | Yes |
| `thot report` | Show or export results | Only the exported files |
| `thot cleanup`, `thot cache` | Free space and see the prepared images | `cleanup` |
| `thot config show --effective` | Show the settings that apply | No |

`thot --help` has the complete syntax.

- **Choosing a group.** With more than one instance, add `--instance ID` or run the command inside `instances/ID/`. There, `thot status`, `thot report` and the other commands also take the latest run of that instance. `--group` is an older name of the same option.
- **Exit codes** of `thot run` and `thot status --watch`: 0 completed; 1 error, failed or cancelled; 3 completed, but some students need attention. `thot run` returns 0 when it leaves the run working in the background. See [how a run ends](../../docs/guides/professor.md#how-a-run-ends).
- **Approval.** See [run authorization](../../docs/development-and-operations.md#run-authorization).
- **Older projects,** with `configuration.thot.yaml` or `configuration.yaml`, are refused with a message.

`thot local agent` is started by systemd, not by users. See the [architecture](../../docs/architecture.md#2-parts).
