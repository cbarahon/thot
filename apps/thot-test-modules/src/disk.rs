mod inventory;
mod ova;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use thot_core::native_test::{ModuleError, Observation, TestRequest};
use thot_test_sdk::{TestContext, parameters, serve};

const FORMATS: &[(&str, &str)] = &[
    ("vdi", "vdi"),
    ("vmdk", "vmdk"),
    ("qcow2", "qcow2"),
    ("vhd", "vpc"),
    ("vhdx", "vhdx"),
    ("img", "raw"),
    ("raw", "raw"),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskParameters {
    disk_path: PathBuf,
    #[serde(default)]
    disk_name: Option<String>,
}

fn main() -> std::process::ExitCode {
    serve(run)
}

fn run(request: &TestRequest, _: &mut TestContext) -> Result<Observation, ModuleError> {
    let operation = &request.operation;
    if operation == "ova/inspect_disks" {
        return inventory::inspect_ova(request);
    }
    let parameters: DiskParameters = parameters(request)?;
    let disk = resolve_disk(parameters)?;
    let objects = match storage_inventory(&disk, Instant::now() + Duration::from_secs(120))? {
        Ok(objects) => objects,
        Err(observation) => return Ok(observation),
    };
    match operation.as_str() {
        "libguestfs/disk_info" => disk_info(&disk, objects),
        "libguestfs/linux_rootfs_info" => rootfs_info(&disk, objects),
        "libguestfs/linux_tinycore_info" => tinycore_info(&disk, objects),
        _ => Err(ModuleError::InvalidRequest {
            message: format!("unsupported disk operation {operation:?}"),
        }),
    }
}

struct Disk {
    path: PathBuf,
    format: &'static str,
}

fn resolve_disk(parameters: DiskParameters) -> Result<Disk, ModuleError> {
    let path = parameters.disk_path;
    let Some(root) = [Path::new("/work"), Path::new("/run/thot/inputs")]
        .into_iter()
        .find(|root| path.starts_with(root))
    else {
        return invalid(
            "disk_path must resolve to a guest-local file in a staged guest input directory",
        );
    };
    if parameters.disk_name.as_ref().is_some_and(|name| {
        Path::new(name).components().count() != 1
            || Path::new(name).file_name().and_then(|v| v.to_str()) != Some(name)
    }) {
        return invalid("disk_name must be a file name without directory components");
    }
    if parameters
        .disk_name
        .as_deref()
        .is_some_and(|name| path.file_name().and_then(|v| v.to_str()) != Some(name))
    {
        return invalid("disk_name does not match disk_path");
    }
    let metadata = fs::symlink_metadata(&path).map_err(|error| ModuleError::Infrastructure {
        message: format!(
            "guest-local disk {} is unavailable: {error}",
            path.display()
        ),
    })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return invalid("disk_path must be a regular, non-symlink guest-local file");
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| ModuleError::Infrastructure {
            message: format!(
                "cannot resolve guest-local disk {}: {error}",
                path.display()
            ),
        })?;
    if !canonical.starts_with(root) {
        return invalid("disk_path resolves outside its guest input directory");
    }
    let extension = canonical
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let format = FORMATS
        .iter()
        .find(|(suffix, _)| *suffix == extension)
        .map(|(_, format)| *format)
        .ok_or_else(|| ModuleError::InvalidRequest {
            message: format!("unsupported guest disk image extension {extension:?}"),
        })?;
    Ok(Disk {
        path: canonical,
        format,
    })
}

fn image_args(disk: &Disk) -> [String; 3] {
    [
        format!("--format={}", disk.format),
        "-a".into(),
        disk.path.display().to_string(),
    ]
}

fn storage_inventory(
    disk: &Disk,
    deadline: Instant,
) -> Result<Result<Vec<Value>, Observation>, ModuleError> {
    storage_objects(image_args(disk).into_iter(), deadline)
}

fn storage_objects(
    images: impl Iterator<Item = String>,
    deadline: Instant,
) -> Result<Result<Vec<Value>, Observation>, ModuleError> {
    let args = ["--all", "--long", "--uuid", "--csv"]
        .map(str::to_owned)
        .into_iter()
        .chain(images)
        .collect::<Vec<_>>();
    let output = run_tool_until("virt-filesystems", &args, deadline)?;
    if !output.status.success() {
        return Ok(Err(Observation {
            exit_code: output.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }));
    }
    parse_filesystems_csv(&String::from_utf8_lossy(&output.stdout))
        .map(Ok)
        .map_err(|message| ModuleError::Infrastructure { message })
}

fn disk_info(disk: &Disk, objects: Vec<Value>) -> Result<Observation, ModuleError> {
    let usage = run_tool(
        "virt-df",
        &["--csv".into()]
            .into_iter()
            .chain(image_args(disk))
            .collect::<Vec<_>>(),
    )
    .ok()
    .filter(|output| output.status.success())
    .and_then(|output| parse_usage_csv(&String::from_utf8_lossy(&output.stdout)).ok());
    let observation = json!({
        "disk_path": disk.path,
        "disk_name": disk.path.file_name().and_then(|name| name.to_str()).unwrap_or_default(),
        "disk_format": disk.format,
        "image_file_size_bytes": fs::metadata(&disk.path).ok().map(|metadata| metadata.len()),
        "disks": objects.iter().filter(|item| item["type"] == "device").collect::<Vec<_>>(),
        "partitions": objects.iter().filter(|item| item["type"] == "partition").collect::<Vec<_>>(),
        "filesystems": objects.iter().filter(|item| item["type"] == "filesystem").collect::<Vec<_>>(),
        "storage_objects": objects,
        "filesystem_usage": usage,
    });
    Ok(success(observation))
}

fn rootfs_info(disk: &Disk, objects: Vec<Value>) -> Result<Observation, ModuleError> {
    let args = ["--no-applications".into(), "--no-icon".into()]
        .into_iter()
        .chain(image_args(disk))
        .collect::<Vec<_>>();
    let output = run_tool("virt-inspector", &args)?;
    if !output.status.success() {
        return Ok(Observation {
            exit_code: output.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let xml = String::from_utf8_lossy(&output.stdout);
    let doc = roxmltree::Document::parse(&xml).map_err(|error| ModuleError::Infrastructure {
        message: format!("cannot parse virt-inspector XML: {error}"),
    })?;
    let os = doc.descendants().find(|node| {
        node.has_tag_name("operatingsystem")
            && node
                .children()
                .any(|child| child.has_tag_name("name") && child.text() == Some("linux"))
    });
    let Some(os) = os else {
        return Ok(Observation {
            exit_code: 1,
            stdout: String::new(),
            stderr: "libguestfs did not identify a Linux root filesystem".into(),
        });
    };
    let root_device = os
        .children()
        .find(|node| node.has_tag_name("root"))
        .and_then(|node| node.text())
        .or_else(|| {
            os.descendants()
                .find(|node| node.has_tag_name("mountpoint") && node.text() == Some("/"))
                .and_then(|node| node.attribute("dev"))
        })
        .ok_or_else(|| ModuleError::Infrastructure {
            message: "virt-inspector Linux result has no root device".into(),
        })?;
    let root = objects.iter().find(|item| item["name"] == root_device);
    let os_fields = [
        "name",
        "distro",
        "product_name",
        "arch",
        "major_version",
        "minor_version",
    ]
    .into_iter()
    .filter_map(|key| {
        os.children()
            .find(|node| node.has_tag_name(key))
            .and_then(|node| node.text())
            .map(|value| {
                (
                    if key == "name" { "type" } else { key }.to_owned(),
                    json!(value),
                )
            })
    })
    .collect::<Map<_, _>>();
    let users = guest_accounts(disk, "/etc/passwd", false);
    let groups = guest_accounts(disk, "/etc/group", true);
    let observation = json!({
        "disk_path": disk.path, "disk_name": disk.path.file_name().and_then(|name| name.to_str()).unwrap_or_default(), "disk_format": disk.format,
        "operating_system": os_fields,
        "linux_root_filesystem": {"device": root_device, "filesystem_type": root.map(|item| item["filesystem_type"].clone()), "label": root.map(|item| item["label"].clone()), "uuid": root.map(|item| item["uuid"].clone()), "filesystem_size_bytes": root.map(|item| item["size_bytes"].clone()), "partition_type": root.map(|item| item["mbr_type"].clone()), "parent": root.map(|item| item["parent"].clone())},
        "users": users, "groups": groups, "inspection_notes": {}
    });
    Ok(success(observation))
}

fn guest_accounts(disk: &Disk, guest_path: &str, groups: bool) -> Vec<Value> {
    let args = image_args(disk)
        .into_iter()
        .chain([guest_path.into()])
        .collect::<Vec<_>>();
    run_tool("virt-cat", &args)
        .ok()
        .filter(|output| output.status.success())
        .map(|output| parse_accounts(&String::from_utf8_lossy(&output.stdout), groups))
        .unwrap_or_default()
}

fn tinycore_info(disk: &Disk, objects: Vec<Value>) -> Result<Observation, ModuleError> {
    let mut found = Vec::new();
    for filesystem in objects.iter().filter(|item| item["type"] == "filesystem") {
        let Some(device) = filesystem["name"].as_str() else {
            continue;
        };
        let args = ["-lR".into(), "--csv".into()]
            .into_iter()
            .chain(image_args(disk))
            .chain(["-m".into(), format!("{device}:/"), "/".into()])
            .collect::<Vec<_>>();
        let output = run_tool("virt-ls", &args)?;
        if !output.status.success() {
            continue;
        }
        for row in parse_csv(&String::from_utf8_lossy(&output.stdout))
            .map_err(|message| ModuleError::Infrastructure { message })?
        {
            if row.len() < 4 || row[0] != "-" || !tinycore_initrd(&row[3]) {
                continue;
            }
            if let Ok(size) = row[2].parse::<u64>() {
                found.push((device.to_owned(), row[3].clone(), size));
            }
        }
    }
    if found.is_empty() {
        return Ok(Observation {
            exit_code: 1,
            stdout: String::new(),
            stderr: "no Tiny Core boot initramfs was found on the disk filesystems".into(),
        });
    }
    if found.len() != 1 {
        return Ok(Observation {
            exit_code: 1,
            stdout: String::new(),
            stderr: format!(
                "multiple possible Tiny Core initramfs files were found ({}); active boot image is ambiguous",
                found.len()
            ),
        });
    }
    let (device, guest_path, compressed_size) = found.remove(0);
    if compressed_size > 64 * 1024 * 1024 {
        return Ok(Observation {
            exit_code: 1,
            stdout: String::new(),
            stderr: "Tiny Core initramfs exceeds the 67108864 byte inspection limit".into(),
        });
    }
    let local_path = PathBuf::from(format!(
        "/tmp/thot-tinycore-{}-{}.gz",
        std::process::id(),
        std::thread::current().name().unwrap_or("worker")
    ));
    let args = ["--ro".into()]
        .into_iter()
        .chain(image_args(disk))
        .chain([
            "-m".into(),
            format!("{device}:/"),
            "--".into(),
            "download".into(),
            guest_path.clone(),
            local_path.display().to_string(),
        ])
        .collect::<Vec<_>>();
    let downloaded = run_tool("guestfish", &args)?;
    if !downloaded.status.success() {
        return Ok(Observation {
            exit_code: downloaded.status.code().unwrap_or(1),
            stdout: String::new(),
            stderr: String::from_utf8_lossy(&downloaded.stderr).into_owned(),
        });
    }
    let result = inspect_tinycore(&local_path, &guest_path);
    let _ = fs::remove_file(local_path);
    let Some(info) = result? else {
        return Ok(Observation {
            exit_code: 1,
            stdout: String::new(),
            stderr: "candidate initramfs did not contain Tiny Core Linux markers".into(),
        });
    };
    let filesystem = objects
        .iter()
        .find(|item| item["type"] == "filesystem" && item["name"] == device);
    let observation = json!({
        "distribution": "Tiny Core Linux", "version": info.version, "architecture": info.architecture,
        "disk_path": disk.path, "disk_name": disk.path.file_name().and_then(|name| name.to_str()).unwrap_or_default(), "disk_format": disk.format,
        "boot_image": {"partition": device, "path": guest_path, "compressed_size_bytes": compressed_size, "uncompressed_cpio_size_bytes": info.expanded_size},
        "boot_storage_partition": {"device": device, "filesystem_type": filesystem.map(|item| item["filesystem_type"].clone()), "label": filesystem.map(|item| item["label"].clone()), "uuid": filesystem.map(|item| item["uuid"].clone()), "filesystem_size_bytes": filesystem.map(|item| item["size_bytes"].clone())},
        "users": info.users, "groups": info.groups,
        "inspection_notes": {"scope": "base Tiny Core initramfs; boot-time overlays and persistent backup data are not merged"}
    });
    Ok(success(observation))
}

fn tinycore_initrd(path: &str) -> bool {
    let guest_path = Path::new(path);
    if !guest_path.is_absolute()
        || !guest_path.components().all(|component| {
            matches!(
                component,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
    {
        return false;
    }
    let Some(name) = guest_path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    let Some(stem) = name.strip_suffix(".gz") else {
        return false;
    };
    stem == "rootfs"
        || ["core", "tinycore", "microcore"]
            .iter()
            .any(|prefix| stem.starts_with(prefix))
}

struct TinyCoreInfo {
    expanded_size: usize,
    version: Option<String>,
    architecture: Option<String>,
    users: Vec<Value>,
    groups: Vec<Value>,
}

fn inspect_tinycore(path: &Path, image_name: &str) -> Result<Option<TinyCoreInfo>, ModuleError> {
    let compressed = fs::read(path).map_err(|error| ModuleError::Infrastructure {
        message: format!("cannot read guestfish initramfs output: {error}"),
    })?;
    let mut expanded = Vec::new();
    flate2::read::GzDecoder::new(compressed.as_slice())
        .take(256 * 1024 * 1024 + 1)
        .read_to_end(&mut expanded)
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("Tiny Core initramfs is not a valid gzip stream: {error}"),
        })?;
    if expanded.len() > 256 * 1024 * 1024 {
        return Err(ModuleError::Infrastructure {
            message: "decompressed Tiny Core initramfs exceeds the 268435456 byte limit".into(),
        });
    }
    let (files, paths) = parse_newc(&expanded)?;
    let issue = files
        .get("etc/issue")
        .map(|v| String::from_utf8_lossy(v).to_ascii_lowercase())
        .unwrap_or_default();
    let release = ["etc/tc-release", "etc/os-release", "etc/version"]
        .iter()
        .filter_map(|name| files.get(*name))
        .map(|v| String::from_utf8_lossy(v).to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join("\n");
    let tinycore = paths.contains("etc/init.d/tc-config")
        && (paths.contains("usr/bin/tce-load")
            || paths.contains("usr/local/bin/tce-load")
            || issue.contains("tiny core")
            || issue.contains("tinycore")
            || release.contains("tinycore")
            || release.contains("tiny core"));
    if !tinycore {
        return Ok(None);
    }
    let text = format!("{issue}\n{release}");
    let architecture = if ["pure64", "x86_64", "amd64"]
        .iter()
        .any(|part| text.contains(part))
    {
        Some("x86_64".to_owned())
    } else if text.contains("aarch64") || text.contains("arm64") {
        Some("aarch64".to_owned())
    } else if text.contains("armv7") || text.contains("armhf") {
        Some("armv7".to_owned())
    } else if text.contains("i686") || text.contains("x86") {
        Some("x86".to_owned())
    } else {
        None
    };
    let version = ["etc/tc-release", "etc/version", "etc/tce-version"]
        .iter()
        .find_map(|name| {
            files
                .get(*name)
                .map(|value| String::from_utf8_lossy(value).trim().to_owned())
                .filter(|value| !value.is_empty())
        })
        .or_else(|| {
            let regex = regex::Regex::new(
                r"(?i)(?:tiny\s*core|tinycore)[^0-9]{0,24}([0-9]+(?:\.[0-9]+){0,3})",
            )
            .ok()?;
            regex
                .captures(&text)
                .and_then(|c| c.get(1))
                .map(|v| v.as_str().to_owned())
        })
        .or_else(|| {
            let name = Path::new(image_name).file_name()?.to_str()?;
            let regex = regex::Regex::new(
                r"(?i)^(?:tinycore|microcore|core)[-_]?([0-9]+(?:\.[0-9]+){0,3})\.gz$",
            )
            .ok()?;
            regex
                .captures(name)
                .and_then(|c| c.get(1))
                .map(|v| v.as_str().to_owned())
        });
    Ok(Some(TinyCoreInfo {
        expanded_size: expanded.len(),
        version,
        architecture,
        users: files
            .get("etc/passwd")
            .map(|v| parse_accounts(&String::from_utf8_lossy(v), false))
            .unwrap_or_default(),
        groups: files
            .get("etc/group")
            .map(|v| parse_accounts(&String::from_utf8_lossy(v), true))
            .unwrap_or_default(),
    }))
}

fn parse_newc(bytes: &[u8]) -> Result<(HashMap<String, Vec<u8>>, HashSet<String>), ModuleError> {
    let mut offset = 0usize;
    let mut files = HashMap::new();
    let mut paths = HashSet::new();
    let mut count = 0usize;
    while offset < bytes.len() {
        let end = offset
            .checked_add(110)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| ModuleError::Infrastructure {
                message: "truncated CPIO header".into(),
            })?;
        if &bytes[offset..offset + 6] != b"070701" && &bytes[offset..offset + 6] != b"070702" {
            return Err(ModuleError::Infrastructure {
                message: "Tiny Core initramfs is not a supported newc CPIO archive".into(),
            });
        }
        let field = |i: usize| -> Result<u32, ModuleError> {
            let start = offset + 6 + i * 8;
            let text = std::str::from_utf8(&bytes[start..start + 8]).map_err(|_| {
                ModuleError::Infrastructure {
                    message: "invalid CPIO header".into(),
                }
            })?;
            u32::from_str_radix(text, 16).map_err(|_| ModuleError::Infrastructure {
                message: "invalid CPIO header".into(),
            })
        };
        let mode = field(1)?;
        let size = field(6)? as usize;
        let namesize = field(11)? as usize;
        let name_end = end
            .checked_add(namesize)
            .filter(|v| *v <= bytes.len())
            .ok_or_else(|| ModuleError::Infrastructure {
                message: "truncated CPIO filename".into(),
            })?;
        if namesize == 0 || bytes[name_end - 1] != 0 {
            return Err(ModuleError::Infrastructure {
                message: "invalid CPIO filename".into(),
            });
        }
        let name = std::str::from_utf8(&bytes[end..name_end - 1])
            .map_err(|_| ModuleError::Infrastructure {
                message: "CPIO filename is not UTF-8".into(),
            })?
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_owned();
        let data_start = (name_end + 3) & !3;
        let data_end = data_start
            .checked_add(size)
            .filter(|v| *v <= bytes.len())
            .ok_or_else(|| ModuleError::Infrastructure {
                message: "truncated CPIO file".into(),
            })?;
        if name == "TRAILER!!!" {
            break;
        }
        count += 1;
        paths.insert(name.clone());
        if mode & 0o170000 == 0o100000
            && [
                "etc/passwd",
                "etc/group",
                "etc/issue",
                "etc/tc-release",
                "etc/os-release",
                "etc/version",
                "etc/tce-version",
            ]
            .contains(&name.as_str())
            && size <= 2 * 1024 * 1024
        {
            files.insert(name, bytes[data_start..data_end].to_vec());
        }
        offset = (data_end + 3) & !3;
    }
    if count == 0 {
        return Err(ModuleError::Infrastructure {
            message: "CPIO archive has no entries".into(),
        });
    }
    Ok((files, paths))
}

fn parse_accounts(text: &str, groups: bool) -> Vec<Value> {
    text.lines().filter_map(|line| { let f=line.split(':').collect::<Vec<_>>(); if groups && f.len()>=4 { Some(json!({"group":f[0],"gid":f[2].parse::<u32>().ok(),"members":f[3].split(',').filter(|v| !v.is_empty()).collect::<Vec<_>>() })) } else if !groups && f.len()>=7 { Some(json!({"username":f[0],"uid":f[2].parse::<u32>().ok(),"gid":f[3].parse::<u32>().ok(),"home":f[5],"shell":f[6]})) } else { None } }).collect()
}

fn run_tool(tool: &str, args: &[String]) -> Result<std::process::Output, ModuleError> {
    run_tool_until(tool, args, Instant::now() + Duration::from_secs(120))
}

fn run_tool_until(
    tool: &str,
    args: &[String],
    deadline: Instant,
) -> Result<std::process::Output, ModuleError> {
    let infrastructure = |message| ModuleError::Infrastructure { message };
    let seconds = deadline.saturating_duration_since(Instant::now()).as_secs();
    if seconds == 0 {
        return Err(infrastructure(format!(
            "{tool}: inspection deadline exhausted"
        )));
    }
    let output = ova::bounded_output(
        tool,
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
        seconds as u32,
    )
    .map_err(|error| infrastructure(format!("cannot run {tool}: {error}")))?;
    if output.status.code().is_none_or(|code| code >= 124) {
        return Err(infrastructure(format!(
            "{tool} exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(4000)
                .collect::<String>()
        )));
    }
    Ok(output)
}

fn parse_filesystems_csv(output: &str) -> Result<Vec<Value>, String> {
    let rows = parse_csv(output)?;
    let Some(headers) = rows.first() else {
        return Ok(Vec::new());
    };
    let index = |name: &str| {
        headers
            .iter()
            .position(|header| header.trim().eq_ignore_ascii_case(name))
    };
    let name_index = index("Name").ok_or("CSV output has no Name column")?;
    let type_index = index("Type").ok_or("CSV output has no Type column")?;
    Ok(rows
        .iter()
        .skip(1)
        .filter(|row| !row.iter().all(|field| field.trim().is_empty()))
        .map(|row| {
            let field = |key| {
                index(key)
                    .and_then(|i| row.get(i))
                    .map(String::as_str)
                    .filter(|value| !value.is_empty() && *value != "-")
            };
            let mut item = Map::new();
            item.insert(
                "name".into(),
                json!(row.get(name_index).cloned().unwrap_or_default()),
            );
            item.insert(
                "type".into(),
                json!(row.get(type_index).cloned().unwrap_or_default()),
            );
            for (key, column) in [
                ("filesystem_type", "VFS"),
                ("label", "Label"),
                ("parent", "Parent"),
                ("uuid", "UUID"),
                ("mbr_type", "MBR"),
            ] {
                item.insert(
                    key.into(),
                    field(column).map_or(Value::Null, |value| json!(value)),
                );
            }
            item.insert(
                "size_bytes".into(),
                field("Size")
                    .and_then(|value| value.parse::<u64>().ok())
                    .map_or(Value::Null, |value| json!(value)),
            );
            Value::Object(item)
        })
        .collect())
}

fn parse_usage_csv(output: &str) -> Result<Vec<Value>, String> {
    let rows = parse_csv(output)?;
    let Some(headers) = rows.first() else {
        return Ok(Vec::new());
    };
    let index = |name: &str| {
        headers
            .iter()
            .position(|header| header.trim().eq_ignore_ascii_case(name))
    };
    let device = index("Filesystem").ok_or("CSV output has no Filesystem column")?;
    Ok(rows
        .iter()
        .skip(1)
        .filter(|row| !row.iter().all(|field| field.trim().is_empty()))
        .map(|row| {
            let text = |index: Option<usize>| index.and_then(|i| row.get(i)).map(String::as_str);
            let number =
                |index| text(index).and_then(|value| value.replace(',', "").parse::<u64>().ok());
            let device = text(Some(device)).unwrap_or_default();
            let mut item = Map::new();
            item.insert(
                "device".into(),
                json!(device.rsplit_once(':').map_or(device, |(_, value)| value)),
            );
            for (key, column) in [
                ("total_kib", index("1K-blocks").or_else(|| index("Size"))),
                ("used_kib", index("Used")),
                ("available_kib", index("Available")),
            ] {
                if let Some(value) = number(column) {
                    item.insert(key.into(), json!(value));
                }
            }
            if let Some(value) = text(index("Use%"))
                .and_then(|value| value.trim_end_matches('%').parse::<f64>().ok())
            {
                item.insert("used_percent".into(), json!(value));
            }
            Value::Object(item)
        })
        .collect())
}

fn parse_csv(input: &str) -> Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = input.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field));
                if row.last().is_some_and(|value| value.ends_with('\r')) {
                    row.last_mut().unwrap().pop();
                }
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if quoted {
        return Err("unterminated quoted field".into());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

fn success(observation: Value) -> Observation {
    Observation {
        exit_code: 0,
        stdout: serde_yaml::to_string(&observation).unwrap_or_default(),
        stderr: String::new(),
    }
}

fn invalid<T>(message: impl Into<String>) -> Result<T, ModuleError> {
    Err(ModuleError::InvalidRequest {
        message: message.into(),
    })
}
