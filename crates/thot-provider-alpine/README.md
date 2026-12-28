# Alpine provider

The engine executable injects `AlpineProvider` through the lifecycle contracts in `thot-core::sandbox_contracts::provider`. This crate accepts resolved configuration and one student environment at a time. The engine selects eligible work, supplies durable ownership acknowledgments, and evaluates observations.

The host needs Linux KVM, writable `/dev/kvm` and `/dev/vhost-vsock`, a working unprivileged `qemu:///session` connection, qemu-img, virsh, virt-install, cloud-localds, guestfish and GNU timeout. Host setup belongs to the operator. Run the provider as the professor's ordinary account.

The [image is chosen](../../docs/configuration.md#choosing-the-image) before the run's plan is saved. Preparation checks its SHA-512, enlarges its ext4 system, and runs the image's own `apk` in a `libguestfs` appliance with network access. `apk` checks the signature of each package. No downloaded program runs on the host. Preparation also copies the guest agent into the image, and records the package inventory and the kernel command line. Its deadline limits host commands and downloads.

Two image layouts are supported, both started with BIOS: three partitions with Limine (Alpine 3.24.2 and later), and one file system without partitions with extlinux (earlier images).

The shared cache contains immutable, digest-verified entries under `~/.cache/thot/alpine/<key>/`. The key covers the image digest, disk size, packages, provider build, agent digest, protocol/ABI and boot policy. Each key has a builder lock. Publication uses a private directory, fsync and atomic rename. Corrupt inactive entries are quarantined. Shared locks and persistent guest lease records protect active or unreconciled assets. Cache eviction is explicit.

Each guest uses a fresh linked overlay and cloud-init seed in its run's `runtime/overlays/<uuid>/`. A durable ownership intent precedes creation. Libvirt assigns its VSOCK CID, which is checked against the accepted peer. Authentication binds the nonce and single-use secret to run and student. The agent in the baseline must be a digest-matching static x86-64 ELF and provide the required capabilities. The guest has a locked UID-1001 account and networking is denied by omitting the NIC. The agent waits for a default route and DNS only in guests with Internet access. The system disk uses virtio.

Call `Guest::close` after each student. Cleanup verifies UUID, domain name, overlay identity and references before destruction and removal, then commits the removed state and releases its cache lease record. On incomplete cleanup, retain ownership evidence for recovery.

The `qualify` Cargo example exercises actual host preparation and two isolated guests. It accepts a JSON serialization of `AlpineConfiguration`, a cache directory, and a run directory. Add `--corrupt` to exercise cache rejection/quarantine/rebuild, or `--native PATH` to negotiate and execute the static Bash SDK module. Qualification uses synthetic scripts and records lifecycle acknowledgments in its own journal.
