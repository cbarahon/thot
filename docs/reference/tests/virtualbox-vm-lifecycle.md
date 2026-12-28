# VirtualBox operations

[Tests reference](../tests-reference.md)

**These operations do not exist yet.** They are planned for `v1.0.0`; see [Sprint 14](../../v1.0.0-sprint-plan.md#sprint-14-virtualbox-tests). `thot validate` refuses them. To assess an OVA file now, use the [`libvirt/*` operations](libvirt-import_ova.md) on Debian.

| Operation | Parameters | Purpose |
| --- | --- | --- |
| <a id="virtualboximport_ova"></a>`VirtualBox/import_ova` | `name`, `ova` | Import the submitted VM |
| <a id="virtualboxstart_vm"></a>`VirtualBox/start_vm` | `name` | Start it |
| <a id="virtualboxstop_vm"></a>`VirtualBox/stop_vm` | `name` | Stop it |
| <a id="virtualboxdestroy_vm"></a>`VirtualBox/destroy_vm` | `name` | Delete it |

**Rule for the implementation:** Thot must record the identity of each VM that it creates and use only those. It must never start, change or delete another VM of the professor.
