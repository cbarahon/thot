# Sprint 8 qualification evidence (attempt 1)

**Date:** 2026-12-04
**Environment:** `thot-poc-test`, Debian 13 nested-KVM host
**Outcome:** Inconclusive; host became unreachable during first-unit input export verification. This attempt does not pass or fail the VM lifecycle gates.

## Setup

- Confirmed `no-kvmapf` was present in the Debian kernel command line after the host reboot.
- Confirmed libvirt reported no existing domains before the run, host memory availability was about 11.3 GiB, and root storage had about 93 GiB free.
- Used an isolated copy of the OVA project, not the live course project. The isolated roster contained three units assigned the same Drive object, whose size was exactly **11,963,662,848 bytes**.
- Enabled `runtime.virtiofs_enabled` in that copy, set a 64 MiB/1,024-inode output tmpfs, and added the packaged `thot.test.output-fixture` operation to request a 60 MiB output. The fixture module and the matching host CLI, Alpine agent, and native module catalogue were built from this checkout; its module catalogue version was `0.1.57`.
- Started run `d2b42878-7396-4ee2-8da7-0d0c16027df3` with the workspace-built CLI. Thot created a new portable run folder and prepared the project baseline.

## Last reachable state

The immutable Drive acquisition completed: its content-addressed object had the exact expected byte size. Thot then created the first unit's per-unit virtiofs input export. The export file also reached the exact expected size, and the runner was still reading it to verify the exported digest.

At runner elapsed time 21m19s, the last successful host sample showed:

| Measure | Value |
| --- | ---: |
| Runner RSS | 29,264 KiB |
| Runner CPU | 93.1% of one logical CPU |
| Host `MemAvailable` | 11,722,208 KiB (about 11.2 GiB) |
| Root filesystem free | 75,117,989,888 bytes (about 69.9 GiB) |
| Domains returned by `virsh list --all` | none |
| Thot output tmpfs mounts visible | none |

The host stopped responding over both IPv4 (`192.168.1.61`) and IPv6 (`fd04:1bbe:ef3a::6c3`) within the next polling interval. The test VM's neighbor entry failed while other LAN devices remained reachable. Subsequent SSH attempts timed out or returned `No route to host`.

## What this establishes

- Real Drive intake and immutable acquisition accepted the exact-sized object.
- The host started creating and hashing a per-unit virtiofs export.
- The captured memory and storage values do not show memory exhaustion or a full filesystem immediately before connectivity was lost.
- The runner was CPU-bound during local export verification; that work took several minutes and needs a paired transport timing.

## What remains unknown

The host became unreachable before the next observation. This evidence cannot establish whether a guest launched in that interval, why connectivity was lost, whether the machine rebooted, or what cleanup/recovery state remained. No grade, guest digest, mount-readiness, import/start/stop/destroy, output-collection, cancellation, restart, or VSOCK-comparison result is claimed.

On host recovery, inspect the run journal, worker log, kernel/system logs, libvirt domain list and share ownership journals before cleanup. Preserve the run folder and delete only artifacts that are verified as owned by this attempt. Resume the remaining Sprint 8 matrix and repeat the same OVA under VSOCK for a paired comparison. Do not switch the default or retire VSOCK based on this attempt.
