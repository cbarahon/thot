# Try OVA screening with deliveries in Google Drive

This guide takes you from a fresh Debian 13 computer to an initial evaluation
of one student's OVA file stored in your Google Drive. It assumes you can sign
in to the computer as an administrator and use a web browser on that computer.
You will also use the Terminal application; copy each command into it and press
Enter. When `sudo` asks for your computer password, type it and press Enter;
the password will not appear as you type.

**This is a pilot workflow.** It imports and converts the OVA once, inventories
the resulting QCOW2 disks, probes selected Arch and Windows partitions, and captures three cold boot menu
selections. Debian guest qualification has used synthetic VDI/ext4 data only;
the instructor's actual OVA and Google Drive delivery have not been qualified.
Use a test delivery, review the evidence, and do not use the provisional rubric
for consequential marks. See the
[qualification status](../../docs/requirements.md#53-current-implementation-and-qualification-status).

This example checks storage layout and selected OS boot evidence. Lifecycle
operations are used for setup and cleanup; they do not earn points. Captured
screenshots and observations cannot identify an OS automatically, so the
instructor must map each frame to an OS landmark and record a verdict.

## 1. Prepare the computer

Use a dedicated x86-64 Debian 13 computer with a graphical desktop, internet,
hardware virtualization enabled in its firmware, and administrator (`sudo`)
access. This workflow uses KVM/libvirt, not VirtualBox. The outer VM is
configured for 4 virtual CPUs, 6 GiB RAM and a 160 GiB virtual disk; allow
additional RAM for Debian itself. The imported VM is capped at 2 CPUs and
2 GiB RAM. Nested VMs may run slowly under software emulation.

The outer guest disk is sparse and can grow considerably. During import, the
OVA archive, extracted VMDK/VDI members and converted QCOW2 disks coexist
temporarily; the Debian guest and other system files also use storage. Later
read-only inventory and OS probes reuse the imported QCOW2 disks and do not
make another full disk copy. Size the host for the import peak based on the
archive, extracted allocated size and converted disk allocation, and check free
space on both VM storage and temporary-file filesystems. An 80 GB free-space
budget may fit a particular OVA but cannot be assumed to fit every 25 GB
archive, especially when its disks expand substantially.

Open Terminal and install the prerequisites (the first command also installs
`curl` before it is used to download Thot):

```sh
sudo apt update
sudo apt install curl git nano qemu-system-x86 libvirt-daemon-system libvirt-clients virtinst libguestfs-tools cloud-image-utils
sudo systemctl enable --now libvirtd
sudo virsh net-start default
sudo virsh net-autostart default
sudo usermod -aG kvm,libvirt,libvirt-qemu "$USER"
sudo install -d -o "$USER" -g libvirt-qemu -m 2770 /var/lib/libvirt/images/thot-kvm-debian
```

If `net-start` says the network is already active, continue. Log **out of your
desktop session and back in** to apply the group changes, then open a new
Terminal and check:

```sh
test -c /dev/kvm && echo 'KVM device available' || echo 'KVM device missing'
virsh -c qemu:///system list --all
sudo virsh net-info default
df -h /var/lib/libvirt/images/thot-kvm-debian /tmp "$HOME"
```

The network should say `Active: yes`. If `/dev/kvm` is missing, enable CPU
virtualization in the computer's firmware or ask your administrator; if
libvirt access fails, check group membership with `groups` and log in again.
The current example uses the default network to prepare Debian and install packages; its student test VMs have no network device. Target architecture enables sandbox networking by default, with OVA import tests applying network instructions from the OVA manifest and professors able to restrict access.

## 2. Install Thot and obtain this example

Install a published x86-64 release that includes the KVM-Debian provider,
Google Drive delivery agent, `debian-libvirt` profile, and installed native libvirt test catalogue. The installer also
installs service components; this example uses the local CLI. It verifies the
release archive checksum.

```sh
curl -fLO https://github.com/cbarahon/thot/releases/latest/download/thot-install.sh
sudo bash thot-install.sh
thot --help
thot-alpine-agent --version
```

The release and example must be compatible. The release archive does not
include this example, so obtain the project files separately. For a published
release, use its matching tag in the checkout; replace `vX.Y.Z` below with the
installed version printed by the installer (also in
`/usr/local/share/thot/VERSION`). If the release predates this example or
does not support its profile, obtain a compatible release and matching source
from the maintainer before continuing.

```sh
git clone https://github.com/cbarahon/thot.git "$HOME/thot-source"
git -C "$HOME/thot-source" checkout vX.Y.Z
cp -a "$HOME/thot-source/examples/ova-screening-kvm-debian" "$HOME/ova-screening"
cd "$HOME/ova-screening"
mkdir -p results
thot validate
```

`thot validate` should report a valid project. If checkout or validation fails,
stop and record the exact message and installed version; do not assume that a
newer checkout works with an older release. The rest of the guide assumes all
commands are run from `~/ova-screening`, as your normal user, without `sudo`.
Return there in a new terminal with `cd "$HOME/ova-screening"`.

## 3. Prepare the Drive folder

In [Google Drive](https://drive.google.com/), create a folder in **My Drive**
and upload an ordinary `.ova` file directly into it. For the first test, use
the filename `ArchLinux_Dualboot.ova`, matching the supplied assignment. The
example does not include this OVA. You can use another name by changing the
assignment in step 7. Wait for the upload to finish, open the folder and copy
the browser address. It should look like:

```text
https://drive.google.com/drive/folders/FOLDER_ID
```

The account you authorize must be able to read the folder and file. Use a
regular file directly in the folder: Drive folders, shortcuts and Google
Docs/Sheets/Slides are not supported as deliveries; shared-drive cases have
not been qualified. The project accepts files up to 20 GiB by default, subject
to host and guest storage. Keep each filename unique unless selecting by ID.

## 4. Obtain the pilot application's details

The developer creates the Google Cloud application and bundles its client credentials in the release. For a pilot, give the developer the Google account you will use so they can add it as a test user. Never send your Google password or authorization tokens. A Workspace account may be restricted by its administrator. See the [developer guide](../../docs/guides/google-drive-developer.md).

The permission requested is read-only but applies to **all Drive files visible
to the authorized account**, not just the chosen folder. Continue only if you
accept that access. Do not put client values or tokens in the project,
screenshots, shared logs or issue reports.

## 5. Configure the example to use Drive

In Terminal, open the project configuration:

```sh
nano configuration.thot.yaml
```

Find the existing `delivery_agent` block and replace its `folder_url` with the
address you copied from your Drive folder:

```yaml
delivery_agent:
  kind: gdrive
  folder_url: https://drive.google.com/drive/folders/FOLDER_ID
```

Keep `kind` and `folder_url` at the top level, and preserve the other settings.
Save with Ctrl+O, Enter, then exit with Ctrl+X. Check the configuration:

```sh
thot validate
```

Validation checks project configuration; it does not prove that Google access
or the OVA evaluation works.

This example enables `runtime.virtiofs_enabled`. The KVM host must have
`virtiofsd` installed; the Debian preparation script checks the guest-side
virtiofs mount and the host-side exchange setup before tests run.

## 6. Sign in and test downloading one file

Run in the project directory:

```sh
thot deliveries list .
```

Thot prints an authorization link and attempts to open your browser. If it
does not open, copy the printed link into a browser while the command is waiting.
When using a remote host, first set up the SSH tunnel described below. Sign in
with the intended account, review the access
request and consent. Google may show an unverified-app warning for the pilot;
proceed only after verifying it is the application supplied by the developer.
The callback must reach Thot's localhost within five minutes. Return
to Terminal: the command should display a table including the
OVA's exact name, ID and size. The browser message alone does not establish
that the token exchange or listing succeeded.

For a headless remote host, leave the command running and note the callback
port printed by Thot. Open a separate terminal **on the computer with your
browser** (not the VS Code remote terminal), and replace both instances of
`PORT` with that number:

```sh
ssh -N -L 127.0.0.1:PORT:127.0.0.1:PORT USER@REMOTE_HOST
```

Replace `USER@REMOTE_HOST` with your SSH destination. Keep the tunnel open while you open
the printed link in your local browser and complete consent. Both ports must
match because Google redirects the browser to the port selected by Thot. Stop
the tunnel with Ctrl+C after authorization. If the local port is already in
use, restart `thot deliveries list` and use its new port. The authorization
expires after five minutes, so restart the command if necessary.

Thot saves the client credentials and access/refresh tokens in a private user
cache, normally `~/.config/thot/google-drive-token.json`. Subsequent runs as
the same Linux user can reuse it; do not use `sudo` for the commands in this
guide. If Google refuses access, check the selected account and the error in
Terminal; ask the developer to check the test-user entry, API and organization
policy. Testing consent can expire after seven days and require a new
authorization. If the cache belongs to a different OAuth client or account,
move it to a safe private backup before authorizing again. See the
[delivery guide](../../docs/guides/delivery-agents.md) for other options.

Now test a standalone download. This creates a local copy and can require the
full file size in additional free disk space:

```sh
mkdir -p review
thot deliveries get ArchLinux_Dualboot.ova . --output review/ArchLinux_Dualboot.ova
sha256sum review/ArchLinux_Dualboot.ova
```

The command prints the destination and SHA-256. Compare that digest with a
trusted digest of the original if you have one. The destination must not
already exist; choose a new output name for a retry. Keep or remove this review
copy yourself after checking it. A successful download is a useful first check,
but does not establish that evaluation works.

## 7. Connect students to their files

The supplied [students.yaml](students.yaml) contains one test student,
`student1`; [assignments.yaml](assignments.yaml) maps that student to
`ArchLinux_Dualboot.ova` using the legacy assignment format. Before running,
replace that entry with an `ova` resource as described below, using the exact
filename and Drive file ID from the inventory.

For more students, edit both files. Each student ID must match across the two
files. For example:

```yaml
# students.yaml
schema_version: thot.dev/v2
identity_field: student_id
students:
  - student_id: student1
    name: Test student one
  - student_id: student2
    name: Test student two
```

```yaml
# assignments.yaml
schema_version: thot.dev/v2
assignments:
  - student_id: student1
    resources:
      ova: {name: "student-one.ova", locator: "gdrive:FILE_ID_1"}
  - student_id: student2
    resources:
      ova: {name: "student-two.ova", locator: "gdrive:FILE_ID_2"}
```

Use the file ID shown in the inventory in each `gdrive:` locator. If you change
the file, update both its name and ID. The standalone `deliveries get`
command selects by name and cannot disambiguate by ID. For an initial test,
use distinct names. Native operations resolve to Rust executables installed
with Thot. The runner transfers the pinned executable into the disposable
Debian VM. The Debian profile configures guest-local libvirt, and the project
preparation script verifies libguestfs and OCR as an unprivileged user with
the KVM/libvirt groups used by test execution. Debian's nested KVM setup is
independent of the Alpine `no-kvmapf` policy in the
[Alpine runtime policy](../../docs/decisions/0008-alpine-no-kvmapf-kernel-policy.md).

You can also ask Thot to suggest assignments from the configured Drive folder:

```sh
thot assignments guess > proposed-assignments.yaml
```

Review the draft and add any deliveries the guess missed before running
`thot assignments import proposed-assignments.yaml`. The inventory and import tests select
`$.student.ova`, so each student needs an `ova` resource in the imported
assignment. The supplied legacy `deliverable` alone does not provide it. For
the placeholder student, the filename may not resemble the student's name or
ID, so guessing may miss it. Add `resources: {ova: {name: "ArchLinux_Dualboot.ova", locator: "gdrive:FILE_ID"}}` to that assignment, replacing `FILE_ID` with the actual Drive file ID. Replace any legacy deliverable entry for the same file with the resource entry; duplicate references to a file are rejected. If a student has multiple OVAs, select the intended entry in the configuration and review the list order. Students with no assigned OVA still receive a report. The import test reports exit code 2, and evaluation continues for the rest of the roster.

You can assign one OVA and its PDF documentation to the same student:

```yaml
assignments:
  - student_id: student1
    deliverables:
      - deliverable: "student-one.ova"
      - deliverable: "student-one-report.pdf"
```

The inventory and import tests use the assigned OVA resource. Assign exactly
one intended OVA per student. The PDF is reviewed from the instructor's private
delivery record and worksheet; Thot does not stage it into the guest or create
a PDF test.

## 8. Run and review

Confirm there is sufficient free space, the computer will remain powered on,
and internet is available for Drive and initial Debian preparation. Then run:

```sh
thot validate
thot run
thot status --watch
```

`thot run` starts a background job and prints a run ID; save it. The first run
downloads and prepares a Debian image and may take a long time. Press Ctrl+C
to stop watching status; this does not stop the background run. In another
terminal, from the project folder, inspect the log with `thot log --follow`
(Ctrl+C stops following). Monitor disk space with the `df -h` command from
step 1. Do not start another run while one is active.

The runner processes students sequentially, downloading the current Drive
file into temporary staging and exposing it read-only to the disposable guest
through virtiofs. When staging and exchange storage share a filesystem, this
export uses a hard link instead of another full-size copy. The staged input is
released after its tests; the Drive file is not deleted.
After the job finishes, inspect the results:

```sh
thot status
thot log
thot report
```

`thot report RUN_ID` opens an earlier run; replace `RUN_ID` with the printed
ID. Results and logs are stored under the project's `results/` directory.
Check each test and its diagnostics, not just the score. A pending
infrastructure result is not a student zero; a test failure can also expose
an unsupported OVA or implementation defect. Keep results private because they
can contain student names and assessment evidence.

This example records layout, GRUB, OS boot and PDF checks for instructor
review. Check reports show the evidence test IDs and a pending review state;
the automatic grade stays pending because this pilot does not yet persist review
verdicts. Copy the following worksheet into a private instructor record for
each student. Link only artifacts from the instructor report and record the
submitted OVA digest with each decision. Keep review notes and PDF evidence out
of shared project changes.

| Check | Verdict | Reason and evidence references |
|---|---|---|
| GPT present | Pass / fail / unresolved | |
| Layout and fstab | Pass / fail / unresolved | |
| GRUB menu | Pass / fail / unresolved | |
| Arch boot | Pass / fail / unresolved | |
| Windows boot | Pass / fail / unresolved | |
| PDF review | Pass / fail / unresolved | |
| Optional Alpine challenge | Pass / fail / unresolved / not attempted | |

The displayed 10-point rubric is a pilot example, not an approved grading
policy. Agree size bands, OS landmarks, PDF criteria, optional challenge credit,
and partial-credit rules with the instructor before using it for marks. Inspect
the effective configuration printed by `thot validate` to confirm platform
limits and parameter sources on the installed profile.

## 9. Record the trial

Record the installed Thot version, Debian version, host CPU/RAM and available
disk space, OVA size and virtual disk capacity, run ID, and whether each step
below succeeded. Capture the exact error and the relevant `thot log` output
for failures, including the point at which they occurred:

1. Install, KVM and libvirt checks, and project validation.
2. OAuth consent, folder listing and standalone download; compare the
   checksum if a trusted original digest is available.
3. Assignment lookup, student-by-student acquisition, import, start, stop,
   cleanup and final report. For multiple students, check the log order.
4. Verify the original remains in Drive and note disk usage or any interrupted
   downloads, timeouts, confusing messages or manual steps.

Remove credentials, tokens, authorization links and sensitive student data
before sharing diagnostics. Retry/backoff and resumable Drive downloads are
not implemented; an interrupted download may need a new attempt. See the
[OVA screening guide](../../docs/guides/ova-screening.md) for technical
details and known limitations.

### Inventory, targeted probes and boot capture

The configured workflow runs `libvirt/import_ova` first. The importer validates
and extracts the OVA, then creates the QCOW2 disks used by the VM. Inventory
and the targeted Linux and Windows probes open those QCOW2 disks read-only from
the import workspace; they do not extract or copy the OVA again. Inventory
reports the QCOW2 disk attachment order, partition metadata, and libguestfs
root candidates. This keeps the OVA, its extracted members, and the converted
disks present together only during import. Leave enough free space for that
temporary peak and the guest system.

Run [disk inspection preparation](extern/preparation/prepare-disk-inspection.sh)
after the Debian libvirt setup in the baseline. The project declares the
guestfs, filesystem-driver, Tesseract English, and OCR fixture-generation
packages. The script exercises VDI and QCOW2 inventory, the appliance, and OCR
recognition as an unprivileged account with the test account's KVM/libvirt
groups. Each `libvirt/boot_capture` starts from a disposable disk overlay and
EFI variable copy. It samples the framebuffer every 400 ms and recognizes
common GRUB, ISOLINUX/SYSLINUX, Windows Boot Manager, systemd-boot, rEFInd, and
UEFI boot-manager screens using installed Tesseract English, Spanish, and
Catalan language data. Results are YAML on stdout with the recognized screen
text and candidate menu lines. Set `detection_timeout_ms` to bound menu
detection. Omit `boot_option` to report a detected menu without sending keys;
set a one-based `boot_option` to select an entry and capture its subsequent
boot. Detection timeout is reported on stderr. Position three is an optional
challenge and is excluded from the base rubric; Arch and Windows checks use
only the first two attempts.

For host qualification, run the inventory on an instructor-owned multiroot
fixture and an authorized real OVA. Compare partition boundaries, UUIDs, EFI
paths, and all root candidates with a manual read-only inspection. Verify that
the OVA digest and disk order agree with the subsequent import. Record the
run ID, elapsed times, and peak guest scratch use. The reported allocated bytes
cover extracted archive files. Measure appliance scratch separately on the host.

### Targeted pre-import probes

The [architecture and multiboot pipeline](../../docs/architecture.md#34-multiboot-ova-inspection-import-and-boot-capture-pipeline)
shows how to pass the inventory's disk ID and one-based partition number into
`libguestfs/linux_rootfs_info` and `libguestfs/windows_system_info` with
`from_result`. Both probes use the same staged OVA when supplied with `ova`,
`disk_id`, and `partition_number`. A standalone request supplies `disk_path`
instead. Windows always needs a partition number. A standalone Linux request
without one keeps the first-root output.

The targeted results report partition identity and any limitations. Linux
reports root candidates, Btrfs subvolume identity, and selected-root fstab
references. Windows reports system files, recovery markers and selected
`CurrentVersion` registry fields when readable. Use an appliance with Btrfs,
NTFS, and hivex support for the multiboot fixture. Each OVA-backed request
reports its extraction and validation time.
