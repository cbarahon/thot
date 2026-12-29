# ADR 0019: Run Tests Directly on the Computer

**Status:** current, implemented in December 2026. It applies decision D12 of the [December 2026 architecture review](../architecture-review-2026-12.md#d12-what-is-in-the-first-production-release).

## Context

Starting a virtual machine for each student is not always necessary. Two cases do not need it:

- The tests do not run anything written by the student. For example, they read a PDF or compare a text file.
- Thot already runs inside a virtual machine that can be discarded.

Without a virtual machine there is no wall between a test and the professor's files. There is also no administrator inside a guest to change accounts, mount folders or install packages.

## Decision

1. The platform `local` runs the tests on the computer itself, with the professor's account. Each run shows a warning. It does not ask for approval, because the professor chose the platform ([ADR 0013](0013-acquisition-boundary-and-risk-authorization.md)).
2. The agent is the same program that Thot uses in the virtual machines. Here it runs as a normal user, only during the run, and talks to the engine through a private socket instead of VSOCK.
3. Each student has a private folder inside the run, `runtime/local/ID`. Thot deletes it when the student's tests end, and only that folder.
4. Limits:

   | Limit | How it is applied |
   | --- | --- |
   | Time | `timeout_seconds` of each test, as in the virtual machines |
   | Memory | `resources.memory_mib`, for all the processes of a student together |
   | Processor | `resources.cpus`, for all the processes of a student together |
   | Number of processes | 4096 for each student |
   | Disk | **Not limited.** Thot checks that `resources.disk_gib` are free before each student, and refuses result files larger than their declared size |

   The first four use a systemd group of processes (a *scope*) that a normal user can create. The same group is used to stop every process of a student, even one that tries to detach from its test.
5. Thot installs missing packages, but only after the professor confirms it. This is the only step of Thot that needs administrator permission. It calls `sudo apt-get`, and Thot itself continues as a normal user. `--yes` accepts it in advance. Packages are not removed afterwards, because other programs may use them. On systems not derived from Debian, Thot only lists the packages.
6. The catalogue says which tests cannot work here, and why. Today they are `libvirt/*`: they create virtual machines outside the student's folder, so Thot could not remove them after an interruption. They need `kvm-debian`.
7. Settings that Thot could not respect are refused instead of ignored: an image, preparation scripts, shared input files, a named network, and `network.student_tests: deny`.

## Consequences

- A test can read, change or delete anything that the professor can, including the saved access to Google Drive and the work of other students. The warning says so in general terms, and [configuration](../configuration.md#local-platform) in detail.
- Tests use the network of the computer. Thot cannot block it.
- Results can depend on the programs installed on the computer. Two computers can give different results, and an update between two runs can change them. The virtual machines do not have this problem.
- A student's tests start almost at once, and KVM is not needed.
- `local` must be enabled in `host.providers`, like `kvm-debian`, so a project copied from somebody else cannot use it by itself.
