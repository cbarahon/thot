# Thot documentation

For the accepted test definition and executable interface, start with the [test module contract](architecture/test-modules.md) and [implementation sprints](planning/native-test-migration.md).

The [native test migration plan](planning/native-test-migration.md) specifies the proposed Rust modules, agent protocol, executable interface and compatibility gates.

Start with [implementation status](status.md) to see which workflows run today, what has been tested, and which features are planned.

## Install and run Thot

| I want to… | Read |
|---|---|
| Install Thot on a fresh host | [Deployment and host setup](../deploy/README.md) |
| Run my first sandbox assessment | [KVM Alpine starter project](../examples/kvm-alpine-poc/README.md) |
| Configure local or Google Drive submissions | [Delivery agents and OAuth](guides/delivery-agents.md) |
| Register the Google Drive OAuth app for a pilot or release | [Developer OAuth setup](guides/google-drive-developer.md) |
| Screen a submitted OVA using the existing daemon | [VirtualBox screening tutorial](guides/ova-screening.md) |
| Find a command or export grades | [CLI reference](../apps/thot-cli/README.md) |

## Architecture and decisions

The next product architecture is [Unified local evaluations](architecture/local-evaluation.md): one background run command, on-demand workers, understandable progress, simpler configuration and reusable native modules. Follow the [agile migration backlog](planning/local-evaluation-migration.md) for ordered slices and acceptance criteria. These are planned changes, not current CLI features.

Read the [architecture overview](architecture/overview.md) for the engine, providers, execution agents and isolation boundaries. Use the [requirements](architecture/requirements.md), [data model](architecture/data-model.md) and [interface contracts](architecture/contracts.md) for the target design. The [decision register](decisions/README.md) records the rationale and status of individual choices.

The [named student resources proposal](planning/student-resource-inputs.md) describes how tests could bind files, URLs and account identifiers from rosters and assignments.
The [student inputs and virtiofs sprint plan](planning/student-inputs-virtiofs-sprints.md) breaks that proposal into sequenced, independently reviewable deliveries.

## Implementation and planning

| Question | Reference |
|---|---|
| How does the Alpine implementation work and what passed on hardware? | [KVM Alpine implementation record](implementation/kvm-alpine.md) |
| Which boot settings does the current nested-KVM Alpine runtime enforce? | [KVM Alpine runtime policy](implementation/kvm-alpine-runtime.md) |
| How can I review, archive, import, and export a sandbox run? | `thot sandbox report`, `export`, and `import` — see the [CLI guide](../apps/thot-cli/README.md#thot-command-line-client) and [ADR-0014](decisions/0014-portable-sandbox-run-archives.md) |
| Is the platform viable for nested OVA work, and what security gates remain? | [P0 viability evidence and threat register](planning/platform-p0-viability.md) |
| What preparation and test-module flow has been exercised on KVM Alpine? | [P3 implementation and host smoke evidence](planning/evidence/platform-p3-alpine-20261123.md) · [P3 decision](decisions/0012-alpine-preparation-and-posix-test-modules.md) |
| Which tests, checks, rubrics and reports does the daemon implement? | [VM activity reference](implementation/vm-activity-reference.md) |
| Where does the daemon store runs, and how does its VirtualBox agent work? | [Daemon](../apps/thotd/README.md) · [VirtualBox agent](../apps/thot-virtualbox-agent/README.md) |
| What has been decided for the nested OVA multiboot assessment? | [Multiboot decisions, tasks and qualification gates](planning/ova-multiboot.md) |
| What work remains across the platform? | [Platform roadmap](planning/platform-roadmap.md) · [Engineering review and open risks](planning/platform-review.md) |

P1 contract and persistence status, implementation limits, and remaining
decisions are recorded in [ADR-0011](decisions/0011-p1-contracts-and-run-persistence.md).
