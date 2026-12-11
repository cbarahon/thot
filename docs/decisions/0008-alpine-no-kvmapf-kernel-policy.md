# ADR 0008: Persist `no-kvmapf` on the Alpine Nested-KVM Guest Kernel

## Context

During nested-KVM execution inside the `kvm-alpine` outer guest, host KVM logs showed outer guest vCPUs stalling in `kvm_async_pf_task_wait_schedule`. Testing on Debian 13 (`kvm-debian`) showed nested KVM domains starting cleanly without this stall.

## Decision

In the `kvm-alpine` provider baseline preparation, add `no-kvmapf` (disabling KVM paravirtualized asynchronous page faults) to `default_kernel_opts` in `/etc/update-extlinux.conf`, regenerate `/boot/extlinux.conf` with `update-extlinux`, record the resulting `APPEND` line as a preparation artifact, and include this policy in the baseline cache identity. Do **not** apply `no-kvmapf` to `kvm-debian`, host kernels, or imported student VMs.

## Consequences

- **Positive**: Eliminates nested-KVM vCPU stalls on Alpine guests, survives Alpine kernel package upgrades, and ensures old cached baselines without the flag are never silently reused.
- **Negative**: Disabling guest APF may slightly reduce performance for workloads that benefit from asynchronous page faults inside the Alpine guest.
