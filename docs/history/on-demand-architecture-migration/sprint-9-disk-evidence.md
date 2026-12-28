# Sprint 9 — Debian import and offline inspection evidence

## Implemented and retained

- Registered `libguestfs/disk_info` and `libguestfs/linux_tinycore_info` in the Debian disk package catalog with typed staged-image parameters and process observations. Both operations already had standalone contracts; the package catalog now exposes them. The disk executable accepts the multi-operation CLI and retains the no-argument SDK path for older callers.
- Added Tiny Core discovery and read-only inspection. It locates exactly one candidate gzip initramfs using filesystem listings, downloads it into a private temporary file, and reads only bounded release, issue, passwd and group metadata from newc CPIO.
- Enforced limits of 64 MiB compressed, 256 MiB expanded, 32,768 CPIO entries and 2 MiB per extracted metadata file. Invalid archives, unsafe CPIO paths, missing candidates and ambiguity have distinct outcomes. Output documents that boot overlays and persistent backup data are excluded.
- Reused the existing bounded OVA parser, VMDK validation, firmware extraction, conversion ownership manifest, stable disk IDs, Linux/Btrfs inspection and Windows registry inspection.
- Made `ova/inspect_disks` reject both or neither source. It selects libguestfs dependencies according to whether the request uses an OVA archive or an existing imported workspace.
- Updated the operation reference and disk inventory documentation.

## Validation and remaining qualification

Passed: `cargo test -p thot-test-modules --bin thot-test-disk` (19 tests), disk-module Clippy with warnings denied, `cargo fmt --all`, catalog JSON parsing and generated-catalog verification, and `git diff --check`. A direct invocation with an undeclared parameter returned the documented invalid-invocation status 2. Synthetic tests cover Tiny Core metadata parsing, malformed gzip, non-Tiny-Core archives, path validation, version inference, existing disk/OVA validation and exclusive OVA/imported source selection.

No disk image or nested KVM guest was run in this environment. Full Sprint 9 exit qualification remains open for real libguestfs fixtures, every disk format, encrypted and ambiguous images, digest preservation, and interrupted import reconstruction. No test host configuration was changed.
