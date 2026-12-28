# Open architecture questions

This page lists what is **not decided yet**. When a question is decided, it moves to an [ADR](decisions/README.md) and is removed from here. The rules agreed during the migration are in [history](history/architecture-questions-migration.md).

| Question | Decide before | Notes |
| --- | --- | --- |
| **Local platform.** How are time, memory and disk limited when tests run directly on the computer? | [Sprint 11](v1.0.0-sprint-plan.md#sprint-11-local-platform) | Already decided: a warning on each use instead of an approval |
| **Containers.** Podman, Docker or both? What stops a student program from leaving the container? | [Sprint 12](v1.0.0-sprint-plan.md#sprint-12-container-platform) | A container separates less than a VM |
| **`kvm-custom`.** What must the professor's VM contain, and how does Thot check it? | [Sprint 13](v1.0.0-sprint-plan.md#sprint-13-kvm-custom-platform) | It starts from an OVA file |
| **VirtualBox.** How are its tests kept away from the professor's own VMs? | [Sprint 14](v1.0.0-sprint-plan.md#sprint-14-virtualbox-tests) | The four operations are documented but not available |
| **Web interface.** How does the browser identify itself to Thot? | [Sprints 15 and 16](v1.0.0-sprint-plan.md#sprints-15-and-16-web-interface) | The engine's own key must stay out of the browser |
| **Signed releases.** Where is the key kept, and how does the installer check it? | [Sprint 17](v1.0.0-sprint-plan.md#sprint-17-qualification-and-release) | Today the installer checks only SHA-256 digests |
| **Google client.** Will `v1.0.0` include one for all professors? | [Sprint 17](v1.0.0-sprint-plan.md#sprint-17-qualification-and-release) | Google must approve it. Today each computer needs its own; see [ADR 0005](decisions/0005-google-drive-desktop-oauth-readonly.md) |

## Settings without effect

`thot validate` accepts these settings, but they change nothing or cannot be used yet. For each one, decide whether to build it or to refuse it with a clear message.

| Setting | What happens today |
| --- | --- |
| `platform.network.template_install`, `platform.network.preparation` | Ignored. Package installation always has network access |
| `platform.network.mappings` | Both platforms refuse any value when the run starts |
| `runtime.agent_idle_seconds` | Ignored |
| `deliveries.<id>.required: false` | Ignored. Every missing submission leaves its results pending |
