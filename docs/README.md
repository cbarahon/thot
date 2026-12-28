# Thot documentation

There are three kinds of document. **Current documents** describe only what works in this version; anything else is marked as planned. **Decisions** explain why Thot is built this way. **History** keeps finished plans and test results, and is not updated.

## Where to start

| You want to | Read |
| --- | --- |
| Grade your first assessment | [Professor guide](guides/professor.md) |
| Write your own assessment | [Creating a project](guides/creating_project.md) |
| Collect submissions from folders or Google Drive | [Deliveries](guides/delivery-agents.md) |
| Assess submitted virtual machines | [OVA screening](guides/ova-screening.md) |
| Install and maintain Thot on a computer | [Installation and operation](../deploy/ON_DEMAND.md) |
| Write a test program | [Test in any language](reference/tests/develop-extern.md) or [internal test in Rust](reference/tests/develop-rust.md) |
| Work on Thot itself | [Architecture](architecture.md), then [development and operations](development-and-operations.md) |

## Current documents

- [Configuration](configuration.md): every file and property, and how a run is regraded or completed.
- [Tests](reference/tests-reference.md): the tests included in Thot, how programs are called and exit codes.
- [Student file](reference/student-expedient-reference.md): what Thot saves for each student.
- [Requirements](requirements.md): what Thot must do, and its known limits.
- [Domain model](domain-model.md): the concepts and their names.
- [Architecture](architecture.md): the parts of Thot and how they work together.
- [Google Drive client](guides/google-drive-developer.md): how to register the Google client that Thot needs.

## Decisions and plans

- [Architecture decisions](decisions/README.md) (ADRs), each with its status.
- [Architecture review of December 2026](architecture-review-2026-12.md): problems found and the maintainer's decisions.
- [Sprint plan to v1.0.0](v1.0.0-sprint-plan.md): the work that remains.
- [Open questions](architecture-questions.md): what is not decided yet.
- [Future ideas](future-ideas.md): features that are not planned for `v1.0.0`.

## History

- [History](history/README.md): the migration plans, their evidence and the earlier review.
