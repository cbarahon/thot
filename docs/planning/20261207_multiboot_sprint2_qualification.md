# Multiboot Sprint 2 qualification

**Date:** 2026-12-07  
**Status:** Debian preparation and nested libvirt smoke qualified on `thot-poc-test`.

## Environment and image

- Outer test host: Debian GNU/Linux 13.7 (trixie), x86-64, nested KVM available at `/dev/kvm`.
- Guest image: Debian 13 generic cloud image `trixie/20261130-2678/debian-13-genericcloud-amd64-20261130-2678.qcow2`.
- Image SHA-512: `f5bb8e84eb2b99de53f38b2cfaad68364bdcebace3007235c367678f03b628d18b09fc20ee214c25c85a6f3e6eb4cdb68fce9978337e8939ca1f35d76ecf8407`.
- The run used an isolated synthetic project, a generated minimal VDI-backed OVA, and synthetic roster/assignment files under `/tmp`. It did not use or modify course roster or assignment files.

## Preparation and runtime result

Cloud-init obtained DHCP on the outer libvirt network, apt installed the configured packages, and the Debian preparation script completed with its success marker. It enabled nested KVM, started libvirt and its default network on an unused `192.168.124.0/24` subnet, and confirmed the system URI, capabilities, QEMU KVM accelerator, and OVMF files.

The synthetic native-module run passed `libvirt/import_ova`, `libvirt/start_vm`, and `libvirt/destroy_vm` (10/10). This exercised the student account's scoped `libvirt.system` access, VDI conversion, nested domain definition/start, and owned-resource cleanup. No student test was scored as failed due to infrastructure.

Installed versions recorded from the prepared guest:

| Package | Version |
| --- | --- |
| cloud-init | 25.1.4-1+deb13u1 |
| libvirt-clients | 11.3.0-3+deb13u3 |
| libvirt-daemon-system | 11.3.0-3+deb13u3 |
| ovmf | 2025.02-8+deb13u1 |
| polkitd | 126-2 |
| qemu-system-x86 | 1:10.0.13+ds-0+deb13u1 |
| virtinst | 1:5.0.0-5+deb13u1 |

## Firmware and kernel policy

The host provides the Debian 4 MiB OVMF pair (`OVMF_CODE_4M.fd` and `OVMF_VARS_4M.fd`); the resolver selects code and variables from the same pair and copies variables per VM. Existing BIOS behavior remains unchanged.

The Debian image uses GRUB 2 (`/boot/grub`) and retains kernel options in `/etc/default/grub`. Its configured command line contains no `no-kvmapf`. The nested KVM domain started successfully without that Alpine-specific workaround, so Sprint 2 does not add a Debian equivalent. This result is specific to the tested Debian image and host.

## Scope

This qualification establishes Debian image preparation, nested libvirt access, and a BIOS nested-domain lifecycle. It does not qualify UEFI guest boot, the complete multiboot disk-inspection/appliance workflow, other host kernels, or production student deliveries; those remain in the later sprint qualification.
