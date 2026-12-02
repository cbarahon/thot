# KVM Alpine runtime policy

Thot prepares the Alpine guest as the nested-KVM runtime. Before it snapshots
the prepared baseline, Thot adds `no-kvmapf` to the guest's persistent kernel
command line. The option disables KVM's paravirtualized asynchronous page-fault
handling, as documented by the [Linux kernel parameters reference](https://www.kernel.org/doc/html/latest/admin-guide/kernel-parameters.html).

The option belongs to the **Alpine guest kernel**: that kernel runs libvirt and
the nested QEMU process used by test modules. It is not a setting for the Thot
host kernel or the student's imported OVA. The test host's KVM log recorded an
outer guest vCPU blocked in `kvm_async_pf_task_wait_schedule` during a nested
run; disabling guest APF is the platform workaround for that failure mode.

The baseline preparation updates `default_kernel_opts` in
`/etc/update-extlinux.conf`, runs `update-extlinux`, and verifies that the
generated `/boot/extlinux.conf` contains `no-kvmapf`. Updating the source
configuration makes the option survive Alpine kernel package upgrades that
regenerate the extlinux menu. Thot records the resulting `APPEND` line as a
preparation artifact.

The setting is enforced by the `kvm-alpine` provider, not a professor-authored
script or test definition. Its required kernel arguments and preparation
revision are part of the baseline identity. When Thot upgrades this policy, it
will create a new prepared baseline from the pinned Alpine image instead of
silently reusing one prepared without the setting. The next student clone boots
with the updated command line.

This changes guest APF behavior and may reduce performance for workloads that
benefit from asynchronous page faults. It is currently enabled for the Thot
nested-KVM Alpine runtime because the affected host/guest combination stalled
without it.
