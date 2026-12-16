# OVA screening on KVM Debian

This example migrates the Arch/Windows multiboot screening activity to Thot's
`thot.project/v1`, `thot.instance/v1`, and `thot.assessment/v1` project layout.
The original Catalan activity statement remains in
[`activity_statement.html`](activity_statement.html). The implementation
imports an assigned OVA once, inventories its disks, probes selected Linux and
Windows partitions, performs three independent boot captures, destroys the
imported VM, and releases staged input after consumers finish.

This activity is a development fixture. The Debian provider, native OVA
operations, Google Drive intake, and real student submissions have not yet
passed this case's release qualification. See the [migration plan](../../docs/on-demand-architecture-migration/002-ova-screening-kvm-debian_plan.md)
and [qualification status](../../docs/requirements.md#53-current-implementation-and-qualification-status).
Do not use the provisional rubric for consequential marks before qualification
and instructor review.

## Project files

- [`project.yaml`](project.yaml) identifies the reusable project.
- [`sources.yaml`](sources.yaml) is the source template. Replace its Drive folder
  URL. The `.ova` and `.pdf` extensions are eligible for automatic matching.
  Other inventoried files stay in the instance for manual review.
- [`definition/assessment.yaml`](definition/assessment.yaml) holds platform
  resources, preparation, ordered tests, checks, rubric, and grade.
- [`instances/demo/students.csv`](instances/demo/students.csv) is the professor
  roster input; `thot deliveries guess` uses it to create the group roster and
  match OVAs and worksheets by student ID, email, or normalized name.
- [`instances/demo/instance.yaml`](instances/demo/instance.yaml) is generated
  by delivery guessing and contains the resulting group assignments.
- `instances/demo/deliveries/` is reserved for read-only local originals.
- `definition/extern/preparation/prepare-disk-inspection.sh` is the project
  preparation script, pinned by SHA-256 in the assessment.

The Drive folder URL is a placeholder. Set it in `sources.yaml`, authorize the
Drive account, then run `thot deliveries guess` from this project directory.
The command guesses both OVA and PDF worksheet assignments. The PDF is an
optional delivery for manual review. Guessing lists files that need manual
assignment and students with no assignment. Open `instances/demo/instance.yaml`
to fill in blank student IDs and select a role for any file with a blank
resource key. For staged one-student qualification, use
`thot deliveries guess --student STUDENT_ID`.

For an isolated local qualification copy, change only the instance source to
`kind: local` and set the assignment locator to
`file:student1/ArchLinux_Dualboot.ova`. Place the original at
`instances/demo/deliveries/student1/ArchLinux_Dualboot.ova`. The engine must
not fall back to this file when Drive acquisition fails. Preserve nested paths
and do not modify originals.

## Activity workflow and evidence

The ordered workflow has eleven logical nodes: acquisition; import; inventory;
Arch root, Windows system, and optional Alpine root probes; three cold boot
captures; destroy; and release. A valid missing Alpine match skips only the
Alpine probe. Missing or ambiguous required partition bindings remain pending.
Independent captures are still attempted when another evidence node fails;
teardown and provider cleanup remain required.

The assessment separates a ten-point **Automated grade** from the ten-point
**Final grade**. The automated grade aggregates an EFI rubric (EFI partition
present, FAT32, and 100–500 MiB) with checks for GPT, Arch, its root fstab,
installed Windows, and UEFI import. It does not depend on review decisions.
The final grade includes those checks plus instructor reviews for the DADES
partition, actual Arch and Windows boot evidence, and the private worksheet.
GRUB menu detection is automatic. The optional Alpine challenge is excluded
from both base grades. Keep the PDF and completed review worksheet private,
linked to the student, run, and OVA digest outside guest intake.

| Review item | Verdict | Reason and evidence references |
| --- | --- | --- |
| Arch boot | Pass / fail / unresolved | |
| Windows boot | Pass / fail / unresolved | |
| DADES partition layout | Pass / fail / unresolved | |
| PDF review | Pass / fail / unresolved | |
| Optional Alpine challenge | Pass / fail / unresolved / not attempted | |

Record the OVA digest and run ID with the private worksheet. The optional
challenge is outside the base rubric; unresolved required reviews keep the
final grade pending.

The assessment caps the assigned file at 25 GiB, outer resources at 2 CPUs,
4096 MiB RAM, and an 80 GiB sparse disk, and nested VM resources at 2 CPUs and
2048 MiB RAM. The 80 GiB project disk budget is sized for a 25 GiB OVA workflow
with up to two OVA-sized working copies and safety headroom. It is an explicit
project override; generic platform defaults cover only platform needs and do
not include student delivery sizes. Preparation has a 1800 second limit.
Student test networking is denied. The host must explicitly permit sharing and
set its per-guest disk ceiling to at least 80 GiB. The provider checks actual
available storage against the configured platform disk capacity and rejects
insufficient capacity rather than silently resizing. The staged delivery also
occupies storage while the run is active. Import removes each extracted disk
after its final successful conversion, but archive extraction and conversion
still overlap temporarily. Measure peak use with the real 25 GiB boundary
fixture before qualification.

The OVA readers accept byte counts and scaled OVF disk capacities such as
`byte * 2^30`. For a standalone stream-optimized VMDK whose embedded filename
differs from the archive member, Thot puts the verified disk under its
declared name in an isolated scratch directory. A transient transport error
during import gets one retry in
a fresh guest using the same verified staged file. If the guest disconnects
during release, Thot can reclaim staging after it verifies that the owned
guest and its shared input are gone. Arch and Windows probes skip when
successful inventory contains no matching partition. Inventory checks still
record the missing evidence, and checks depending on an unavailable probe can
remain pending.

## Checking the project

Use a Thot build that implements v1 projects and the `debian-libvirt` profile.
The installed release supplies system defaults and the platform profile required
for full resolution. From this directory, inspect and plan with:

```sh
thot validate
thot config show --effective
thot run --plan
```

After a run is completed or failed, refresh its evaluation from committed test
outputs without repeating long-running tests:

```sh
thot run checks [RUN_ID]
```

Without `RUN_ID`, Thot reevaluates the selected run in this project. The command
updates that run in place and preserves instructor review decisions. The
`automated` grade can be reported as soon as its evidence-backed checks resolve;
the `final` grade remains pending until required reviews are recorded.

A successful configuration check does not qualify Drive access, guest boot,
native operations, or the grading decisions. For real-provider trials, follow
the qualification procedure in the migration plan on an authorized nested-KVM
host. Report test commands and results with synthetic or redacted data only.
