//! Bounded Tiny Core initramfs discovery and offline metadata extraction.

use super::*;
use std::collections::HashSet;
use std::io::Read;

const MAX_COMPRESSED: u64 = 64 * 1024 * 1024;
const MAX_EXPANDED: u64 = 256 * 1024 * 1024;
const MAX_CPIO_ENTRIES: usize = 32_768;
const MAX_METADATA_FILE: usize = 2 * 1024 * 1024;
const METADATA_FILES: &[&str] = &[
    "etc/passwd",
    "etc/group",
    "etc/issue",
    "etc/tc-release",
    "etc/os-release",
    "etc/version",
    "etc/tce-version",
];

pub(super) fn inspect(disk: &Disk, objects: &[Value]) -> Result<Observation, ModuleError> {
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut candidates = Vec::new();
    for filesystem in objects.iter().filter(|item| item["type"] == "filesystem") {
        let Some(device) = filesystem["name"].as_str() else {
            continue;
        };
        let args = ["-lR".into(), "--csv".into()]
            .into_iter()
            .chain(image_args(disk))
            .chain(["-m".into(), format!("{device}:/"), "/".into()])
            .collect::<Vec<_>>();
        let output = run_tool_until("virt-ls", &args, deadline)?;
        if !output.status.success() {
            continue;
        }
        let rows = parse_csv(&String::from_utf8_lossy(&output.stdout))
            .map_err(|message| ModuleError::Infrastructure { message })?;
        for row in rows {
            if row.len() < 4 || row[0] != "-" || !is_candidate_initrd(&row[3]) {
                continue;
            }
            if let Ok(size) = row[2].parse::<u64>() {
                candidates.push((device.to_owned(), row[3].clone(), size));
            }
        }
    }
    if candidates.is_empty() {
        return Ok(finding(
            "no Tiny Core boot initramfs was found on the disk filesystems",
        ));
    }
    if candidates.len() != 1 {
        return Ok(finding(format!(
            "multiple possible Tiny Core initramfs files were found ({}); active boot image is ambiguous",
            candidates.len()
        )));
    }
    let (device, guest_path, compressed_size) = candidates.remove(0);
    if compressed_size > MAX_COMPRESSED {
        return Ok(finding(
            "Tiny Core initramfs exceeds the 67108864 byte inspection limit",
        ));
    }
    let mut local =
        tempfile::NamedTempFile::new().map_err(|error| ModuleError::Infrastructure {
            message: format!("create private initramfs scratch file: {error}"),
        })?;
    let args = ["--ro".into()]
        .into_iter()
        .chain(image_args(disk))
        .chain([
            "-m".into(),
            format!("{device}:/"),
            "--".into(),
            "download".into(),
            guest_path.clone(),
            local.path().display().to_string(),
        ])
        .collect::<Vec<_>>();
    let downloaded = run_tool_until("guestfish", &args, deadline)?;
    if !downloaded.status.success() {
        return Ok(Observation {
            exit_code: downloaded.status.code().unwrap_or(1),
            stdout: String::new(),
            stderr: String::from_utf8_lossy(&downloaded.stderr).into_owned(),
        });
    }
    let metadata = local
        .as_file()
        .metadata()
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("inspect downloaded initramfs: {error}"),
        })?;
    if metadata.len() > MAX_COMPRESSED {
        return Ok(finding(
            "downloaded Tiny Core initramfs exceeds the 67108864 byte inspection limit",
        ));
    }
    let mut compressed = Vec::with_capacity(metadata.len() as usize);
    local
        .as_file_mut()
        .read_to_end(&mut compressed)
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("read downloaded Tiny Core initramfs: {error}"),
        })?;
    let Some(info) = inspect_bytes(&compressed, &guest_path)? else {
        return Ok(finding(
            "candidate initramfs did not contain Tiny Core Linux markers",
        ));
    };
    let filesystem = objects
        .iter()
        .find(|item| item["type"] == "filesystem" && item["name"] == device);
    Ok(success(json!({
        "distribution": "Tiny Core Linux", "version": info.version, "architecture": info.architecture,
        "disk_path": disk.path, "disk_name": disk.path.file_name().and_then(|name| name.to_str()).unwrap_or_default(),
        "disk_format": disk.format,
        "boot_image": {"partition": device, "path": guest_path, "compressed_size_bytes": compressed_size, "uncompressed_cpio_size_bytes": info.expanded_size},
        "boot_storage_partition": {"device": device, "filesystem_type": filesystem.map(|item| item["filesystem_type"].clone()), "label": filesystem.map(|item| item["label"].clone()), "uuid": filesystem.map(|item| item["uuid"].clone()), "filesystem_size_bytes": filesystem.map(|item| item["size_bytes"].clone())},
        "users": info.users, "groups": info.groups,
        "inspection_notes": {"scope": "base Tiny Core initramfs; boot-time overlays and persistent backup data are not merged"}
    })))
}

#[derive(Debug, PartialEq)]
struct TinyCoreInfo {
    expanded_size: usize,
    version: Option<String>,
    architecture: Option<String>,
    users: Vec<Value>,
    groups: Vec<Value>,
}

fn is_candidate_initrd(path: &str) -> bool {
    let path = Path::new(path);
    if !path.is_absolute()
        || !path.components().all(|c| {
            matches!(
                c,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        })
    {
        return false;
    }
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(".gz") else {
        return false;
    };
    stem == "rootfs"
        || ["core", "tinycore", "microcore"]
            .iter()
            .any(|prefix| stem.starts_with(prefix))
}

fn inspect_bytes(compressed: &[u8], image_name: &str) -> Result<Option<TinyCoreInfo>, ModuleError> {
    if compressed.len() as u64 > MAX_COMPRESSED {
        return Err(cpio_error(
            "compressed Tiny Core initramfs exceeds inspection limit",
        ));
    }
    let mut expanded = Vec::new();
    flate2::read::GzDecoder::new(compressed)
        .take(MAX_EXPANDED + 1)
        .read_to_end(&mut expanded)
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("Tiny Core initramfs is not a valid gzip stream: {error}"),
        })?;
    if expanded.len() as u64 > MAX_EXPANDED {
        return Err(cpio_error(
            "decompressed Tiny Core initramfs exceeds the 268435456 byte limit",
        ));
    }
    let cpio = parse_newc(&expanded)?;
    let files = cpio.files;
    let paths = cpio.paths;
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
        .any(|x| text.contains(x))
    {
        Some("x86_64")
    } else if text.contains("aarch64") || text.contains("arm64") {
        Some("aarch64")
    } else if text.contains("armv7") || text.contains("armhf") {
        Some("armv7")
    } else if text.contains("i686") || text.contains("x86") {
        Some("x86")
    } else {
        None
    };
    let version = ["etc/tc-release", "etc/version", "etc/tce-version"]
        .iter()
        .find_map(|name| {
            files
                .get(*name)
                .map(|v| String::from_utf8_lossy(v).trim().to_owned())
                .filter(|v| !v.is_empty())
        })
        .or_else(|| version_from_text(&text))
        .or_else(|| version_from_filename(image_name));
    Ok(Some(TinyCoreInfo {
        expanded_size: expanded.len(),
        version,
        architecture: architecture.map(str::to_owned),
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

fn version_from_text(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let start = lower.find("tinycore").or_else(|| lower.find("tiny core"))?;
    let start = text[start..]
        .find(|ch: char| ch.is_ascii_digit())
        .map(|n| start + n)?;
    let version = text[start..]
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
        .collect::<String>();
    (!version.is_empty()).then_some(version)
}

fn version_from_filename(name: &str) -> Option<String> {
    let name = Path::new(name).file_name()?.to_str()?.to_ascii_lowercase();
    let stem = name.strip_suffix(".gz")?;
    let suffix = stem
        .strip_prefix("tinycore")
        .or_else(|| stem.strip_prefix("microcore"))
        .or_else(|| stem.strip_prefix("core"))?
        .trim_start_matches(['-', '_']);
    let version = suffix
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '.')
        .collect::<String>();
    (!version.is_empty()).then_some(version)
}

struct ParsedCpio {
    files: HashMap<String, Vec<u8>>,
    paths: HashSet<String>,
}

fn parse_newc(bytes: &[u8]) -> Result<ParsedCpio, ModuleError> {
    let mut offset = 0usize;
    let mut files = HashMap::new();
    let mut paths = HashSet::new();
    let mut count = 0usize;
    loop {
        let header_end = offset
            .checked_add(110)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| cpio_error("truncated CPIO header"))?;
        if &bytes[offset..offset + 6] != b"070701" && &bytes[offset..offset + 6] != b"070702" {
            return Err(cpio_error(
                "Tiny Core initramfs is not a supported newc CPIO archive",
            ));
        }
        let field = |index: usize| -> Result<u32, ModuleError> {
            let start = offset + 6 + index * 8;
            let text = std::str::from_utf8(&bytes[start..start + 8])
                .map_err(|_| cpio_error("invalid CPIO header"))?;
            u32::from_str_radix(text, 16).map_err(|_| cpio_error("invalid CPIO header"))
        };
        let mode = field(1)?;
        let size = usize::try_from(field(6)?).map_err(|_| cpio_error("invalid CPIO file size"))?;
        let namesize =
            usize::try_from(field(11)?).map_err(|_| cpio_error("invalid CPIO filename size"))?;
        let name_end = header_end
            .checked_add(namesize)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| cpio_error("truncated CPIO filename"))?;
        if namesize == 0 || bytes[name_end - 1] != 0 {
            return Err(cpio_error("invalid CPIO filename"));
        }
        let raw = std::str::from_utf8(&bytes[offset + 110..name_end - 1])
            .map_err(|_| cpio_error("CPIO filename is not UTF-8"))?;
        let name = raw
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_owned();
        let data_start = name_end
            .checked_add(3)
            .map(|v| v & !3)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| cpio_error("truncated CPIO filename padding"))?;
        let data_end = data_start
            .checked_add(size)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| cpio_error("truncated CPIO file"))?;
        if name == "TRAILER!!!" {
            if count == 0 {
                return Err(cpio_error("CPIO archive has no entries"));
            }
            return Ok(ParsedCpio { files, paths });
        }
        count += 1;
        if count > MAX_CPIO_ENTRIES {
            return Err(cpio_error("CPIO archive exceeds entry limit"));
        }
        if name.is_empty() || name.split('/').any(|part| part == "..") {
            return Err(cpio_error("CPIO contains an unsafe path"));
        }
        paths.insert(name.clone());
        if mode & 0o170000 == 0o100000
            && METADATA_FILES.contains(&name.as_str())
            && size <= MAX_METADATA_FILE
        {
            files.insert(name, bytes[data_start..data_end].to_vec());
        }
        offset = data_end
            .checked_add(3)
            .map(|v| v & !3)
            .ok_or_else(|| cpio_error("invalid CPIO alignment"))?;
    }
}

fn cpio_error(message: &str) -> ModuleError {
    ModuleError::Infrastructure {
        message: message.into(),
    }
}

fn finding(message: impl Into<String>) -> Observation {
    Observation {
        exit_code: 1,
        stdout: String::new(),
        stderr: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    fn entry(name: &str, mode: u32, body: &[u8]) -> Vec<u8> {
        let fields = [
            0,
            mode,
            0,
            1,
            0,
            0,
            body.len() as u32,
            0,
            0,
            0,
            0,
            name.len() as u32 + 1,
            0,
        ];
        let mut bytes = b"070701".to_vec();
        for field in fields {
            bytes.extend_from_slice(format!("{field:08x}").as_bytes());
        }
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(0);
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        bytes.extend_from_slice(body);
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        bytes
    }

    fn sample() -> Vec<u8> {
        let mut bytes = entry("etc/init.d/tc-config", 0o100755, b"");
        bytes.extend(entry("usr/bin/tce-load", 0o100755, b""));
        bytes.extend(entry("etc/tc-release", 0o100644, b"TinyCore 15.0\n"));
        bytes.extend(entry("etc/issue", 0o100644, b"TinyCore Pure64 x86_64\n"));
        bytes.extend(entry(
            "etc/passwd",
            0o100644,
            b"root:x:0:0:root:/root:/bin/sh\n",
        ));
        bytes.extend(entry("etc/group", 0o100644, b"staff:x:50:root,user\n"));
        bytes.extend(entry("TRAILER!!!", 0, b""));
        bytes
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn extracts_tinycore_release_architecture_accounts() {
        let info = inspect_bytes(&gzip(&sample()), "/boot/core.gz")
            .unwrap()
            .unwrap();
        assert_eq!(info.version.as_deref(), Some("TinyCore 15.0"));
        assert_eq!(info.architecture.as_deref(), Some("x86_64"));
        assert_eq!(info.users[0]["username"], "root");
        assert_eq!(info.groups[0]["members"], json!(["root", "user"]));
        assert!(info.expanded_size > 0);
    }

    #[test]
    fn ignores_other_images_and_rejects_malformed_input() {
        let mut archive = entry("etc/passwd", 0o100644, b"root:x:0:0::/:/bin/sh");
        archive.extend(entry("TRAILER!!!", 0, b""));
        assert!(
            inspect_bytes(&gzip(&archive), "rootfs.gz")
                .unwrap()
                .is_none()
        );
        assert!(inspect_bytes(b"not gzip", "rootfs.gz").is_err());
    }

    #[test]
    fn validates_candidate_path_and_filename_version() {
        assert!(is_candidate_initrd("/boot/core.gz"));
        assert!(!is_candidate_initrd("/boot/../core.gz"));
        assert!(!is_candidate_initrd("/tmp/core.gz/child"));
        assert_eq!(
            version_from_filename("/boot/TinyCore-15.0.gz").as_deref(),
            Some("15.0")
        );
    }
}
