# Completing the Arch and Windows multiboot assessment

Planning proposal • 6 December 2026

The runnable project has since moved to [`examples/ova-screening-kvm-debian/`](../../examples/ova-screening-kvm-debian/README.md).
The configuration snippets below preserve the original proposal and may not
match the current runnable files; see the
[multiboot limitation analysis](20261207_multiboot_use_case_libguestfs_limitation_analysis.md)
and [Sprint 6 qualification record](20261207_multiboot_sprint6_qualification.md)
for the selected provider and current qualification status.

Inspect the OVF-referenced disks read-only before import. Use alternative B to capture the visible GRUB menu and the screen after selecting each menu position on a fresh boot. The instructor interprets the images. Arch and Windows are required, and Alpine is the optional challenge. [Activity statement](../../examples/ova-screening-kvm-debian/activity_statement.html)

Tests collect observations. Checks apply expectations about firmware, sizes, filesystem types, OS identity, boot outcomes and marks. A test may validate its inputs, enforce resource and ownership limits, and report operational errors. It may also use observations to control execution, such as detecting a menu before sending keys. When splitting a probe would require another disk appliance launch or a new handoff for a small amount of data, keep the probe together and expose its intermediate observations. Keep course thresholds and verdicts in checks or instructor review.

## Starting point and evidence available

Thot collects assigned deliveries, runs ordered tests that produce observations, and applies project checks and a rubric. The current example uses the Debian KVM provider to prepare a project baseline and launch an isolated guest per student. Its guest agent runs the instructor's programs there. Guest-local libvirt manages a second, inner VM containing the student's systems. The outer agent responding to Thot says nothing about a student's optional Alpine installation. Native runs can also be supervised by the daemon. The older VirtualBox activity engine has different test invocation, file resolution and report contracts. Build this assessment on the native KVM path. [Project goals](../../README.md) · [Architecture](../architecture/overview.md) · [Native daemon runs](../architecture/native-daemon-runs.md) · [Legacy VM activity reference](../implementation/vm-activity-reference.md)

The instructor reports a working Drive-to-destroy pilot. The recorded Debian 13 qualification used a local 8,487,809,024-byte OVA and verified lifecycle for two students. The current example assigns four points to import and six to start/stop/destroy. Start checks libvirt domain state. The repository has no student OVA or extracted disk available for this review. Actual disk format, partitions, installed roots, GRUB entries and boot outcomes remain unmeasured. Use the first authorized real run to fill these fields, recording the input digest and run ID. [Example and pilot conditions](../../examples/ova-screening-kvm-debian/README.md) · [Release status](../status.md) · [Current project configuration](../../examples/ova-screening-kvm-debian/configuration.thot.yaml)

Use the v4 configuration's single-file binding `$.student.ova` for preflight and import. The example's checked-in assignment uses a legacy `deliverable` field. A real roster needs the corresponding named resource, with a reviewed Drive locator where necessary. Resolve ambiguity before choosing among multiple OVAs. Associate the PDF separately for instructor review. Check the installed catalogue and effective configuration on the pilot host. The example currently uses staged inputs with VSOCK control; virtiofs remains an optional, separately qualified transport. Keep bulky working disks in guest-private scratch and export only bounded evidence. [Assignment](../../examples/ova-screening-kvm-debian/assignments.yaml) · [Project authoring](../guides/creating_project.md) · [Parameter binding](../architecture/test-parameter-bindings.md) · [Operations and scoring](../reference.md)

## What can be established before import

| Existing operation or component | Application to this activity | Boundary to address |
|---|---|---|
| Native `libguestfs/disk_info` | On a standalone disk, `virt-filesystems` produces storage objects grouped into devices, partitions and filesystems. Join rows by device and type to obtain partition size in bytes, parent, VFS, label and UUID. `virt-df` adds optional filesystem usage. | An image's file length, virtual device size, partition size and used filesystem blocks measure different things. The parsed `mbr_type` column cannot establish a GPT type GUID. A `vfat` result alone cannot distinguish FAT32. |
| Native `libguestfs/linux_rootfs_info` | Uses `virt-inspector` for distro, product, architecture and root device, then joins storage data. Useful for a single Linux root on a known fixture. | Selects the first Linux OS. A second Linux root or Windows will be missed. Account reads via `virt-cat` are best effort and unnecessary for this rubric. Allow explicit selection of a partition and preserve the matching root and mount mapping. |
| `libguestfs/linux_tinycore_info` | Its per-filesystem search, bounded reads and explicit ambiguous-result handling are useful patterns. | It identifies Tiny Core markers inside a boot initramfs. Alpine requires its own installed-root evidence. |
| Legacy engine `libguestfs/*` | Provides precedents for CSV parsing, inspector XML, timeout diagnostics and choosing among candidate disks. | Its resolver accepts a file, searches directories and can use imported-disk manifest candidates. The native executable accepts a regular, non-symlink file under `/work` or `/run/thot/inputs`. Optional `disk_name` checks the basename. It cannot select a member of an OVA. |
| Native `libvirt/import_ova` | Already bounds extraction, checks supplied manifest entries, resolves OVF disk IDs to files and hardware order, validates explicit format and virtual size, converts to qcow2, then defines the domain. Reuse this logic. | The importer accepts VMDK and VDI sources. Its qcow2 is a derived disk. Native disk inspection understands standalone qcow2 too. Supporting qcow2 *inside* a submitted OVA requires an explicit importer decision. Import removes extracted sources and attempts to remove the staged OVA. Its converted paths are internal ownership data. |

Sources for these contracts are the [native disk handler](../../apps/thot-test-modules/src/disk.rs), [disk catalogue specification](../../packaging/native-tests/disk.json), [legacy disk handler](../../crates/thot-engine/src/tests/libguestfs.rs), [Tiny Core implementation](../../crates/thot-engine/src/tests/libguestfs/tinycore.rs) and [native libvirt importer](../../apps/thot-test-modules/src/libvirt.rs).

**First qualification check.** The current native handler constructs the inventory arguments ending in `-a --format=FORMAT PATH`. The legacy handler puts the format option first and passes the path immediately after `-a`. Verify and correct the native invocation against an actual known disk before trusting any grade. The OVA profile installs QEMU and libvirt, but does not request the libguestfs inspection tools. During baseline preparation, qualify the tools, bootable appliance, supported filesystem drivers and nested execution as the actual test user. Exercise `virt-filesystems --format=vdi --all --long --uuid --csv -a DISK`, inspect a known multiroot fixture and compare with its expected layout. Installing host tools alone cannot qualify this guest path. [virt-filesystems option semantics](https://libguestfs.org/virt-filesystems.1.html) · [Alpine runtime policy](../implementation/kvm-alpine-runtime.md)

### Proposed preflight and handoff

1. **Open the frozen delivery once in the student sandbox.** Factor the importer's archive and descriptor reader for use by a proposed native `ova/inspect_disks` operation. Record OVA identity, descriptor, firmware declaration and how it was inferred, requested RAM/CPU, disk IDs, attachment order, member names, formats and virtual capacities. Preserve the existing relative regular-file, member-count, digest, expansion, free-space and backing-image checks. Treat an absent optional manifest separately from a digest mismatch. Diagnose unsupported OVF units, external disk dependencies and ambiguous boot disks. Avoid guessing from archive order or filenames.
2. **Inspect each referenced source read-only.** Before conversion or domain definition, use the validated format explicitly. Reuse disk inventory logic and run one discovery pass per appliance session to record root candidates, attaching related disks together where detection requires it. Record all recognized candidates and lightweight signatures. Reserve detailed inspection for the partitions selected by project bindings. Add partition table type, boundaries, partition type GUID and partition UUID, distinct from filesystem UUID. Guestfish provides read-only disk access, `part-get-parttype`, `part-list` and `part-get-gpt-type`. Mount explicitly identified filesystems read-only to check bounded files. Record unsupported, encrypted or unreadable objects with reasons. Collect selected fields and paths without copying account records or whole registries. [Guestfish reference](https://libguestfs.org/guestfish.1.html)
3. **Carry identity across tests.** A first pilot can inspect, emit a small inventory and discard extracted members, then invoke today's importer on the same OVA lease. This costs a second extraction but validates the separation with minimal lifecycle change. For routine runs, retain verified members in an owned guest workspace keyed to the input digest and disk IDs. Let import reuse that workspace and conversion, with cleanup on failure or retry. A native inspection wrapper can call common disk routines directly. Returning a pathname in stdout does not turn it into a v4 file binding for the next test. Keep disk images out of the evidence store.
4. **Publish observations for checks.** Emit a bounded, versioned inventory with disk IDs, numbered partition rows, storage metadata, and OS discovery hints. Record exact byte counts, labels, UUIDs, paths, and uncertainties. Project checks use those fields. An extern can collect extra facts where the catalogue lacks a probe, such as normalized GRUB entries or fstab references. It returns the data and any inspection limitations. [Native module contract and output declaration](../guides/module-developer.md)

A narrower prototype could perform inspection in a single project extern taking the selected OVA file and emit the same bounded inventory. This avoids introducing a general intermediate-file API. It is attractive only if the extern can call a packaged helper using the importer's validated reader. Duplicating extraction and OVF selection in a shell script risks inspecting a different disk from the one eventually booted. Inspection of the converted, powered-off qcow2 is a useful diagnostic comparison when source inspection fails. Record that provenance separately from a pre-import result.

### Map the inventory to the activity

| Criterion | Proposed evidence and interpretation |
|---|---|
| UEFI, 4 GB RAM and 60 GB disk | Record declared firmware and requested memory from OVF, virtual capacity from disk metadata, and effective firmware and RAM from import. Confirm GPT from the actual disk and successful UEFI startup separately. Flag firmware declarations the current VirtualBox-specific detector cannot interpret. |
| Shared EFI system partition, about 500 MB | Match the GPT ESP type GUID `c12a7328-f81f-11d2-ba4b-00a0c93ec93b`, partition bytes and FAT variant from a FAT-aware probe. Locate GRUB and Microsoft loader candidates on this ESP and resolve referenced paths. Record fallback EFI loader presence for diagnosis. Correlate Arch/Alpine boot or mount references to this ESP as applicable. A Linux kernel may live outside the ESP. |
| Installed Arch and resized root, about 20 GB | Identify the root by OS metadata (`ID=arch`, corroborated by the pacman database), resolve its storage and measure the enclosing partition. Record filesystem type, including ext4 or Btrfs, and handle subvolume mounts. The final image supports the final-size check. Initial full-disk ownership, manual install and shrink procedure need the PDF. |
| Installed Windows | Correlate inspector metadata or the installed Windows system hive and kernel tree with the OS volume and Microsoft EFI boot files. Allow MSR and recovery partitions. A spare NTFS data volume cannot identify a Windows install. Record the edition where available. Windows 10/11 LTSC IoT is a recommendation. |
| Shared volume DADES, about 10–15 GB | Match filesystem label, filesystem type and partition bytes. Resolve the Arch fstab source (e.g. UUID, PARTUUID or LABEL) to this same volume and record mountpoint/options, including `noauto`. Evaluate the student's interoperability justification in the PDF. To verify automount after reboot, inspect the live Arch mount table on a consented test login. If grading actual cross-OS writes, use a separate disposable overlay, write a unique marker in one OS and read/update it in the other, then discard it. |
| Optional Alpine | Identify a separate installed Alpine root with OS/release metadata and apk database. Inspect its boot path through Arch's GRUB and the shared ESP. The statement says freeing 2–3 GB suffices and allows shrinking another partition. Treat this as guidance and review consequent changes to Arch or DADES size. |
| Report and administration | Review the PDF's BIOS/UEFI and MBR/GPT answers, ordered screenshots, colour coding and troubleshooting. Review Device Manager, active hours/pause and disable-update explanation, Arch module/driver listings, update procedure and rolling-release comparison. A current package database or registry snapshot cannot establish the student's historical actions. Use PDF evidence for procedure and reasoning. |

Store exact byte values. Before scoring, the instructor should approve unit conventions and bands using reference disks made with the classroom tools. For example, test a nominal 500 MB at both 500,000,000 and 524,288,000 bytes, and accept partition alignment rounding within the agreed band. Evaluate size on the identified partition, allow extra Windows partitions, and avoid fixed partition numbers, menu positions and mount paths. Ambiguous identity should trigger review of that criterion.

## Selective Linux and Windows inspection

Add an optional one-based `partition_number` to `libguestfs/linux_rootfs_info` and preserve existing behavior for standalone disk callers that omit it. Add `libguestfs/windows_system_info` with a required positive `partition_number`. Both proposals accept a standalone `disk_path` or the proposed pair `ova` and `disk_id` for pre-import use. The OVA path resolves the same verified member as the inventory. Begin with repeated extraction if needed to qualify the path. Measure it on a real OVA and reuse a run-owned, read-only workspace keyed by the OVA digest and OVF disk ID if the cost warrants it. Partition numbers are scoped to a disk. Resolve them against appliance partition metadata and match the inspected root to its actual device or subvolume mapping.

- Linux emits the selected partition and root identifiers, distro and version markers, filesystem details, Btrfs subvolume where applicable, and bounded fstab entries including mount source and options. When a Btrfs partition exposes multiple possible roots, return the candidates and ambiguity. Support selecting a specific subvolume later if the pilot needs it.
- Windows mounts the selected candidate read-only and records inspector identity where available, detected Windows system directory, kernel and system-hive presence, product name, edition, build, architecture where available, and partition identity. Use bounded reads of selected registry values. Record partial or missing data for a data volume, recovery partition, encrypted or unmountable volume. A normal completed probe can report that it found no Windows markers. An unavailable appliance or a failed mount has a distinct diagnostic. GPT type and NTFS alone are common to Windows and data partitions.
- The inventory records minimal evidence such as inspector root identification, `/etc/os-release` or Windows markers alongside `os_hint` and `role_hint` when those hints can be derived. Project selectors use those hints to route detailed inspection. A missing or ambiguous hint stays visible in the report. The initial workflow can use one target disk per detailed probe and keeps cross-disk or ambiguous roots available for review.

## Bind a test parameter from an earlier result

The current v4 selector resolves input from the student record. `stats/yaml_extract` and `stats/regex_extract` already read earlier observations, and `requires` governs launch. Add a general deferred binding that passes typed values into the next test. Keep it independent of libguestfs and reuse the expression and conversion logic where practical. The proposed explicit mapping keeps existing literal and student selectors intact. [Current bindings](../architecture/test-parameter-bindings.md) · [Statistics operations](../reference.md)

```yaml
partition_number:
  from_result:
    test: inventory
    field: "$.stdout"
    jsonpath: '$.partitions[?(@.os_hint == "arch")].partition_number'
```

- Resolve `test` against an earlier test ID in the same platform and the same student's run. Validate the reference and expressions at project load. Resolve the value immediately before invocation, after the source result is available. The dependency is implicit. Binding to a source's diagnostic fields can consume a completed nonzero exit result unless a separate `requires` gate prevents it.
- Use `field` as JSONPath over the normalized result record, including stdout, stderr, exit code and other exposed metadata. With `jsonpath`, parse a selected text field as JSON or YAML and query the parsed value. With `regex`, apply the configured pattern to a text field and return the selected group. For example, `{test: probe, field: "$.stderr", regex: 'partition=([0-9]+)', group: 1}`. With neither extractor, bind the selected field directly. Allow one extractor per binding.
- Apply the destination parameter's type, limits and cardinality. A regex capture bound to an integer must parse as an integer. A scalar with multiple matches, malformed output, or an unavailable source leaves the consumer pending with the source ID and parameter recorded. An actual zero-match can be configured as `on_missing: skip` for optional Alpine. Required observations default to review when missing. Preserve match order for many-valued parameters. When binding a disk ID and partition separately, use the same unique row predicate for both. Never treat a path in stdout as a staged file. The proposed OVA operations use the existing file binding for the delivery and use result bindings for the disk ID and partition number.
- Record binding provenance and limit output parsing and regex work. Reject forward and cross-platform references. Keep tests with unrelated inputs eligible when a binding is unresolved.

## Selected boot approach

Alternative B automates the keyboard and screenshot sequence. Menu detection coordinates timing and can use GRUB serial output when configured. The inner VM already has a serial PTY, but GRUB must be configured to emit serial output for that signal to exist. Start capture before power-on. When serial is silent, sample the graphical framebuffer during a bounded early-boot window and look for a menu candidate. Keep timestamped frames and report the detection method and uncertainty. If a candidate disappears before keys can be sent, retain the surrounding frames and record that selection was missed. When no menu signal appears, save the last available frame and leave selection unobserved. Blind keys could reach firmware, a login prompt or recovery. A configurable startup deadline can use the enclosing test timeout initially, with time reserved for the post-selection delay and teardown. [Libvirt screenshot and key operations](https://libvirt.org/manpages/virsh.html)

### Proposed `libvirt/boot_capture` parameters

| Parameter | Type and semantics |
|---|---|
| `name` | Required VM name from import. Resolve it to the owned domain and source disks before starting the attempt. |
| `boot_capture` | Boolean, default `true`. Save a menu frame before key input when a candidate is available. Menu detection still coordinates selection when this flag is false. |
| `boot_option` | Positive integer, default `1`. Select the requested one-based position in the visible top-level menu. Calibrate the highlight first if the shipped menu starts on a saved or non-first item. |
| `time_to_capture_ms` | Nonnegative integer, proposed default `60000`. Delay from sending Enter to capturing the resulting frame. Bound it within the test timeout. Repeated attempts can use different delays for slower boots. |

Each invocation starts cold with install media detached, a fresh disk overlay and a copy of the same initial EFI variables. On the first attempt enable menu capture and press Enter at the first item. The next invocation starts cold, waits for a menu candidate, sends Down and then Enter. For the third, send Down twice and then Enter. If the menu starts at a different item, move to the first selectable item using a qualified navigation method and record the keys. If the highlight or ordinal cannot be established, retain evidence for review. Record pre-Enter context, key sequence with timestamps, menu detection source, requested position, time after Enter, output artifact references, stop method and diagnostics. Capture the selected highlight where practical. A submenu or separator can make ordinal navigation ambiguous. Record the observed screen and allow a later supervised diagnostic attempt. The first configured invocation supplies both the menu artifact and the first post-selection frame.

The importer currently builds an x86-64 q35/SATA domain with hard-disk boot, no network adapter and no explicit video/graphics configuration. Qualify a capture-capable display confined to the sandbox. EFI import uses fresh OVMF variables and omits the original VirtualBox NVRAM. Compare an uncertain cold boot with the originating hypervisor where available. Record effective firmware, variables provenance and resource limits. A diagnostic manual EFI launch can explain the difference. Grade default-menu behavior from the ordinary cold-boot evidence. [Native importer](../../apps/thot-test-modules/src/libvirt.rs)

The reusable operation owns reset, capture, input, timing and cleanup. Course-specific work is to choose the number of attempts and delays, then read the menu and identify the OS reached at each position. The reviewer looks for an OS-specific userspace landmark such as a labelled Linux login or Windows sign-in, and records recovery screens or unclear states for the relevant criterion. Generic banners, short timeouts and submenus may need another attempt or a manual console. Static GRUB evidence can include actual menu text, chainloader paths, UUID searches and referenced kernels. Use it to explain the frames. A project extern for live identity or the DADES mount could supplement a case where an inner guest channel or test login already exists.

## Proposed `configuration.thot.yaml`

This is a target configuration for the Drive pilot. The operation names `ova/inspect_disks`, `libguestfs/windows_system_info` and `libvirt/boot_capture`, the OVA and partition inputs on the Linux operation, and `from_result` require implementation. The example uses two proposed check extensions. `decode: stdout` parses bounded structured stdout into `observation` on each result record presented to the existing predicate. `review: instructor` leaves the check pending until an instructor records a verdict and evidence references. A first implementation can use a reviewed worksheet for these verdicts until Thot can store them. Today's configuration validator and rubric should be qualified against the new contract before adopting this file. [Project authoring](../guides/creating_project.md) · [Current scoring reference](../reference.md)

```yaml
schema_version: thot.dev/v4
project_id: ova-screening-archlinux-dualboot-libvirt
name: Arch and Windows multiboot assessment
delivery_limits: {max_bytes: 21474836480}
delivery_agent:
  kind: gdrive
  folder_url: https://drive.google.com/drive/folders/REPLACE_WITH_FOLDER_ID

sandbox_platforms:
  - id: ova-screening
    kind: kvm-alpine
    profile: alpine-ova
    resources: {cpus: 4, memory_mib: 8192, disk_gib: 100}
    limits: {student_timeout_seconds: 9000}
    preparation:
      timeout_seconds: 900
      packages:
        - dbus
        - dbus-openrc
        - polkit
        - polkit-openrc
        - libvirt
        - libvirt-client
        - libvirt-daemon
        - libvirt-daemon-openrc
        - libvirt-qemu
        - qemu-img
        - qemu-system-x86_64
        - ovmf
      scripts:
        - path: builtin/alpine-libvirt.sh
          sha256: bf4f0518895e231bba301594a5e2739f2995f5976b42bb0d48c0bc732a902bbe
          timeout_seconds: 180
        # Proposed project preparation to install and smoke-test libguestfs
        # tools and the appliance on the chosen Alpine image.
        - path: extern/preparation/prepare-disk-inspection.sh
          timeout_seconds: 600

    tests:
      - id: inventory
        test: ova/inspect_disks
        parameters: {ova: "$.student.ova"}
        timeout_seconds: 900

      - id: arch-root
        test: libguestfs/linux_rootfs_info
        timeout_seconds: 900
        parameters:
          ova: "$.student.ova"
          disk_id:
            from_result: {test: inventory, field: "$.stdout", jsonpath: '$.partitions[?(@.os_hint == "arch")].disk_id'}
          partition_number:
            from_result: {test: inventory, field: "$.stdout", jsonpath: '$.partitions[?(@.os_hint == "arch")].partition_number'}

      - id: windows-system
        test: libguestfs/windows_system_info
        timeout_seconds: 900
        parameters:
          ova: "$.student.ova"
          disk_id:
            from_result: {test: inventory, field: "$.stdout", jsonpath: '$.partitions[?(@.os_hint == "windows" && @.role_hint == "installed_system")].disk_id'}
          partition_number:
            from_result: {test: inventory, field: "$.stdout", jsonpath: '$.partitions[?(@.os_hint == "windows" && @.role_hint == "installed_system")].partition_number'}

      - id: alpine-root
        test: libguestfs/linux_rootfs_info
        timeout_seconds: 900
        parameters:
          ova: "$.student.ova"
          disk_id:
            from_result: {test: inventory, field: "$.stdout", jsonpath: '$.partitions[?(@.os_hint == "alpine")].disk_id', on_missing: skip}
          partition_number:
            from_result: {test: inventory, field: "$.stdout", jsonpath: '$.partitions[?(@.os_hint == "alpine")].partition_number', on_missing: skip}

      - id: import
        test: libvirt/import_ova
        parameters: {ova: "$.student.ova", name: student-multiboot, max_vcpus: 2, max_memory_mib: 4096}
        timeout_seconds: 3600

      - id: capture-first
        test: libvirt/boot_capture
        requires: [import]
        parameters: {name: student-multiboot, boot_capture: true, boot_option: 1, time_to_capture_ms: 90000}
        timeout_seconds: 240

      - id: capture-second
        test: libvirt/boot_capture
        requires: [import]
        parameters: {name: student-multiboot, boot_capture: true, boot_option: 2, time_to_capture_ms: 90000}
        timeout_seconds: 240

      - id: capture-third
        test: libvirt/boot_capture
        requires: [import]
        parameters: {name: student-multiboot, boot_capture: true, boot_option: 3, time_to_capture_ms: 90000}
        timeout_seconds: 240

      - id: destroy
        test: libvirt/destroy_vm
        requires: [import]
        parameters: {name: student-multiboot}
        timeout_seconds: 90

    evaluation:
      gpt_present:
        tests: [inventory]
        decode: stdout
        predicate: '$[?(@.observation.disks[?(@.partition_table == "gpt")])]'
      layout_and_fstab:
        tests: [inventory, arch-root, windows-system, import]
        review: instructor
      grub_menu:
        tests: [capture-first, capture-second, capture-third]
        review: instructor
      arch_boot:
        tests: [capture-first, capture-second, capture-third]
        review: instructor
      windows_boot:
        tests: [capture-first, capture-second, capture-third]
        review: instructor
      alpine_challenge:
        tests: [alpine-root, capture-first, capture-second, capture-third]
        review: instructor
      pdf_review:
        tests: []
        review: instructor
      rubric:
        calculation: weighted_sum
        scale: 10
        criteria:
          - {check: gpt_present, points: 1}
          - {check: layout_and_fstab, points: 2}
          - {check: grub_menu, points: 1}
          - {check: arch_boot, points: 2}
          - {check: windows_boot, points: 2}
          - {check: pdf_review, points: 2}

runtime:
  virtiofs_enabled: true
```

- The inventory publishes `disks` and `partitions` as arrays. Each partition row includes `disk_id` and `partition_number`, plus hints when available. The partition bindings request one matching row for each detailed probe. A missing Alpine hint may skip its offline probe while the console attempts still run. Resolve uncertain or conflicting hints from the observed inventory or a reviewed explicit disk and partition selection.
- Ordering puts inspection before import, without making layout observations or unresolved partition bindings a launch condition for import. Each capture requires successful import and owns its own start and stop. Each run also captures menu context so the instructor can correlate the frame with the selected position in that attempt. Positions are independent of OS identity. The third attempt may encounter an unavailable position, a recovery entry or an alternate kernel. If the ordinal cannot be established, retain the menu frame and record selection unavailable. It carries no base points by itself. A boot review can use any relevant capture. The rubric does not require successful collection of all three captures for each review verdict.
- The GPT predicate illustrates a check on the observed data. For the expected single-disk submission, the disk row is the boot disk. For multi-disk submissions, apply the check to the identified boot disk, with review when its identity is unresolved. The layout check reads the ESP and partition data, role evidence, requested resources and Arch fstab observations. The PDF review uses the PDF assigned alongside the OVA, independently of the test list. The example weights are provisional and keep Alpine outside the base score.
- The 8 GiB outer allocation, 4 GiB inner cap, 90-second capture delay and timeouts are pilot values. Compare actual host headroom, disk sizes and slowest successful reference boots before fixing them. Retain the existing pinned libvirt preparation and qualify the proposed disk-inspection preparation against the actual Alpine baseline.

## Execution, grading and planning closure

**Suggested run order.** Acquire the OVA → inspect and record layout → import from the same digest → establish an immutable boot baseline → run independent captures for the first, second and optional third menu positions → collect evidence and remove all owned domains, overlays, variables and scratch. A bad DADES label must not suppress a Windows boot attempt. Use ordered project tests with `requires` for actual prerequisites such as successful import. Cleanup belongs in each attempt's teardown and the student's finalizer, including timeout, partial import and cancellation paths. The current destroy operation verifies domain UUID and exact owned disk paths. Any overlay design must track those resources explicitly and preserve that ownership check. No concurrent writable opens or offline inspection of a running disk.

**Report and grading.** Keep lifecycle as diagnostics. Give the instructor separate results for layout, ESP, each installed root, DADES/fstab, menu presentation, each selected OS reaching userspace, and the PDF. Each result should carry observed value or bounded evidence, expected condition, source digest, and reason for pass, demonstrated mismatch or unresolved review. For boot evidence include requested position, attempt ID, selection event, elapsed time, stop method and artifact references. The reviewer records the actual label and final landmark. Distinguish missing delivery (current import exit 2), invalid submission, unsupported interpretation and infrastructure failure. A known-bad menu entry reaching recovery on qualified hardware can fail that OS while the other OS passes. A missing appliance, capture failure, lost EFI variables or exhausted host memory warrants review. Keep optional Alpine outside the base denominator. The present weighted-sum project needs an agreed bonus/manual-review policy before replacing the lifecycle mark. Avoid issuing an automatic final mark while required manual evidence is outstanding.

**Resource decision.** The example gives the outer VM 4 vCPU, 6144 MiB and a 100 GiB disk, but caps the student VM at 2 vCPU and 2048 MiB. Compare requested RAM with the activity's 4 GB target, and qualify boot at classroom-equivalent RAM with adequate outer and host headroom before attributing a Windows timeout to the submission. Measure peak host/guest storage and memory, appliance startup, conversion, boot and artifact collection. The 20 GiB submission limit measures OVA bytes, while a 60 GB virtual disk, conversion and overlays have different space requirements. Run attempts sequentially, and set per-stage and per-student deadlines from the slowest successful reference boots.

| Decision for planning close | Proposed disposition and acceptance evidence |
|---|---|
| What counts toward a mark? | Instructor approves size bands, treatment of optional resizing, supported shared filesystems, hidden-menu policy, acceptable userspace landmarks, PDF criteria, and bonus/partial-credit rules. Record the agreed decisions in the project rubric. |
| Which disk path ships first? | Qualify native inventory on standalone VDI, VMDK and derived qcow2 fixtures, then inspect an authorized real OVA in the outer guest before any domain exists. Instructor compares partition boundaries, GUIDs, labels, sizes and all roots against a read-only manual inventory. Recheck the input digest. Start with separate inspection and import, then measure whether shared extraction is needed. |
| Which boot path ships first? | Qualify alternative B on instructor-known dual-boot and triple-boot OVAs. Compare ordinary cold boot on the source VM with KVM. Require a menu frame and independent post-selection frames that an instructor can map to Arch, Windows and, on the challenge fixture, Alpine. Include a reference with a saved default and one without GRUB serial output. |
| How are incorrect and inconclusive results distinguished? | Include wrong ESP GUID with FAT present, incorrect DADES label/size, stale fstab UUID, extra Windows recovery volume, missing optional Alpine, hidden GRUB, duplicate/localised labels, direct Windows boot, and a visible entry that fails after selection. Inject missing tools, display loss, timeouts and insufficient scratch on fixtures. Verify the affected result and independent results separately. |
| When is the workflow ready? | On a configured nested KVM host run the real Drive → inspection → import → per-OS attempts → report → cleanup path twice. Record versions, reference verdicts, timings, peaks and artifact sizes. Interrupt a fixture attempt, confirm cleanup and retry from pristine state, then run a second student and verify isolation. Promote platform operations only after guest integration and catalogue/packaging verification. |

The first implementation milestone can close when a single report links the submitted OVA digest to a verified pre-import inventory, a cold-boot GRUB frame and reviewed Arch and Windows boot outcomes. The optional challenge fixture adds a third independently reviewed selection.

## Implementation sprints

The sprints below are ordered by dependency. Sprints 1 and 2 can proceed independently once the inventory output shape is agreed. Sprint 3 combines them. Sprint 4 builds on the verified importer from Sprint 1 and can proceed alongside Sprint 3. Sprints 5 and 6 integrate assessment and qualify the complete workflow. Paths are relative to the repository root. Rust signatures are proposed interfaces. Existing entry points should keep their current contracts wherever possible.

### Sprint 1 — Shared OVA reader and pre-import inventory

**Goal.** Produce structured observations from a real OVA in the outer sandbox before any student domain is defined. Preserve current import behavior and use the same validated disk references for inspection and import.

- Create `apps/thot-test-modules/src/ova.rs` and include it from `disk.rs` and `libvirt.rs`. Move the archive reader, bounded extraction, manifest verification, and descriptor parsing from `libvirt.rs`. Move the source-disk checks from `import` into the same flow so both operations validate disk references, explicit format, capacity, and backing dependencies. Check all referenced members before passing a disk to inspection or conversion. Keep domain names, QEMU conversion, OVMF setup and domain ownership in `libvirt.rs`. Keep the initial extraction per invocation, with scratch cleanup on success and failures after partial extraction. Use disposable guest reclamation as the fallback when the process is killed.

  ```rust
  pub(crate) fn open_ova(
      staged_ova: &Path,
      scratch_parent: &Path,
  ) -> Result<ExtractedOva, OvaError>;

  impl ExtractedOva {
      pub(crate) fn disk(&self, disk_id: &str) -> Option<&SourceDisk>;
  }
  ```

  `ExtractedOva` owns its scratch directory and exposes descriptor, digest, manifest state and attachment order. Each `SourceDisk` carries the OVF ID, guest-local path, validated source format and virtual bytes. Give `OvaError` distinct input and infrastructure variants, then map them at each module entry point. Keep the existing missing-OVA import exit code and legacy import result fields.

- In `apps/thot-test-modules/src/disk.rs`, split the storage inventory from the `run` dispatch. Centralize explicit image-format argument ordering and give native tool calls deadlines and bounded output. Preserve `disk_info`, existing Linux inspection, and Tiny Core output for existing callers. Add `ova/inspect_disks`, using one read-only inventory pass and a discovery pass that records root candidates without collecting per-OS detail. Extend storage facts with partition scheme, boundaries in bytes, GPT type and partition UUID, FAT variant if available, VFS, filesystem UUID and label. Preserve filesystem and partition rows as distinct objects internally. Publish a stable `partitions` array with one row per disk ID and partition number, attaching candidate hints to that row. Collect bounded ESP and boot configuration references where readable. Unknown metadata remains unknown.

  ```rust
  fn inspect_ova(request: &TestRequest) -> Result<Observation, ModuleError>;

  fn collect_inventory(
      disks: &[SourceDisk],
      deadline: Instant,
  ) -> Result<DiskInventory, ModuleError>;
  ```

- Register `ova/inspect_disks` and its file parameter in `packaging/native-tests/disk.json`. Add the proposed `examples/ova-screening-kvm-debian/extern/preparation/prepare-disk-inspection.sh` to install and exercise the selected guest tools and appliance. Qualify it using the same account, Alpine image and isolation as the production test. Retain the current libvirt preparation.
- Move the importer parser and archive regression tests with the shared code. Add fixtures for attachment order, malformed or unsupported members, manifest coverage and digest mismatches, non-self-contained disks, and distinct GPT versus filesystem identifiers. Compare inventory against an instructor-owned disk and an authorized real OVA, then verify the end-to-end import still uses the same disk order and digest. Record extraction and inspection time and peak scratch usage.

### Sprint 2 — Deferred parameter binding

**Goal.** Reuse an earlier result to supply typed parameters to a native or declared extern test while preserving the student's input staging and existing v2–v4 projects.

- In `crates/thot-core/src/test_binding.rs`, add `Binding::PriorResult(ResultBinding)`. Model the YAML mapping with a source test ID, result field, optional extractor, and missing-result policy. Use an enum internally for direct selection, JSONPath and regex so the evaluator receives one mode. Keep `{literal: ...}` available to escape a mapping. Preserve the existing `ParameterSpec` and `BoundValue` contracts.
- In `crates/thot-engine/src/test_binding.rs`, extend `parse_binding`, `compile_tests` and the effective-plan projection. Validate regex syntax and capture groups, JSONPath expressions, binding shape, and references against the full ordered platform test list, including potential sources without typed parameters. Reject result-to-file and result-to-directory bindings for this release. Keep result references same-platform and earlier in order. Separate student binding from result binding so pre-staging can complete without prior observations. Reuse typed validation and, where the contracts align, the extraction logic used by the statistics operations. A completed source with a nonzero exit can still supply diagnostic fields.

  ```rust
  pub fn bind_available_inputs(
      template: &TestTemplate,
      properties: &Map<String, Value>,
      origins: &BTreeMap<String, PropertyOrigin>,
  ) -> Result<BoundTest, BindingError>;

  pub fn resolve_result_inputs(
      template: &TestTemplate,
      bound: BoundTest,
      prior: &[ObservationRecord],
  ) -> Result<BindingResolution, BindingError>;

  pub enum BindingResolution {
      Ready(BoundTest),
      Skip { parameter: String, source_test: String },
  }
  ```

  Keep `bind_test` as a compatibility entry point for callers that require a fully bound test. The deferred resolver uses `ObservationRecord` from `sandbox_requirements.rs`. It distinguishes an unavailable result from a valid expression with zero matches. Only the latter can trigger `on_missing: skip`. Record source ID, selected field and extractor in provenance. Avoid copying raw source output into binding diagnostics.

- In `apps/thot-alpine-poc/src/main.rs`, update `resolve_test_modules`, `effective_test_plan`, `plan_student_test` and the execution loop. Compile against the ordered platform once. Use student and literal inputs for pre-staging. In the loop, apply existing `requires` gates, resolve prior-result parameters from the current student's observations, then build the native request. Use the same typed path for declared externs. Leave the existing `prior_results_parameter` ABI used by statistics modules available.
- Test direct fields, decoded JSON and YAML, regex from stderr, typed integer captures, ordered multiple matches, zero matches with both policies, truncated or malformed streams, unavailable sources, and forward or cross-platform references. Include a runner fixture where an unresolved consumer leaves unrelated tests and cleanup runnable. Verify the effective configuration identifies deferred inputs before a run and existing student-file staging still works.

### Sprint 3 — Targeted Linux and Windows facts

**Goal.** Use the inventory and deferred bindings to inspect Arch, Windows and optional Alpine before import with one targeted request per selected partition.

- Extend the dispatch and request parsing in `apps/thot-test-modules/src/disk.rs`. Accept an existing standalone `disk_path` or the proposed `ova` plus `disk_id` pair, with a positive `partition_number` for OVA-backed requests. Require the number for Windows. Retain first-Linux-root behavior when an existing standalone Linux caller omits it. Check the selected partition against the appliance's partition map rather than concatenating an assumed device name. Record the observed disk and partition in each result.
- Add a focused Windows helper in `apps/thot-test-modules/src/disk/windows.rs`. Use a read-only appliance and bounded inspection of Windows metadata and selected registry values. Return evidence for the selected candidate, including partial evidence for an encrypted, recovery or data volume. Keep the Linux probe in `disk.rs` initially. Use the same selected-device resolution, retain candidate subvolume identities, and extract the selected root's mount references and fstab. Read files as data. Existing single-root requests continue to emit their documented observation.

  ```rust
  fn linux_partition_info(
      image: &ImageSource,
      partition: NonZeroU32,
      deadline: Instant,
  ) -> Result<LinuxPartitionObservation, ModuleError>;

  fn windows_system_info(
      image: &ImageSource,
      partition: NonZeroU32,
      deadline: Instant,
  ) -> Result<WindowsPartitionObservation, ModuleError>;
  ```

  `ImageSource` owns the standalone path or the extracted OVA lease for the duration of the probe. An OS-owned partition, a recovery candidate and a shared volume should each yield distinguishable facts. Unsupported inspection and timeouts need diagnostics that checks can interpret. Keep the instructor's filesystem and OS requirements outside these probes.

- Update `packaging/native-tests/disk.json` for the added operation and input types. Express mutually exclusive input modes in the module until manifest support exists for such constraints. Keep legacy file staging for standalone calls.
- Exercise the exact inventory bindings in the proposed YAML. Qualify a fixture with Arch on Btrfs, a Windows OS volume alongside NTFS data and recovery partitions, and optional Alpine. Measure repeated extraction. If it threatens the student deadline, add a guest-private cache keyed by run and unit plus verified OVA digest. Publish atomically after validation, clean incomplete entries, and clear the cache before guest disposal. The inventory, probes and import should agree on file identity and never rely on paths emitted in stdout.

### Sprint 4 — Disposable boot attempts and screenshot artifacts

**Goal.** Capture menu and post-selection screens for the first, second and third positions without changing the imported baseline or assigning an OS verdict in the test.

- In `apps/thot-test-modules/src/libvirt.rs`, extract the owned-domain validation in `lifecycle` into a helper reused by the new dispatch. Create `apps/thot-test-modules/src/libvirt/boot.rs` for capture and key delivery. Load the parent domain by its owned UUID. For each attempt, create a separately tracked transient domain with a fresh UUID, qcow2 overlays over the verified base disks, and private copies of the initial firmware variables. Preserve CPU, memory, disk order and firmware. Enable a qualified capture-capable display without an externally exposed listener. Record attempt resources before starting and use an explicit cleanup result. On abnormal interruption, reap only matching owned child resources before removing the parent. Recover partial attempts through the per-student guest teardown when the launcher cannot clean up.

  ```rust
  fn load_owned_vm(name: &str) -> Result<OwnedVm, Failure>;

  fn boot_capture(
      args: BootCaptureParams,
      request: &TestRequest,
      ctx: &mut TestContext<'_>,
  ) -> Result<Observation, ModuleError>;

  fn wait_for_menu(
      vm: &BootAttempt,
      deadline: Instant,
  ) -> Result<MenuObservation, Failure>;

  fn select_menu_position(
      vm: &BootAttempt,
      menu: &MenuObservation,
      option: NonZeroU32,
      deadline: Instant,
  ) -> Result<SelectionObservation, Failure>;
  ```

  Arm capture before power-on. Use serial as a timing signal where present and bounded framebuffer sampling otherwise. Use the remaining attempt time for selection, capture and teardown. Validate that the requested delay fits the available capture budget, using the runner timeout as the outer bound. Emit the observed signal, requested ordinal, actual key events, confidence or inability to select, and artifact roles. Keep a last frame on uncertain detection where available. Use a completed partial observation for an unavailable ordinal. Report capture transport or resource failures as operational diagnostics.

  The native framebuffer path uses Tesseract with English data to recognize a GRUB candidate and count visible menu entries. The Alpine preparation script installs that runtime. If OCR is absent, the requested ordinal is not visible, or the menu candidate disappears, the operation returns captured partial evidence and sends no keys. The ordinal remains reviewable because a saved GRUB default or submenu layout can change the initial highlight.

- Add `libvirt/boot_capture`, its four parameters and optional output roles to `packaging/native-tests/libvirt.json`. Use fixed relative names for the menu, selected highlight, post-selection and last available frame. Set per-file caps that fit the project's virtiofs budget. Reuse `TestRequest` output declarations and the existing SDK manifest collection. Persist evidence available on partial observations without manufacturing required placeholders. Use the repository artifact digest as the report reference. Check even the interrupted path for owned-domain cleanup and preservation of the base images.
- Cover timeout arithmetic, candidate loss and ordinal key sequences with a fake console transport. On the qualified nested KVM host, verify capture with and without serial GRUB, saved default, unavailable third choice, a short menu timeout and direct Windows startup. Compare images and key timestamps with supervised observations. Interrupt an attempt and prove the same import can boot again from a pristine overlay and NVRAM copy.

### Sprint 5 — Checks, instructor review and example integration

**Goal.** Run the target configuration and present grading evidence for instructor review. Observation collection alone contributes no points.

- Extend `SandboxCheck` and validation in `crates/thot-core/src/sandbox_project.rs` for the proposed `decode: stdout` and `review: instructor` fields. Existing checks keep their current semantics. Allow an empty evidence test list for a manual PDF check. Reject unsupported field combinations. Add check evaluation in `crates/thot-engine/src/sandbox_checks.rs` and call it from `persist_student_result` in the KVM runner. Decode bounded structured stdout into a temporary observation payload for JSONPath checks. Preserve diagnostic distinctions between malformed or missing evidence and a predicate mismatch. Reuse existing rubric arithmetic.

  ```rust
  pub fn evaluate_sandbox_check(
      check: &SandboxCheck,
      observations: &[ObservationRecord],
      review: Option<&InstructorReview>,
  ) -> SandboxTestAssessment;
  ```

- In `crates/thot-engine/src/sandbox_repository.rs`, plan a review record keyed to the run revision, student and check, with reviewer, verdict, reason and evidence references. Persist it alongside the run with revision checks so two edits cannot silently replace each other. Preserve completed run evidence and calculate the reviewed mark from the original observations plus the review record. A first pilot may use the worksheet described above while review storage is pending. In that case the automatic mark remains pending. In `crates/thot-engine/src/sandbox_reports.rs` and `apps/thot-cli/src/sandbox_commands.rs`, render instructor evidence and review states using the existing report and artifact mechanisms. Keep restricted evidence within instructor views.
- In `examples/ova-screening-kvm-debian/configuration.thot.yaml`, integrate the target test order and check definitions after validating their contracts. Keep instructor-specific Drive locators and student files out of shared changes. Update the example README, parameter binding architecture, project guide and reference for the released behavior. Confirm the effective configuration shows approved limits and parameter sources.
- Test graded mismatches independently from infrastructure or unresolved reviews. Confirm a failed or absent third capture does not force the Arch or Windows checks to fail and the optional challenge does not affect the base scale. Exercise the PDF-only review, malformed observation handling, instructor artifact links, report projections and existing example compatibility.

### Sprint 6 — Release qualification

**Goal.** Demonstrate reproducible results for an actual delivery on the target host and confirm packaged modules match the example.

- Verify new catalogue entries and artifacts with `packaging/native-tests/catalogue.py`. Check the package lists in `.github/workflows/release.yml` and `deploy/install.sh` against the generated catalogue. The proposed operations extend existing binaries. Qualify release-built guest executables and the installed profile. Run `make fmt`, `make lint` and `make test` before release qualification.
- On the configured host, record Thot, Alpine, QEMU, libvirt and firmware versions, nested KVM availability, requested and effective memory, and peak disk and memory usage. Compare a known-good dual-boot and triple-boot reference with supervised cold boots. Run the Drive path twice on a permitted delivery, compare digests and evidence, and confirm the student boundary and cleanup after cancellation. Include a broken boot entry, a missing optional Alpine root and an infrastructure failure.
- Close the sprint with the instructor's approved size bands and rubric, reviewed screens for each expected OS, and a report that traces observations to the submitted OVA. Record the limits for unresolved EFI state, ambiguous menus and delayed boots so the instructor can distinguish a demonstrated mismatch from an incomplete observation.
