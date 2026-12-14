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
- [`definition/assessment.yaml`](definition/assessment.yaml) holds platform
  resources, preparation, ordered tests, checks, rubric, and grade.
- [`instances/demo/instance.yaml`](instances/demo/instance.yaml) holds the
  synthetic student, Drive folder source, and assigned file identity.
- `instances/demo/deliveries/` is reserved for read-only local originals.
- `definition/extern/preparation/prepare-disk-inspection.sh` is the project
  preparation script, pinned by SHA-256 in the assessment.

The Drive folder URL and file locator are placeholders. After authorizing a
Drive test account and inventorying the intended folder, replace `FOLDER_ID`
and `FILE_ID` in `instances/demo/instance.yaml` with the verified IDs. Keep the
filename exactly as assigned, or update the resource name. Never copy a real
student identifier, Drive URL, file ID, submission, or credential into a public
checkout.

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

The base screening rubric is provisional and totals ten points: GPT (1),
layout and fstab review (2), GRUB menu (1), Arch boot (2), Windows boot (2),
and private PDF review (2). The optional Alpine challenge is excluded from
the base grade. Reviews require instructor judgment; Thot does not infer an OS
from a menu position or screenshot. Keep the PDF and completed review worksheet
private, linked to the student, run, and OVA digest outside guest intake.

| Review item | Verdict | Reason and evidence references |
| --- | --- | --- |
| Layout and fstab | Pass / fail / unresolved | |
| GRUB menu | Pass / fail / unresolved | |
| Arch boot | Pass / fail / unresolved | |
| Windows boot | Pass / fail / unresolved | |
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

## Checking the project

Use a Thot build that implements v1 projects and the `debian-libvirt` profile.
The installed release supplies system defaults and the platform profile required
for full resolution. From this directory, inspect and plan with:

```sh
thot validate
thot config show --effective
thot run --plan
```

A successful configuration check does not qualify Drive access, guest boot,
native operations, or the grading decisions. For real-provider trials, follow
the qualification procedure in the migration plan on an authorized nested-KVM
host. Report test commands and results with synthetic or redacted data only.
