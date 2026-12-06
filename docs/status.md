# Current status

Release 0.1.58 supports local KVM Alpine assessments and a separate daemon
workflow with a VirtualBox agent. The installed native catalogue contains the
operations listed in the [reference](reference.md). Project validation checks
configuration before a run. Native modules and the Alpine agent are packaged
with the release.

A fresh installation on Debian 13 ran the OVA screening example with an
8,487,809,024-byte local OVA. Two students each passed import, start, stop and
destroy (10/10) before the third was left running. The guest operating system
was not boot-verified. Available host memory fell below 2 GiB during import.
The host's saved Google Drive refresh token had expired or been revoked, so this
run used local delivery. Drive transfer, concurrent runs, cancellation and
recovery still need real-environment qualification.

Virtiofs is opt-in and requires a privileged worker for host exchange mounts.
VSOCK remains the control transport and the default delivery transport. The
current main release does not contain every development from the separate
native-test branch; integration of those changes remains incomplete.
