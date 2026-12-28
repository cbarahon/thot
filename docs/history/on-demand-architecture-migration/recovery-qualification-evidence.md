# Step 8 recovery and release qualification

Implementation: `14f165c`, `67bbef3` and `e4c9155`, on `on-demand-arch`. X01–X03 passed on 2026-12-12 for the first Bash/Alpine/local-file use case. [Machine-readable results](qualification-results.json) retain run identities, attempt histories, check values, input hashes, installed digests and resource assertions.

## Build and installation

The migrated eight-package workspace passes `make fmt`, `make lint` and `make test`. Release and static-musl builds, archive generation and catalog verification pass on the test host. The extra acknowledgment test drops the first response and requires a byte-equivalent command replay; application rejection is returned without replay. Build debug information was disabled to fit the test machines; runtime configuration uses the installed defaults.

Host: `thot-ondemand.lan`, Debian 13.7, kernel `6.12.113+deb13-amd64`, libvirt `11.3.0`, QEMU `10.0.13`. Build toolchain: Rust `1.100.1`; guest target `x86_64-unknown-linux-musl`. Execution uses an ordinary dedicated account, UID/GID 1002, group `kvm`, `qemu:///session`, systemd user services and local ext4 project/cache storage.

The operator stopped and disabled retired services, preserved the previous installation/settings separately, and installed the local archive into the canonical locations with `deploy/install.sh --archive`. No prior account cache, legacy configuration, Thot environment override, root assessment process or default libvirt network was used. The account explicitly enabled lingering for the reboot trial. Persistent `vhost_vsock` module loading and a `kvm` device-permission udev rule are operator configuration. Disposable build artifacts were reclaimed and the host's ext4 reserved-block percentage reduced from 5% to 1% to satisfy the installed 8 GiB preflight requirement. A space-preflight failure created zero attempts and zero guests.

Final archive SHA-256: `c25aab99c8b913620d24b798b8c32666c924cf4e2e625e337c05c4a74518522c`. Installer SHA-256: `b84bce4d2e2f57e78a2e65026df2c2c6f285064959bf41e65b98b71db6dc1582`.

| Installed artifact | SHA-256 |
| --- | --- |
| CLI | `fce2daf2da4df5a45e9db835e80c259a40681b9a18d24f398494d26a556d8aeb` |
| Engine and linked provider | `c814d2e2ff7f6ce97bafecff6e07be79feb0ce6be86cd46efe6cb3ec1671d138` |
| Static Alpine agent | `e00356e5404109a76f8738e584cb523a08dce68608781bd5def9283350a2ad08` |
| Static Bash module | `3041c446e5797fda704fe59ea5dcf2e37c1c4d2cdc15b2831aa639c68d6f5853` |

Profile: installed `alpine`, Alpine 3.24.1 BIOS cloud-init x86-64, Bash preparation, 1 CPU, 512 MiB, 8 GiB, NoCloud seed, no student NIC. Image SHA-512: `8d756f6fc7653daa4fb4e2e213d8a66007bcb1e5a846e28891af62c47b90685c694486c2746099ad99e9e8f5278db76b69d11dfe1e9361aa4c8406df16929a9c`. Baseline key: `08330a50ff39ffa084b9579fdba16442c5a095787400ec0f9f4547d82fec4f3d`.

## Qualification results

Each final reference run completed five students, 25 workflow nodes, 15 Bash observations and 30 resolved checks, with grades **10, 9, 5, 8 and 0**. Validation, launch/detach, watch and historical report used the installed CLI. Original and committed stream hashes matched. Warm reuse preserved the baseline inode, size, modification time and digest.

| Scenario | Run ID | Observed result |
| --- | --- | --- |
| Cold reference | `run_20261212_185308_830` | Empty account cache; exact reference counts and grades |
| Warm reference | `run_20261212_185719_075` | Same frozen digest, counts and grades; unchanged baseline |
| Transfer boundary, live-agent loss, Bash loss | `run_20261212_190117_625` | Grade 10; acquisition once; transfer and divide interrupted attempt 1 → completed attempt 2; seven total attempts |
| Partial wire transfer | `run_20261212_190547_293` | Engine killed after write counter increased 786,599 bytes, before full transfer; fresh guest completed transfer attempt 2; grade 10 |
| Cancellation | `run_20261212_190403_578` | Acquisition/transfer preserved; active and queued Bash nodes cancelled; pending grade; staging retained; active cleanup refused |
| Restart exhaustion | `run_20261212_190728_521` | Frozen budget zero; verified resources removed; interrupted Bash retained; explicit failure; no replacement guest |
| Stale pointer | `run_20261212_190818_651` | Free account lock invalidated stale metadata; unrelated named PID remained alive; new assessment completed |
| Selected group demo | `run_20261212_190908_909` | Two students, 16 nodes, both grades 10; two logical files per student |
| Selected group second | `run_20261212_191043_010` | Identical locators with different bytes; two students, 16 nodes, both grades 5 |
| Missing, denied, changed ancestor | `run_20261212_191322_282` | Distinct missing/inaccessible/invalid-input outcomes; dependent Bash blocked; grades unset |
| Actual reboot | `run_20261212_191541_769` | Same frozen plan resumed; interrupted Bash attempt 1 → completed attempt 2; six total attempts; grade 10 |

Recovery used retained inputs despite deliberately changed originals and an invalid live assessment. Acquisition was not repeated. Agent reattachment preserved the bearer and engine replacement rotated it. Reboot changed host boot identity from `31c94e97-523e-43ac-8e23-0d11f57060e8` to `661fc7c7-15bc-4d6b-9388-4913cacc531c`; the enabled user unit recovered without an assessment login. Its replacement bearer differed from the pre-reboot bearer.

Both groups used `file:shared/deep folder/level 02/level03/level04/level05/answer with spaces.sh` and `second.sh` in the same folder for logical `script` and `other`. Recorded digests matched the selected instance files. Guest probes printed the group, UID 1001, only loopback, and exactly `id-script` and `id-other`. Unassigned siblings were absent. A marker written into one student's guest never appeared in the next guest. Validation rejected an existing symlink ancestor and traversal before dispatch; replacing a valid ancestor with a symlink after freezing also failed confined acquisition.

Explicit cleanup of the warm reference rejected forged ownership pointing to an unrelated file, a symlinked staging tree and a symlinked runtime root. The unrelated sentinel remained unchanged. Valid cleanup removed staging and marked ownership cleaned while preserving byte-identical historical status, snapshots, expedients, streams, grades and report. Repeating cleanup was harmless. Reporting remained identical with a malformed live assessment and no active user service. Original hashes remained unchanged.

The final audit verified every referenced stream hash and retained available input, all 27 qualification domain XMLs without NICs, removed ownership resources, absent persistent leases, exclusively lockable baseline leases, unchanged immutable baseline, unchanged original hashes and an inactive user service with zero guests. The JSON's 37 observed domains include ten earlier preliminary domains; all 27 final qualification resources have matching captured XML. Runtime seeds and bearer credentials are excluded from the exported record.

Eight consecutive isolated launch episodes passed after a host test exposed start counters accumulating across completed runs. The launcher resets the counter for every fresh episode, tolerates the first launch of an unloaded unit, and preserves counters during recovery. An archive containing duplicate members was rejected before installation, with installed binary hashes unchanged. The earlier smoke `run_20261212_183830_655` and cold `run_20261212_184011_211` are preliminary history, outside the final gate.

## Recovery behavior

Recovery verifies frozen-plan digest, project identity, exact recorded approval and installed binary hashes before dispatch. It reconciles run/student ownership, UUID, domain name, overlay/seed, backing image and independent cache lease. Unverifiable resources remain untouched. Existing observations and resolved judgments are preserved; interrupted nodes receive a separate attempt. Retained input bytes are rehashed and never silently replaced from changed originals. Student deadlines include elapsed time and downtime; supervisor and node retry budgets are separate.

Cancellation records unfinished nodes and keeps staging/evidence. Explicit inactive cleanup validates runtime ownership and file types before removing staging/verified disposable resources. Historical status, snapshots, expedients, raw streams, grades and originals remain available. Historical sources and deployment assets are outside the active workspace and release; daemon, VirtualBox and legacy-only entry paths are rejected.

See [operator instructions](../../../deploy/ON_DEMAND.md) and [migration tracking](tracking.md).
