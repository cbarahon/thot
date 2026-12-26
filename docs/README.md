# Thot Documentation

Thot is a modular, project-centred automated assessment system migrating toward an **on-demand execution model**.

The [approved instance workflow](on-demand-architecture-migration/006-instance-flow-plan.md) covers automatic CSV import, delivery matching and [student JSONPath in tests and evaluation](configuration.md#csv-and-student-jsonpath). Implementation is pending.

## Where to start

| Reader | First stop |
| --- | --- |
| Professor running the available release | [Professor workflow](guides/professor.md), then [current project format](guides/creating_project.md) |
| Architect or project planner | [Architecture review and POC decision record](architecture-review.md) for conclusions, editable decisions and acceptance cases, then the [migration plan](on-demand-architecture-migration/001-bash-hello-world_migration-plan.md) for the first use case |
| Engine or provider developer | [Domain concepts](domain-model.md), [target run workflow](architecture.md#4-run-workflow) and [closed implementation policies](architecture-questions.md#closed-implementation-policies) |
| Test author | [Module developer guide](guides/module-developer.md) and [packaged operation catalog](development-and-operations.md#41-native-test-catalogue) |
| Workstation operator or release maintainer | [Development and operations](development-and-operations.md) and [Drive release setup](guides/google-drive-developer.md) |

## Core Architecture & Reference Documentation

- [Tests reference](reference/tests-reference.md) covers available tests and the approved standalone CLI, flag syntax and exit codes. See [ADR 0016](decisions/0016-standalone-test-cli.md) for migration.

- [Configuration architecture and YAML reference](configuration.md) covers the proposed on-demand files, precedence, professor workflow and field contracts.

- [Requirements](requirements.md): functional requirements, quality requirements (on-demand execution, userspace isolation, failure separation, run-context interpretation), constraints, and qualification status.
- [Domain Model](domain-model.md): the concepts Thot works with (`Project`, `Assessment Definition`, `Assessment Instance`, `Deliveries`, `Assessment Run`, `Student Expedient`, `Checks`, `Marks`, `Rubrics`, `Grades`) and their relationships.
- [Architecture](architecture.md): main technical document covering the target on-demand system structure, components, interactions, processes, security, and deployment architecture.
- [Architecture review, December 2026](architecture-review-2026-12.md) (closed): findings on the on-demand implementation, the maintainer's decisions and the plan towards `v1.0.0`.
- [Sprint plan to v1.0.0](v1.0.0-sprint-plan.md): the work for each sprint, with files, signatures and tests.
- [Architecture questions and risks](architecture-questions.md): unresolved decisions, tensions, and technical risks in the future architecture.
- [Migration plan](on-demand-architecture-migration/001-bash-hello-world_migration-plan.md) and [component tracker](on-demand-architecture-migration/tracking.md) for Bash division. See [ADR 0015](decisions/0015-instance-deliveries.md) for local delivery ownership.
- [Development and Operations](development-and-operations.md): how to build, configure, run, maintain, and troubleshoot Thot, including the native test and VM activity references.
- [Architecture Decision Records](decisions/README.md): short ADRs documenting important technical decisions and their rationale.

The architecture, requirements, and domain model describe the target system. Guides and development instructions include concrete workflows and examples; check their scope notes before treating implementation-specific commands or schemas as target architecture.

## Guides

- [Professor guide](guides/professor.md): install, create a project, and run it.
- [Creating a project](guides/creating_project.md): project authoring format and options.
- [Delivery agents](guides/delivery-agents.md): local and Google Drive deliverable intake and assignment setup.
- [Google Drive OAuth developer setup](guides/google-drive-developer.md): OAuth client registration and release bundling.
- [Module developer guide](guides/module-developer.md): implement and package a native test module.
- [OVA screening guide](guides/ova-screening.md): OVA screening setup and limits.
