# Alpine provider

The engine executable injects `AlpineProvider` through the lifecycle contracts in `thot-core::sandbox_contracts::provider`. This crate accepts resolved configuration and one student environment at a time. The engine selects eligible work, supplies durable ownership acknowledgments, and evaluates observations.

The host needs Linux KVM, writable `/dev/kvm` and `/dev/vhost-vsock`, a working unprivileged `qemu:///session` connection, qemu-img, virsh, virt-install, cloud-localds, guestfish and GNU timeout. Host setup belongs to the operator. Run the provider as the professor's ordinary account.

Preparation verifies the pinned image SHA-512, expands its whole-disk ext4 root, and fetches signed packages from the corresponding Alpine main repository using the image's APK keys. The host obtains the fixed-version static APK helper from that HTTPS mirror. Guestfs installs the downloaded packages offline and records package inventory, package digests, helper identity and the generated extlinux APPEND line. The preparation deadline bounds host commands and downloads. The initial workflow supports the Alpine BIOS image and student network denial.

The shared cache contains immutable, digest-verified entries under `~/.cache/thot/alpine/<key>/`. The key covers image identity, disk size, packages, provider build, agent digest, protocol/ABI and boot policy. Each key has a builder lock. Publication uses a private directory, fsync and atomic rename. Corrupt inactive entries are quarantined. Shared locks and persistent guest lease records protect active or unreconciled assets. Cache eviction is explicit.

Each guest uses a fresh linked overlay and cloud-init seed in its run's `runtime/overlays/<uuid>/`. A durable ownership intent precedes creation. Libvirt assigns its VSOCK CID, which is checked against the accepted peer. Authentication binds the nonce and single-use secret to run and student. The injected agent must be a digest-matching static x86-64 ELF and provide the required capabilities. The guest has a locked UID-1001 account and networking is denied by omitting the NIC.

Call `Guest::close` after each student. Cleanup verifies UUID, domain name, overlay identity and references before destruction and removal, then commits the removed state and releases its cache lease record. On incomplete cleanup, retain ownership evidence for recovery.

The `qualify` Cargo example exercises actual host preparation and two isolated guests. It accepts a JSON serialization of `AlpineConfiguration`, a cache directory, and a run directory. Add `--corrupt` to exercise cache rejection/quarantine/rebuild, or `--native PATH` to negotiate and execute the static Bash SDK module. Qualification uses synthetic scripts and records lifecycle acknowledgments in its own journal.
