# OVA screening

The [OVA screening example](../../examples/ova-screening-kvm-debian/README.md)
imports a student's OVA into guest-local libvirt, starts and stops the virtual
machine, and removes it. It reports the import and lifecycle checks as a mark
out of ten. A running VM does not establish that the operating system booted. In the target workflow, the import test also reads the OVA manifest and applies its network configuration; sandbox networking is otherwise enabled by default unless the professor restricts it.

The host needs KVM, libvirt and enough storage for the input, extracted disk and
converted image. Preparation installs Debian guestfs, OCR, libvirt, QEMU and
firmware packages in the Debian guest. The example uses native `libvirt/*` operations; the separate
`VirtualBox/*` operations require a prepared VirtualBox installation.

A clean 0.1.58 installation passed all four operations for two students using
an 8.49 GB local OVA; the test host's available memory dropped below 2 GiB.
Drive intake and the guest OS boot were not verified in that run. See the
[professor guide](professor.md) for installation and project setup and the
[project guide](creating_project.md) for the operation parameters.
