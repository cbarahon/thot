# Sprint 6 — Network observations evidence

## Implemented

- Added `network/nmap` and `ssh/get_host_info` to the active standalone package catalog and release/install allowlists.
- Added pure Nmap host/port validation, conflict detection, literal argument construction, open-port parsing and a 1 MiB stream bound. The Nmap executable validates before launch and drains both pipes while retaining bounded output.
- Added SSH collection through OpenSSH with bounded pipes, a 30-second deadline, strict known-hosts checking and opaque `credential_ref` / `trust_store_ref` parameters. The executable refuses unsafe references and storage ownership/modes. No password is accepted.
- The planner requires explicit isolated-network policy, package prerequisites and (for SSH) both system host and platform approval for protected guest credentials. Legacy `exclude-ports` is converted to `exclude_ports`; conflicting spellings fail.
- Guest networking is attached only for a selected network operation. The KVM provider verifies the named libvirt network is active and contains no forwarding element. Other assessments retain `--network none`. SSH credentials are readable only by the operation-specific `thot-credentials` group.

## Local checks

Added tests for Nmap validation, argument construction, fixture parsing and output truncation; SSH reference validation and synthetic field parsing; and rejection of forwarding libvirt network XML. The binaries are included in package and installer allowlists.

Validation passed:

- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo check -p thot-test-modules -p thot-engine -p thot-provider-kvm -p thot-provider-alpine -p thot-alpine-agent`
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test -p thot-test-logic network --lib` (3 passed)
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test -p thot-test-modules --bin thot-test-network --bin thot-test-ssh` (3 passed)
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test -p thot-provider-kvm only_non_forwarding_network_xml_is_accepted` (1 passed)
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test -p thot-alpine-agent protected_credential_group_is_limited_to_the_ssh_operation` (1 passed for both Alpine and Debian agent targets)
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo test -p thot-engine planning:: --lib` (24 passed, including denial for policy, missing package and unapproved SSH credentials)
- `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 make lint`
- JSON contract parsing, package specification composition, `bash -n packaging/package.sh deploy/install.sh`, and `cargo fmt --all`

The provided remote test host was not modified. A live guest scan and SSH handshake remain host qualification work: this workspace does not contain a provisioned isolated libvirt lab network, fixture service, or root-owned SSH test credential/trust-store pair. Do not mark the host qualification complete until those prerequisites are installed and changed-key, authentication and timeout cases are exercised there.
