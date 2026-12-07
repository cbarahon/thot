# Multiboot Sprint 3 qualification

**Date:** 2026-12-07  
**Scope:** Debian guest agent and libguestfs inventory smoke run; infrastructure
classification for unavailable inspection tools.

## Debian smoke run

An isolated synthetic project was run on `thot-poc-test` with the Debian KVM
provider. The fixture was an OVA containing a small VDI with an MBR partition
and ext4 filesystem. The project, roster, assignment, and module catalogue
were created under temporary paths; course `students.csv` and
`assignments.yaml` files were not used or changed.

Run `7759e3c9-9503-4671-9939-47737800cdbc` completed the `ova/inspect_disks`
inventory successfully (10/10 checks). It identified the VDI, `/dev/sda1`, and
the ext4 filesystem. The run log reported `staged_ova_removed: false`, and
owned-run cleanup completed. The guestfs appliance emitted a KVM access warning
for the unprivileged test account, and `sfdisk` emitted a partition GUID
warning for the MBR fixture; neither prevented the inventory result.

This verifies the Debian guest agent and the VDI/ext4 inventory path on the
configured nested-KVM host. It does not qualify QCOW2 inspection, Btrfs, NTFS,
Windows registry reads, targeted probes, boot capture, virtiofs, output
artifacts, or the full migrated multiboot project. The host did not have
`virtiofsd`, so virtiofs remains unqualified.

## Missing-tool handling

The native disk module now checks each dispatched inspection operation's
required executables. A missing command returns `ModuleError::Infrastructure`
with the operation, missing command, and detected guest distribution. The
Alpine missing-tool classification was exercised in unit tests with an empty
command path; the full Alpine guest-agent runtime run did not produce a
completed result and is still unqualified. Existing runner behavior leaves
dependent student tests pending, while CLI status reports the infrastructure
failure and API run failures retain the `infrastructure_failure` kind.

## Parity gaps and next qualification

The shared static agent and native payload work on Debian for the inventory
smoke path, and the wire protocol is unchanged. The Debian package installer
selects `apt-get`; Alpine continues to select `apk`. Full agent startup and
feature parity still need an Alpine regression run and Debian coverage for
read-only input leases, virtiofs where available, output artifacts, disk
formats/filesystems, targeted probes, and cleanup. Resolve the observed KVM
access warning if later guestfs operations fail under the same test account.

No changes were made to student or assignment source files on the test host.
