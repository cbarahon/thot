# ADR 0008: Persist `no-kvmapf` on the Alpine Nested-KVM Guest Kernel

**Status:** current.

## Context

During nested-KVM execution inside the `kvm-alpine` outer guest, host KVM logs showed outer guest vCPUs stalling in `kvm_async_pf_task_wait_schedule`. Testing on Debian 13 (`kvm-debian`) showed nested KVM domains starting cleanly without this stall.

## Decision

In the `kvm-alpine` provider baseline preparation, add `no-kvmapf` (disabling KVM paravirtualized asynchronous page faults) to `default_kernel_opts` in `/etc/update-extlinux.conf`, regenerate `/boot/extlinux.conf` with `update-extlinux`, record the resulting `APPEND` line as a preparation artifact, and include this policy in the baseline cache identity. Do **not** apply `no-kvmapf` to `kvm-debian`, host kernels, or imported student VMs.

## Consequences

- **Positive**: Eliminates nested-KVM vCPU stalls on Alpine guests, survives Alpine kernel package upgrades, and ensures old cached baselines without the flag are never silently reused.
- **Negative**: Disabling guest APF may slightly reduce performance for workloads that benefit from asynchronous page faults inside the Alpine guest.

## Update, 2026-12-28

Alpine images from 3.24.2 start with Limine instead of extlinux. For them, the same option is added to every `cmdline` line of `/boot/limine/limine.conf`, which kernel updates do not change. Earlier images still use the files named above. See [ADR 0018](0018-image-selection.md).
