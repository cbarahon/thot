# Architecture Decision Records

This directory contains Architecture Decision Records (ADRs). Some describe future architectural intent and some record decisions tied to a particular implementation. Read each record’s scope and status before treating it as a target-wide contract. Unresolved target questions are collected in [Architecture questions and risks](../architecture-questions.md).

| ADR | Title | Scope / status |
| --- | --- | --- |
| [0001](0001-project-centered-on-demand-execution.md) | Project-centred file storage and on-demand engine execution | Implementation-specific / accepted |
| [0002](0002-userspace-first-and-sandbox-isolation.md) | Userspace-first execution and disposable sandbox isolation | Implementation-specific / accepted |
| [0003](0003-separate-observation-from-assessment.md) | Separate observations from assessment and isolate infrastructure errors | Implementation-specific / accepted |
| [0004](0004-unified-delivery-intake-and-lazy-leases.md) | Unified read-only delivery intake and lazy `InputLease` staging | Evolving (see ADR 0011) |
| [0005](0005-google-drive-desktop-oauth-readonly.md) | Single developer OAuth Desktop client with `drive.readonly` | Implementation-specific / accepted |
| [0006](0006-kvm-debian-provider-for-multiboot.md) | Add `kvm-debian` provider for multiboot and libguestfs workflows | Implementation-specific / accepted |
| [0007](0007-native-tests-prefer-apis-over-cli.md) | Native test modules prefer library APIs over CLI wrappers | Implementation-specific / accepted |
| [0008](0008-alpine-no-kvmapf-kernel-policy.md) | Persist `no-kvmapf` on the Alpine nested-KVM guest kernel | Implementation-specific / accepted |
| [0009](0009-multiboot-boot-capture-and-deferred-bindings.md) | Automated framebuffer/serial boot capture and deferred `from_result` binding | Implementation-specific / accepted |
| [0010](0010-native-daemon-runs-on-shared-runner.md) | Execute `thotd` native sandbox runs on the shared runner with projections | Implementation-specific / accepted |
| [0011](0011-deliverable-lifecycle-as-workflow-tests.md) | Model deliverable acquisition and release as workflow tests | Target Architecture |
| [0012](0012-project-local-runtime-and-shared-caches.md) | Project-local runtime storage and shared user caches | Target Architecture |
| [0013](0013-acquisition-boundary-and-risk-authorization.md) | Host-brokered acquisition and preflight risk authorization | Target Architecture |
| [0014](0014-detached-run-supervision-and-recovery.md) | Detached run supervision and recovery | Target Architecture |
| [0015](0015-instance-deliveries.md) | Instance-owned local deliveries | Target Architecture |
| [0016](0016-standalone-test-cli.md) | Standalone test executables and infrastructure exit codes | Accepted for implementation |
| [0017](0017-automated-instance-preparation.md) | Automated instance preparation and student JSONPath bindings | Accepted for implementation |
| [0018](0018-image-selection.md) | Choose the platform image for each run | Accepted and implemented |
