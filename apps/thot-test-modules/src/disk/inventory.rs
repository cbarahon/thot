//! Read-only OVA and imported-disk inventory routines used by Thot's disk module.
//! Author: Carlos; creation date unknown; last edited 2026-12-13.

use super::*;
use ova::{OvaError, SourceDisk};
use std::fs;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OvaParameters {
    #[serde(default)]
    ova: Option<PathBuf>,
    #[serde(default)]
    imported_vm: Option<String>,
}
/// Inspect ova for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(super) fn inspect_ova(request: &TestRequest) -> Result<Observation, ModuleError> {
    let params: OvaParameters = parameters(request)?;
    let uses_ova = validate_source(&params)?;
    super::require_inspection_tools("ova/inspect_disks", uses_ova)?;
    if let Some(name) = params.imported_vm {
        let (paths, ids) = imported_disks(&name)?;
        let disks = paths
            .into_iter()
            .zip(ids)
            .map(|(path, disk_id)| {
                let virtual_bytes = super::qemu_virtual_size(&path)?;
                Ok(SourceDisk {
                    disk_id,
                    member: path.file_name().unwrap_or_default().into(),
                    path,
                    format: "qcow2",
                    virtual_bytes,
                })
            })
            .collect::<Result<Vec<_>, ModuleError>>()?;
        let started = Instant::now();
        let inventory = collect_inventory(&disks, started + Duration::from_secs(300))?;
        return Ok(success(
            json!({"schema_version":1,"source":"imported_qcow2","disks":inventory.disks,
            "partitions":inventory.partitions,"root_candidates":inventory.roots,"limitations":inventory.limitations,
            "inspection_ms":started.elapsed().as_millis()}),
        ));
    }
    let ova_path = params.ova.ok_or_else(|| ModuleError::InvalidRequest {
        message: "supply ova or imported_vm".into(),
    })?;
    let started = Instant::now();
    let ova = match ova::open_ova(&ova_path, &ova::scratch_parent()) {
        Ok(ova) => ova,
        Err(OvaError::Invalid(message)) => {
            return Ok(Observation {
                exit_code: 1,
                stderr: message,
                stdout: String::new(),
            });
        }
        Err(OvaError::Platform(message)) => return Err(ModuleError::Infrastructure { message }),
    };
    let extraction_ms = started.elapsed().as_millis();
    let started = Instant::now();
    let inventory = collect_inventory(&ova.disks, started + Duration::from_secs(300))?;
    let descriptor = &ova.descriptor;
    Ok(success(json!({
        "schema_version": 1,
        "ova_sha256": ova.sha256,
        "ova_size_bytes": ova.size_bytes,
        "descriptor": ova.descriptor_member,
        "verified_manifest": ova.manifest,
        "firmware": if descriptor.efi { "efi" } else { "bios" },
        "firmware_source": descriptor.firmware_source,
        "declared_network_adapters": descriptor.networks,
        "source_ostype": descriptor.source_ostype,
        "extracted_allocated_bytes": ova.extracted_allocated_bytes,
        "requested_vcpus": descriptor.cpu,
        "requested_memory_mib": descriptor.memory,
        "disks": inventory.disks,
        "partitions": inventory.partitions,
        "root_candidates": inventory.roots,
        "limitations": inventory.limitations,
        "extraction_and_validation_ms": extraction_ms,
        "inspection_ms": started.elapsed().as_millis(),
    })))
}

fn validate_source(params: &OvaParameters) -> Result<bool, ModuleError> {
    match (params.ova.is_some(), params.imported_vm.is_some()) {
        (true, false) => Ok(true),
        (false, true) => Ok(false),
        _ => invalid("supply exactly one of ova or imported_vm"),
    }
}

#[derive(Deserialize)]
struct ImportedOwnership {
    disk_paths: Vec<PathBuf>,
    #[serde(default)]
    disk_ids: Vec<String>,
}
/// Imported disks for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(super) fn imported_disks(name: &str) -> Result<(Vec<PathBuf>, Vec<String>), ModuleError> {
    if !ova::safe_name(name) {
        return Err(ModuleError::InvalidRequest {
            message: "invalid imported_vm name".into(),
        });
    }
    let root = super::ova::libvirt_storage_root().join(name);
    if !root.exists() {
        return Err(unreadable(format!("there is no imported VM named {name}")));
    }
    let canonical_root = root
        .canonicalize()
        .map_err(|e| ModuleError::Infrastructure {
            message: format!("import workspace unavailable: {e}"),
        })?;
    if canonical_root != root {
        return Err(ModuleError::InvalidRequest {
            message: "unsafe imported VM workspace".into(),
        });
    }
    let owner: ImportedOwnership =
        serde_json::from_slice(&fs::read(root.join("ownership.json")).map_err(|e| {
            ModuleError::Infrastructure {
                message: format!("cannot read imported disk manifest: {e}"),
            }
        })?)
        .map_err(|e| ModuleError::Infrastructure {
            message: format!("invalid imported disk manifest: {e}"),
        })?;
    if owner.disk_paths.is_empty() || owner.disk_paths.len() != owner.disk_ids.len() {
        return Err(ModuleError::InvalidRequest {
            message: "imported disk manifest has no complete disk index".into(),
        });
    }
    for (path, id) in owner.disk_paths.iter().zip(&owner.disk_ids) {
        let metadata = fs::symlink_metadata(path).map_err(|e| ModuleError::Infrastructure {
            message: format!("imported disk unavailable: {e}"),
        })?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || path.canonicalize().ok().as_deref().and_then(Path::parent) != Some(root.as_path())
            || !ova::safe_name(id)
        {
            return Err(ModuleError::InvalidRequest {
                message: "unsafe imported disk manifest entry".into(),
            });
        }
    }
    Ok((owner.disk_paths, owner.disk_ids))
}

struct DiskInventory {
    disks: Vec<Value>,
    partitions: Vec<Value>,
    roots: Vec<Value>,
    limitations: Vec<String>,
}
/// Collect inventory for Thot native test module behavior.
///
/// # Parameters
/// - `disks`: Value consumed by this function.
/// - `deadline`: Value consumed by this function.
fn collect_inventory(
    disks: &[SourceDisk],
    deadline: Instant,
) -> Result<DiskInventory, ModuleError> {
    let images: Vec<_> = disks
        .iter()
        .flat_map(|source| {
            image_args(&Disk {
                path: source.path.clone(),
                format: source.format,
            })
        })
        .collect();
    let objects = storage_objects(images.iter().cloned(), deadline)?
        .map_err(|obs| unreadable(format!("virt-filesystems failed: {}", obs.stderr)))?;
    let mut limitations = Vec::new();
    let inspector_args = ["--no-applications".into(), "--no-icon".into()]
        .into_iter()
        .chain(images.iter().cloned())
        .collect::<Vec<_>>();
    let inspector = run_tool_until("virt-inspector", &inspector_args, deadline)?;
    let roots = if inspector.status.success() {
        parse_roots(&inspector.stdout)?
    } else {
        limitations.push(format!(
            "OS discovery failed: {}",
            diagnostic(&inspector.stderr)
        ));
        Vec::new()
    };

    let mut partitions = Vec::new();
    let mut disk_rows = Vec::new();
    let mut commands = FishCommands::default();
    for (index, disk) in disks.iter().enumerate() {
        let device = format!("/dev/sd{}", char::from(b'a' + index as u8));
        commands.add(["-part-get-parttype", &device]);
        commands.add(["-part-list", &device]);
        disk_rows.push(json!({
            "disk_id": disk.disk_id,
            "attachment_index": index,
            "device": device,
            "source": disk.member,
            "source_format": disk.format,
            "virtual_size_bytes": disk.virtual_bytes,
        }));
        for object in objects
            .iter()
            .filter(|row| row["type"] == "partition" && row["parent"] == device)
        {
            let Some(name) = object["name"].as_str() else {
                continue;
            };
            let Some(number) = name
                .strip_prefix(&device)
                .and_then(|n| n.parse::<u32>().ok())
            else {
                limitations.push(format!("Cannot map partition device {name}"));
                continue;
            };
            let number_arg = number.to_string();
            commands.add(["-part-get-gpt-type", &device, &number_arg]);
            commands.add(["-part-get-gpt-guid", &device, &number_arg]);
            let fs = objects
                .iter()
                .find(|row| row["type"] == "filesystem" && row["name"] == name);
            let candidates: Vec<_> = roots.iter().filter(|root| root["device"] == name).collect();
            let hint = if let [root] = candidates.as_slice() {
                &root["os_hint"]
            } else {
                &Value::Null
            };
            let fat = fs.is_some_and(|row| row["filesystem_type"] == "vfat");
            if fat {
                commands.add(["-blkid", name]);
                commands.add(["-mount-ro", name, "/"]);
                commands.add(["-ls", "/EFI"]);
                commands.add(["-is-file", "/EFI/Microsoft/Boot/bootmgfw.efi"]);
                commands.add(["-is-file", "/EFI/BOOT/BOOTX64.EFI"]);
                commands.add(["-is-file", "/EFI/GRUB/grubx64.efi"]);
                commands.add(["-is-file", "/EFI/GRUB/grub.cfg"]);
                commands.add(["umount-all"]);
            }
            partitions.push((
                fat,
                json!({
                    "disk_id": disk.disk_id,
                    "partition_number": number,
                    "device": name,
                    "size_bytes": object["size_bytes"],
                    "filesystem_type": fs.and_then(|row| row.get("filesystem_type")),
                    "filesystem_uuid": fs.and_then(|row| row.get("uuid")),
                    "filesystem_label": fs.and_then(|row| row.get("label")),
                    "os_hint": hint,
                    "root_candidates": candidates,
                }),
            ));
        }
    }
    let mut args = vec!["--ro".into()];
    args.extend(images);
    args.push("--".into());
    args.extend(commands.args);
    let output = run_tool_until("guestfish", &args, deadline)?;
    if !output.status.success() {
        return Err(unreadable(format!(
            "guestfish inventory failed: {}",
            diagnostic(&output.stderr)
        )));
    }
    let mut fields = output.stdout.split(|byte| *byte == b'\x1e').skip(1);
    let mut rows = Vec::new();
    let mut partitions = partitions.into_iter().peekable();
    for disk in &mut disk_rows {
        let scheme = field(fields.next());
        let boundaries = part_boundaries(&field(fields.next()));
        disk["partition_scheme"] = json!(scheme);
        while partitions
            .peek()
            .is_some_and(|(_, p)| p["disk_id"] == disk["disk_id"])
        {
            let (fat, mut row) = partitions.next().unwrap();
            let guid = field(fields.next());
            let uuid = field(fields.next());
            row["partition_scheme"] = json!(scheme);
            row["start_bytes"] = Value::Null;
            row["end_bytes_inclusive"] = Value::Null;
            row["fat_variant"] = Value::Null;
            row["boot_references"] = Value::Null;
            row["gpt_type_guid"] = json!(guid.filter(|_| scheme.as_deref() == Some("gpt")));
            row["partition_uuid"] = json!(uuid.filter(|_| scheme.as_deref() == Some("gpt")));
            if let Some((start, end)) = row["partition_number"]
                .as_u64()
                .and_then(|n| boundaries.get(&n))
            {
                row["start_bytes"] = json!(start);
                row["end_bytes_inclusive"] = json!(end);
            }
            if fat {
                let blkid = field(fields.next());
                row["fat_variant"] = json!(
                    blkid
                        .as_deref()
                        .and_then(|text| text.lines().find_map(|line| line
                            .strip_prefix("VERSION: ")
                            .or_else(|| line.strip_prefix("VERSION="))))
                        .filter(|value| matches!(*value, "FAT12" | "FAT16" | "FAT32"))
                );
                let _mount = fields.next();
                row["efi_directories"] = json!(field(fields.next()).map(|value| {
                    value
                        .lines()
                        .take(64)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                }));
                row["boot_references"] = json!(
                    [
                        "/EFI/Microsoft/Boot/bootmgfw.efi",
                        "/EFI/BOOT/BOOTX64.EFI",
                        "/EFI/GRUB/grubx64.efi",
                        "/EFI/GRUB/grub.cfg",
                    ]
                    .into_iter()
                    .filter(|_| field(fields.next()).as_deref() == Some("true"))
                    .collect::<Vec<_>>()
                );
                let _unmount = fields.next();
            }
            row["role_hint"] = json!(partition_role_hint(&row));
            rows.push(row);
        }
    }
    if !output.stderr.is_empty() {
        limitations.push(diagnostic(&output.stderr));
    }
    Ok(DiskInventory {
        disks: disk_rows,
        partitions: rows,
        roots,
        limitations,
    })
}

struct FishCommands {
    args: Vec<String>,
}

impl Default for FishCommands {
    /// Default for Thot native test module behavior.
    ///
    /// # Parameters
    fn default() -> Self {
        Self {
            args: vec!["run".into()],
        }
    }
}

impl FishCommands {
    fn add<const N: usize>(&mut self, command: [&str; N]) {
        self.args.extend(
            [":", "echo", "\x1e", ":"]
                .into_iter()
                .chain(command)
                .map(str::to_owned),
        );
    }
}
/// Field for Thot native test module behavior.
///
/// # Parameters
/// - `bytes`: Value consumed by this function.
fn field(bytes: Option<&[u8]>) -> Option<String> {
    let text = std::str::from_utf8(bytes?).ok()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}
/// Diagnostic for Thot native test module behavior.
///
/// # Parameters
/// - `bytes`: Value consumed by this function.
fn diagnostic(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).chars().take(4000).collect()
}
/// Part boundaries for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value consumed by this function.
fn part_boundaries(text: &Option<String>) -> HashMap<u64, (u64, u64)> {
    let mut result = HashMap::new();
    let mut number = None;
    let mut start = None;
    for line in text.iter().flat_map(|text| text.lines()) {
        if let Some((key, value)) = line.trim().split_once(':') {
            let value = value.trim().parse::<u64>().ok();
            match key {
                "part_num" => {
                    number = value;
                    start = None;
                }
                "part_start" => start = value,
                "part_end" => {
                    if let (Some(n), Some(start), Some(end)) = (number, start, value) {
                        result.insert(n, (start, end));
                    }
                }
                _ => {}
            }
        }
    }
    result
}
/// Partition role hint for Thot native test module behavior.
///
/// # Parameters
/// - `row`: Value consumed by this function.
fn partition_role_hint(row: &Value) -> Option<&'static str> {
    if row["gpt_type_guid"]
        .as_str()
        .is_some_and(|guid| guid.eq_ignore_ascii_case(windows::RECOVERY_TYPE_GUID))
    {
        return Some("recovery");
    }
    if row["os_hint"] == "windows"
        && row["root_candidates"].as_array().is_some_and(|roots| {
            matches!(roots.as_slice(), [root] if root["windows_systemroot"].as_str().is_some_and(|path| !path.is_empty()))
        })
    {
        return Some("installed_system");
    }
    None
}
/// Parse roots for Thot native test module behavior.
///
/// # Parameters
/// - `xml`: Value consumed by this function.
fn parse_roots(xml: &[u8]) -> Result<Vec<Value>, ModuleError> {
    let malformed = || ModuleError::Infrastructure {
        message: "Invalid virt-inspector XML".into(),
    };
    let xml = std::str::from_utf8(xml).map_err(|_| malformed())?;
    let doc = roxmltree::Document::parse(xml).map_err(|_| malformed())?;
    Ok(doc.root_element().children().filter(|node| node.has_tag_name("operatingsystem")).map(|node| {
        let get = |tag| node.children().find(|n| n.has_tag_name(tag)).and_then(|n| n.text());
        let root = get("root");
        let device = root.map(|root| inspector_device(root).0);
        let hint = match (get("name"), get("distro")) {
            (Some("windows"), _) => Some("windows"),
            (Some("linux"), Some("archlinux" | "arch")) => Some("arch"),
            (Some("linux"), Some("alpine" | "alpinelinux")) => Some("alpine"),
            _ => None,
        };
        json!({"root": root, "device": device, "os_type": get("name"), "distro": get("distro"), "os_hint": hint, "windows_systemroot": get("windows_systemroot")})
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ova_inventory_requires_exactly_one_source() {
        let ova = OvaParameters {
            ova: Some("fixture.ova".into()),
            imported_vm: None,
        };
        assert!(validate_source(&ova).unwrap());
        let imported = OvaParameters {
            ova: None,
            imported_vm: Some("lab".into()),
        };
        assert!(!validate_source(&imported).unwrap());
        let both = OvaParameters {
            ova: Some("fixture.ova".into()),
            imported_vm: Some("lab".into()),
        };
        assert!(validate_source(&both).is_err());
        assert!(
            validate_source(&OvaParameters {
                ova: None,
                imported_vm: None
            })
            .is_err()
        );
    }

    #[test]
    /// Keeps partition and filesystem identity separate for Thot native test module behavior.
    ///
    /// # Parameters
    fn keeps_partition_and_filesystem_identity_separate() {
        let objects = parse_filesystems_csv(
            "Name,Type,VFS,Label,Size,Parent,UUID\n/dev/sda1,filesystem,vfat,EFI,1048576,,E012-3456\n/dev/sda1,partition,,,,/dev/sda,\n",
        ).unwrap();
        assert_eq!(objects[0]["uuid"], "E012-3456");
        assert_eq!(objects[1]["uuid"], Value::Null);
        let bounds = part_boundaries(&Some(
            "[0] = {\n  part_num: 1\n  part_start: 1048576\n  part_end: 2097151\n}\n".into(),
        ));
        assert_eq!(bounds.get(&1), Some(&(1048576, 2097151)));
    }

    #[test]
    /// Windows routing hint requires root evidence and excludes recovery for Thot native test module behavior.
    ///
    /// # Parameters
    fn windows_routing_hint_requires_root_evidence_and_excludes_recovery() {
        let mut row = json!({"os_hint": "windows", "filesystem_type": "ntfs"});
        assert_eq!(partition_role_hint(&row), None);
        row["root_candidates"] = json!([{"windows_systemroot": "/Windows"}]);
        assert_eq!(partition_role_hint(&row), Some("installed_system"));
        row["gpt_type_guid"] = json!(windows::RECOVERY_TYPE_GUID.to_uppercase());
        assert_eq!(partition_role_hint(&row), Some("recovery"));
    }

    #[test]
    /// Preserves every inspector root and btrfs device mapping for Thot native test module behavior.
    ///
    /// # Parameters
    fn preserves_every_inspector_root_and_btrfs_device_mapping() {
        let roots = parse_roots(br"<operatingsystems>
            <operatingsystem><root>btrfsvol:/dev/sda2//@</root><name>linux</name><distro>archlinux</distro></operatingsystem>
            <operatingsystem><root>/dev/sda3</root><name>windows</name></operatingsystem>
            <operatingsystem><root>/dev/sdb1</root><name>linux</name><distro>alpinelinux</distro></operatingsystem>
            </operatingsystems>").unwrap();
        assert_eq!(roots.len(), 3);
        assert_eq!(roots[0]["device"], "/dev/sda2");
        assert_eq!(roots[0]["root"], "btrfsvol:/dev/sda2//@");
        assert_eq!(roots[0]["os_hint"], "arch");
        assert_eq!(roots[1]["os_hint"], "windows");
        assert_eq!(roots[2]["os_hint"], "alpine");
    }
}
