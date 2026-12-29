# Architecture decision records

Each record (ADR) explains one decision: the problem, what was decided and its consequences. The first lines of each file give its status:

- **Current:** Thot works this way. If a detail changed, the status says which.
- **Partly implemented:** some of it does not exist yet.
- **Replaced:** kept only to explain the past. The status links to what applies now.

To change a decision, correct its record and its status, or write a new record and mark the old one as replaced. Questions without a decision are in [open questions](../architecture-questions.md).

| ADR | Decision | Status |
| --- | --- | --- |
| [0001](0001-project-centered-on-demand-execution.md) | Project-centred file storage and on-demand engine execution | Current |
| [0002](0002-userspace-first-and-sandbox-isolation.md) | Userspace-first execution and disposable sandbox isolation | Current; corrected in December 2026 |
| [0003](0003-separate-observation-from-assessment.md) | Separate observations from assessment and isolate infrastructure errors | Current; made more precise in December 2026 |
| [0004](0004-unified-delivery-intake-and-lazy-leases.md) | Unified read-only delivery intake and lazy `InputLease` staging | Replaced by [0011](0011-deliverable-lifecycle-as-workflow-tests.md) and [0015](0015-instance-deliveries.md) |
| [0005](0005-google-drive-desktop-oauth-readonly.md) | Single developer OAuth Desktop client with `drive.readonly` | Partly implemented: Thot does not include the client |
| [0006](0006-kvm-debian-provider-for-multiboot.md) | Add `kvm-debian` provider for multiboot and libguestfs workflows | Current; image chosen by [0018](0018-image-selection.md) |
| [0007](0007-native-tests-prefer-apis-over-cli.md) | Native test modules prefer library APIs over CLI wrappers | Current, as a guideline |
| [0008](0008-alpine-no-kvmapf-kernel-policy.md) | Persist `no-kvmapf` on the Alpine nested-KVM guest kernel | Current |
| [0009](0009-multiboot-boot-capture-and-deferred-bindings.md) | Automated framebuffer/serial boot capture and deferred `from_result` binding | Current; project format replaced |
| [0010](0010-native-daemon-runs-on-shared-runner.md) | Execute `thotd` native sandbox runs on the shared runner with projections | Replaced by [0014](0014-detached-run-supervision-and-recovery.md) |
| [0011](0011-deliverable-lifecycle-as-workflow-tests.md) | Model deliverable acquisition and release as workflow tests | Current; corrected in December 2026 |
| [0012](0012-project-local-runtime-and-shared-caches.md) | Project-local runtime storage and shared user caches | Current; containers planned |
| [0013](0013-acquisition-boundary-and-risk-authorization.md) | Host-brokered acquisition and preflight risk authorization | Current; corrected in December 2026 |
| [0014](0014-detached-run-supervision-and-recovery.md) | Detached run supervision and recovery | Current; extended in December 2026 |
| [0015](0015-instance-deliveries.md) | Instance-owned local deliveries | Current |
| [0016](0016-standalone-test-cli.md) | Standalone test executables and infrastructure exit codes | Current |
| [0017](0017-automated-instance-preparation.md) | Automated instance preparation and student JSONPath bindings | Current |
| [0018](0018-image-selection.md) | Choose the platform image for each run | Current |
| [0019](0019-local-platform.md) | Run tests directly on the computer | Current |
