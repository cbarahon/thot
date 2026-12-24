# Sprint 12 — Distribution, recovery and release evidence

## Release audit and fixes

- The standalone registry contains 28 test-operation contracts. The current package specs provide 24 executable operations; the four case-sensitive VirtualBox contracts are explicitly withheld. The generated `tests.json` catalog has 27 entries after adding the three engine-owned delivery nodes. `catalogue.py::verify_inventory` now fails generation if an operation is omitted, assigned to a different package, or missing from both the package specs and the unavailable list. Duplicate catalog IDs, contract differences and executable digest drift continue to fail generation/verification.
- The archive/install inventory check had fallen behind registered operations. `deploy/install.sh` now expects `libguestfs/disk_info`, `libguestfs/linux_tinycore_info`, `libvirt/start_vm` and `libvirt/stop_vm` in the installed catalog. Before this correction, the installer rejected the generated catalog before changing installed files.
- The Alpine host replay found the pinned `apk-tools-static-3.0.12-r0.apk` absent from the Alpine v3.24 mirror (404). The currently published v3.24 helper is `3.0.13-r0`; the provider pin and cache identity now use that revision. The test cache recorded helper SHA-256 `1905fd9dbdf142e8d8d61ed7b8b08cfbd39beeabd377c22399981d0ee1c0cd06`.
- Debian guest preparation assumed the generic cloud image had a `libvirt-qemu` group. A real guest build failed at `usermod` because that group is absent when the profile does not install libvirt. The preparation command now adds the student only when the group exists, and the Debian baseline builder revision moved from v6 to v7 so the old cached image cannot hide the change.

## Build and package checks

Host toolchain: Rust/Cargo 1.99.1 on Linux x86-64. The test host is Debian 13.7 (`6.12.113+deb13-amd64`), libvirt 11.3.0 and QEMU 10.0.13, with `/dev/kvm` available.

Passed:

- `make fmt`
- `make lint` with warnings denied
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 make test`: 285 passed, 0 failed, 5 ignored across 41 test targets. Ignored tests require privileged namespaces or the dedicated KVM qualification harness.
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_RELEASE_DEBUG=0 make build`
- Locked static musl builds of `thot-alpine-agent` and `thot-test-modules`
- `packaging/package.sh target/release target/x86_64-unknown-linux-musl/release /tmp/thot-sprint12-dist`, which generated metadata and ran `catalogue.py --verify`; the installer accepted the exact staged member list and binary identities.
- Archive checksum verification, host installer archive validation, installed catalog count and each installed operation binary SHA-256.

The generated archive contains 31 regular files and has SHA-256 `1308510a0defa8632f27da3917f37115984d3bc7067e090bb7826c15541a1f70`. The installed bundle reported 27 catalog entries, with no VirtualBox operation. The installer replaced the existing test-host build, then exercised `--uninstall`, verified binaries/catalog removal and preservation of run evidence, performed a clean archive installation, and confirmed the historical Alpine report remained byte-identical after reinstall.

## Host workflow results

| Profile and run | Result |
| --- | --- |
| Alpine `bash-hello-world`, `run_20261218_235745_770` | 25 attempts completed across five synthetic students; checks and grades matched the fixture (10, 9, 5, 8, 0). All owned guests were removed. Reassessment with `thot run checks` produced byte-identical report JSON. |
| Debian `test/output_fixture`, `run_20261219_000846_000` | One guest attempt completed, committed the required 4,096-byte artifact with SHA-256 `f600eca824e84a43f0691b267bd620e462c50da165c5b80e17aecb7a924f1fa8`, and resolved the check. The owned guest was removed. |
| Debian `bash/run` planning check | Rejected before allocation because `bash/run` is declared for Alpine only. This confirmed provider compatibility rejection. |

The first Alpine host attempt, `run_20261218_235359_788`, retained five infrastructure failures and the exact 404 diagnostic for the stale APK helper. It was not rewritten; the successful retry used the v3.24 helper pin and a new baseline key. An initial Debian fixture attempt likewise retained the missing-group failure. The successful retry used Debian builder revision v7. After both successful runs, `virsh list --all` showed zero session domains, zero system domains, and the user service was inactive.

## Remaining release gates

- The host has no `VBoxManage` installation and no qualified isolation boundary. All four VirtualBox operations remain unavailable; the test host was not modified for VirtualBox.
- No disposable OVA fixture was available for end-to-end Debian disk inspection, OVA import, nested libvirt lifecycle, boot capture or interruption cleanup. Unit/synthetic coverage and the Debian provider artifact smoke do not close these VM gates.
- The full HandTime workflow was not run through a guest against a disposable network service. Module-level HTTP/REST tests use synthetic controlled endpoints; the example’s placeholder URL is not usable. The [migration map](../reference/tests/migration-map.md) records that restriction.
- No test changed a previously frozen SDK plan across two semver releases or exercised a release rollback. Historical report reads and offline reassessment survived uninstall/reinstall, but cross-version rollback compatibility remains open.
- This sprint did not directly invoke every operation/package outside Thot and through each provider. Release and hardware claims remain limited to the exact checks above. Sprints 9–12 do not pass the full release checklist until the remaining host and rollback gates close.
