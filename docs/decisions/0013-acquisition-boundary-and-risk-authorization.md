# ADR 0013: Host-Brokered Acquisition and Preflight Risk Authorization

**Status:** current. Changed in December 2026: the local platform gives a warning instead of asking for approval ([D12](../architecture-review-2026-12.md#d12-what-is-in-the-first-production-release)), and the template with the professor's credentials moved to [future ideas](../future-ideas.md) ([D13](../architecture-review-2026-12.md#d13-build-or-drop-unbuilt-promises)).

## Context

Acquisition is part of the assessment workflow, but external provider credentials belong to the professor's host-side Thot installation by default. Some acquired submissions are multi-gigabyte files, so requiring a second complete host-side copy or unnecessary transfer can consume substantial workstation storage and time.

The engine must identify sensitive operations before assessment execution becomes unattended and give the professor a chance to authorize them. Risk declarations need to come from test and platform metadata rather than relying on informal descriptions.

## Decision

1. Acquisition tests normally participate in the sandbox workflow but delegate credentialed downloading to the host-side Thot local agent through the engine. Provider credentials never leave the host; the guest receives only the acquired file.
2. Acquired files are staged in run-scoped host storage. If a platform needs folder sharing, later tests access a run-scoped share that is read-only from the guest. Otherwise, the project configures a transfer test to stage the file into the sandbox. Transfer and shared access are subject to integrity verification and run-scoped ownership/cleanup.
3. Before assessment execution begins, the engine validates the resolved plan and uses test-catalog and platform-catalog metadata to identify risky operations. It notifies the professor and requires an explicit approval of each run before the run can become unattended. The approved plan is frozen for the run.
4. These operations require approval:

   | Risk | When it appears |
   | --- | --- |
   | `student-internet` | The VMs can reach the Internet (`student_tests: internet`) |
   | `student-network` | Tests use a private network of the computer (`student_tests: allow` with a named network) |
   | `guest-credentials` | `ssh/get_host_info` reads keys stored in the VM |

5. The **local platform** ([ADR 0019](0019-local-platform.md)) does not ask for approval. Thot shows this warning each time it is used: "Tests run directly on this computer. Do not use this platform to run student programs unless Thot is inside a VM." The professor is responsible for choosing it only when tests do not run student programs, or when Thot itself runs inside a VM.

## Consequences

- **Positive**: Credentials stay host-side in the default path; large files can be shared from run-scoped host staging where supported; otherwise transfer is an explicit workflow step.
- **Negative**: The engine must coordinate workflow tests with a host-side broker, platform file sharing, and explicit transfer operations. Preflight and risk catalogs become part of the authorization boundary and require trustworthy metadata and clear approval records.
- The [policies of the migration](../history/architecture-questions-migration.md#closed-implementation-policies) describe the protocol in more detail.
