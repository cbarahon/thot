# Assessing submitted virtual machines

The [OVA screening example](../../examples/ova-screening-kvm-debian/README.md) assesses a virtual machine that the student exports as an OVA file. It imports the machine, examines its disks, starts it, saves pictures of the screen and deletes it. All this happens inside a Debian VM, so the student's machine never runs directly on your computer.

**State: experimental.** One real submission has been assessed from start to end. Recovery after an interruption and isolation have not been tested with a large OVA.

You need:

- **Nested virtualization**, because the student's machine runs inside another one. It is normally active on a physical computer.
- **The Debian profile.** See [the VM](creating_project.md#the-vm).
- **Permission to share files with the VM.** Add `allow_sharing: true` to `host` in `/etc/thot/system.yaml`. The file is then not copied a second time.
- **Disk space.** The original, its extracted disk and the converted one can exist together. The example reserves 80 GiB for files of up to 25 GiB.

A machine that starts is not necessarily a working system. The example saves pictures, and you decide with `thot review`.

The [list of tests](../reference/tests-reference.md) describes the `libvirt/*`, `ova/*` and `libguestfs/*` operations. The `VirtualBox/*` operations are planned for `v1.0.0` and do not work yet.
