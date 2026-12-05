# Main-branch OVA screening qualification — 2026-12-05

**Outcome:** One clean-install, real-OVA KVM-Alpine run passed using the
`origin/main` source at `170d8b29563370d1313ace6a763e9495aa451b5d`. This is
partial qualification of main only. It does not qualify the unmerged native
test branch or close the combined integration and Sprint 8 release gates.

## Environment and installation

- Host: `thot-poc-test.lan`, Debian 13.7, kernel
  `6.12.113+deb13-amd64`, libvirt 11.3.0, QEMU 10.0.13.
- The clean install removed the old active Thot services, configuration,
  database, Alpine cache, project directories and old VM storage. The original
  OVA and the professor's private Google Drive token cache were retained.
- The current main source was built on the host with Rust 1.100.1. The host
  release binaries and x86-64 musl Alpine binaries compiled successfully. The
  catalogue was generated and passed `catalogue.py --verify`. The staged
  distribution archive SHA-256 was
  `f783ab8e5b5edc8ce4c25d4c3b73b1e548f9e582c2ac4ca5e9350713fff98a4d`.
- `deploy/install.sh` installed the staged package. A temporary `curl` shim
  supplied that locally built archive and its SHA-256 file because the current
  commit is not a published release. The installer and archive verification
  otherwise ran unchanged. The installed version string is `v0.1.57`.
- The host started with 93 GiB free on its 118 GiB root filesystem. The
  project's explicit `runtime.virtiofs_enabled: true` enabled the opt-in
  virtiofs transport for this run.
- The run required `sudo` because the current virtiofs exchange manager needs
  root to create its per-unit host tmpfs mount. This made the initial run
  results root-owned; ownership was returned to `sysadmin` after completion so
  the professor account can inspect them. The documented non-root run workflow
  is therefore not yet usable with virtiofs enabled.

## Run and observations

- Project: `examples/ova-screening-kvm-alpine` from the tested main commit,
  with one student and the supplied OVA in the local delivery folder. The OVA
  was hard-linked from the preserved source file, not copied before the run.
- Run: `c6729c8b-dbf6-4354-915b-5cef9b7b22fa`, started
  `2026-12-05T12:56:18Z`, completed at about `2026-12-05T13:07:23Z`.
- Input: `ArchLinux_Dualboot.ova`, 8,487,809,024 bytes, SHA-256
  `3a9195aa6d7f0842f297e065bc04b66ae2da18380da287f5feaa2a273af030b5`.
  The result records `source_kind: local` and guest path
  `/run/thot/inputs/slot-0000-cdf942231dac9863/ArchLinux_Dualboot.ova`.
  QEMU attached a read-only virtiofs input and a separate writable virtiofs
  output share. The guest acknowledged the native module and verified the
  staged OVA size and digest. VSOCK remained available for control and module
  transfer; the OVA bytes were provided from the virtiofs input share.
- The pinned module was `thot.libvirt.ova-vm` version `0.1.57`, executable
  SHA-256 `fb5fd1b446beb370db4d74050e17893bc3218327e45d942331961919e55dfc82`.
- The four tests all passed, grading student1 **10/10** with clean assessment
  and cleanup:

  | Test | Result | Duration |
  |---|---|---:|
  | `libvirt/import_ova` | Passed; verified manifest and converted the 60 GiB VMDK to a 14.91 GB qcow2 | 328.951 s |
  | `libvirt/start_vm` | Passed; domain reported running with KVM acceleration | 0.752 s |
  | `libvirt/stop_vm` | Passed; forced power-off because the imported guest did not shut down | 45.599 s |
  | `libvirt/destroy_vm` | Passed; domain undefined and private VM files removed | 0.315 s |

- The OVA import omitted its network adapter under the configured platform
  policy (`network.student_tests: deny`). This run does not qualify
  network-capable student tests.
- During import, the lowest sampled `MemAvailable` was about 1.3 GiB, below
  Sprint 8's 2 GiB acceptance threshold. The lowest sampled filesystem free
  space was 53 GiB. No OOM event or unexpected reboot was observed; swap use
  stayed below 0.2 GiB.
- At completion, `virsh list --all` was empty, the per-run exchange directory
  was gone, the Alpine template/baseline remained, and the filesystem had
  92 GiB free.

## Limits and remaining gates

This run used local delivery, not Google Drive. It used the main branch's
catalogue and `libvirt/*` operations; it does not exercise code that remains on
`work/improve-test-modules`. A direct merge attempt showed conflicts in the
Alpine runner and agent, shared project and protocol models, test modules,
packaging and the OVA project. The integrated code still needs to be produced
and requalified.

The run covers one 8.49 GB OVA and one student only. It does not cover the
separate 11.96 GB attempt recorded in the Sprint 8 evidence, concurrent
students, cancellation, restart/recovery, Drive transfer, paired VSOCK timing,
or the 2 GiB memory threshold. Keep virtiofs opt-in and retain the release gate
until those checks pass. A privileged service/helper is also needed to make
virtiofs work without running the professor-facing CLI as root. The imported
VM's OS was not boot-tested beyond the libvirt running-state check.
