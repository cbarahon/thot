//! Purpose: Safely inspect and import staged OVA archives for Thot's native test operations.
//! Author: Carlos; creation date unknown; last edited by Codex on 2026-12-16.

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256, Sha512};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
};
use thot_core::guest_folders::GuestFolders;

const GIB: u64 = 1024 * 1024 * 1024;
const MAX_ARCHIVE: u64 = 25 * GIB;
const MAX_DISKS: u64 = 128 * GIB;
pub(crate) const SCRATCH_PARENT: &str = "/var/tmp";
const OVF: &str = "http://schemas.dmtf.org/ovf/envelope/1";
const RASD: &str =
    "http://schemas.dmtf.org/wbem/wscim/1/cim-schema/2/CIM_ResourceAllocationSettingData";
const VBOX: &str = "http://www.virtualbox.org/ovf/machine";

type Result<T> = std::result::Result<T, OvaError>;

/// Prefer the project-prepared disk-backed scratch area. `/var/tmp` may be a
/// small private tmpfs in the cloud-init namespace used to launch the guest
/// agent, even when the guest root disk has ample free space.
///
/// Without a virtual machine, everything stays in the folder of the student.
pub(crate) fn scratch_parent() -> PathBuf {
    let folders = GuestFolders::of_this_test();
    if folders != GuestFolders::default() {
        return folders.student();
    }
    let candidates = [
        Path::new("/var/lib/thot-ova-scratch"),
        Path::new("/opt/thot-ova-scratch"),
        Path::new(SCRATCH_PARENT),
    ];
    candidates
        .iter()
        .copied()
        .filter(|path| path.is_dir())
        .max_by_key(|path| available_bytes(path).unwrap_or(0))
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(SCRATCH_PARENT))
}
/// Libvirt storage root for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(crate) fn libvirt_storage_root() -> PathBuf {
    scratch_parent().join("thot-libvirt")
}
/// Available bytes for Thot native test module behavior.
///
/// # Parameters
/// - `path`: Value consumed by this function.
fn available_bytes(path: &Path) -> Option<u128> {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return None;
    }
    let stat = unsafe { stat.assume_init() };
    Some(u128::from(stat.f_bavail) * u128::from(stat.f_frsize))
}

#[derive(Debug)]
pub(crate) enum OvaError {
    Invalid(String),
    Platform(String),
}

impl From<io::Error> for OvaError {
    /// From for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `error`: Value consumed by this function.
    fn from(error: io::Error) -> Self {
        // Reading a damaged archive fails without an operating system error.
        let content = error.raw_os_error().is_none()
            && matches!(
                error.kind(),
                io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::InvalidData
                    | io::ErrorKind::InvalidInput
                    | io::ErrorKind::Other
            );
        if content {
            Self::Invalid(error.to_string())
        } else {
            Self::Platform(error.to_string())
        }
    }
}
/// Invalid for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(crate) fn invalid(message: impl Into<String>) -> OvaError {
    OvaError::Invalid(message.into())
}

#[derive(Serialize)]
struct Disk {
    pub(crate) disk_id: String,
    pub(crate) source: PathBuf,
    pub(crate) capacity_bytes: u64,
}

pub(crate) struct Descriptor {
    disks: Vec<Disk>,
    pub(crate) cpu: u32,
    pub(crate) memory: u64,
    pub(crate) efi: bool,
    pub(crate) nvram: Option<PathBuf>,
    pub(crate) firmware_source: String,
    pub(crate) networks: usize,
    pub(crate) source_ostype: Option<String>,
}
/// Safe name for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(crate) fn safe_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 41
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}
/// Relative for Thot native test module behavior.
///
/// # Parameters
/// - `value`: Value consumed by this function.
fn relative(value: &str) -> Result<PathBuf> {
    if value.contains('\\')
        || value.chars().any(char::is_control)
        || value
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(invalid("unsafe OVA member path"));
    }
    Ok(PathBuf::from(value))
}
/// Require space for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(crate) fn require_space(path: &Path, required: u64) -> Result<()> {
    let display = path.display();
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| invalid("invalid storage path"))?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(OvaError::Platform(format!(
            "check free space at {display}: {}",
            io::Error::last_os_error()
        )));
    }
    let stat = unsafe { stat.assume_init() };
    let available = (stat.f_bavail as u128) * (stat.f_frsize as u128);
    if available < u128::from(required) {
        return Err(OvaError::Platform(format!(
            "insufficient disk space at {display}: need {required} bytes, have {available}"
        )));
    }
    Ok(())
}
/// Archive for Thot native test module behavior.
///
/// # Parameters
/// - `path`: Value consumed by this function.
fn archive(path: &Path) -> Result<tar::Archive<Box<dyn Read>>> {
    use std::io::BufRead;
    let mut file = BufReader::new(File::open(path).map_err(|error| {
        OvaError::Platform(format!(
            "open staged OVA archive {}: {error}",
            path.display()
        ))
    })?);
    let stream: Box<dyn Read> = if file.fill_buf()?.starts_with(&[0x1f, 0x8b]) {
        Box::new(flate2::read::MultiGzDecoder::new(file))
    } else {
        Box::new(file)
    };
    Ok(tar::Archive::new(stream))
}
/// Extract for Thot native test module behavior.
///
/// # Parameters
/// - `path`: Value consumed by this function.
/// - `dest`: Value consumed by this function.
/// - `archive_size`: Value consumed by this function.
fn extract(path: &Path, dest: &Path, archive_size: u64) -> Result<HashSet<PathBuf>> {
    let mut seen = HashSet::new();
    let mut total = 0u64;
    let mut archive = archive(path)?;
    for item in archive
        .entries()
        .map_err(|e| invalid(e.to_string()))?
        .raw(true)
    {
        let mut item = item.map_err(|e| invalid(e.to_string()))?;
        let name = item.path().map_err(|e| invalid(e.to_string()))?;
        let name = relative(
            name.to_str()
                .ok_or_else(|| invalid("non-UTF-8 member name"))?,
        )?;
        if !item.header().entry_type().is_file() || !seen.insert(name.clone()) || seen.len() > 64 {
            return Err(invalid(
                "OVA contains an unsupported or duplicate member, or too many members",
            ));
        }
        total = total
            .checked_add(item.size())
            .filter(|n| *n <= MAX_ARCHIVE)
            .ok_or_else(|| invalid("OVA extraction exceeds size limit"))?;
        require_space(dest, item.size() + archive_size)?;
        let target = dest.join(name);
        fs::create_dir_all(target.parent().expect("member has parent")).map_err(|error| {
            OvaError::Platform(format!(
                "create extracted OVA directory {}: {error}",
                target.display()
            ))
        })?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&target)
            .map_err(|error| {
                OvaError::Platform(format!(
                    "create extracted OVA member {}: {error}",
                    target.display()
                ))
            })?;
        let copied = io::copy(&mut item, &mut output)?;
        if copied != item.size() {
            return Err(invalid("truncated OVA member"));
        }
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).map_err(|error| {
            OvaError::Platform(format!(
                "set extracted OVA member permissions {}: {error}",
                target.display()
            ))
        })?;
    }
    Ok(seen)
}
/// Read metadata for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(crate) fn read_metadata(path: &Path) -> Result<String> {
    let mut text = String::new();
    File::open(path)?
        .take(1024 * 1024 + 1)
        .read_to_string(&mut text)
        .map_err(|e| invalid(format!("invalid archive metadata: {e}")))?;
    if text.len() > 1024 * 1024 {
        return Err(invalid("archive metadata exceeds size limit"));
    }
    Ok(text)
}

fn digest<D: Digest + io::Write>(path: &Path) -> Result<String>
where
    D::OutputSize: sha2::digest::generic_array::ArrayLength<u8>,
{
    let mut digest = D::new();
    io::copy(
        &mut File::open(path).map_err(|error| {
            let attributes = fs::metadata(path)
                .map(|metadata| {
                    format!(
                        " (mode {:04o}, uid {}, gid {})",
                        metadata.permissions().mode() & 0o777,
                        metadata.uid(),
                        metadata.gid()
                    )
                })
                .unwrap_or_default();
            OvaError::Platform(format!(
                "open OVA member for hashing {}{attributes}: {error}",
                path.display(),
            ))
        })?,
        &mut digest,
    )?;
    let bytes = digest.finalize();
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
/// Extension for Thot native test module behavior.
///
/// # Parameters
/// - `path`: Value consumed by this function.
/// - `suffix`: Value consumed by this function.
fn extension(path: &Path, suffix: &str) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case(suffix))
}
/// Verify manifest for Thot native test module behavior.
///
/// # Parameters
/// - `root`: Value consumed by this function.
/// - `members`: Value consumed by this function.
fn verify_manifest(root: &Path, members: &HashSet<PathBuf>) -> Result<Value> {
    let manifests: Vec<_> = members.iter().filter(|p| extension(p, "mf")).collect();
    let [manifest] = manifests.as_slice() else {
        if manifests.is_empty() {
            return Ok(json!({"present": false, "verified_entries": 0}));
        }
        return Err(invalid("OVA contains multiple manifests"));
    };
    let mut entries = HashSet::new();
    for line in read_metadata(&root.join(manifest))?
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (algorithm, rest) = line
            .split_once('(')
            .ok_or_else(|| invalid("invalid OVA digest entry"))?;
        let (name, rest) = rest
            .split_once(')')
            .ok_or_else(|| invalid("invalid OVA digest entry"))?;
        let expected = rest
            .trim_start()
            .strip_prefix('=')
            .ok_or_else(|| invalid("invalid OVA digest entry"))?
            .trim();
        let name = relative(name)?;
        if !members.contains(&name) || !entries.insert(name.clone()) || &name == *manifest {
            return Err(invalid("invalid or duplicate OVA digest member"));
        }
        let path = root.join(name);
        let actual = match algorithm.trim() {
            "SHA1" => digest::<sha1::Sha1>(&path)?,
            "SHA256" => digest::<Sha256>(&path)?,
            "SHA512" => digest::<Sha512>(&path)?,
            _ => return Err(invalid("unsupported OVA manifest digest")),
        };
        if !expected.eq_ignore_ascii_case(&actual) {
            return Err(invalid("OVA member digest mismatch"));
        }
    }
    let mut uncovered: Vec<_> = members
        .iter()
        .filter(|member| *member != *manifest && !entries.contains(*member))
        .collect();
    uncovered.sort();
    Ok(json!({"present":true,"verified_entries":entries.len(),"uncovered_members":uncovered}))
}
/// Find the ID in a reference to a disk or file of the appliance.
///
/// VirtualBox writes `ovf:/disk/<id>`. Other tools write `/disk/<id>` or `ovf://disk/<id>`.
///
/// # Parameters
/// - `resource`: value of `HostResource`.
/// - `kind`: `disk` or `file`.
fn resource_id<'a>(resource: &'a str, kind: &str) -> Option<&'a str> {
    let path = resource.strip_prefix("ovf:").unwrap_or(resource);
    let path = path
        .strip_prefix("//")
        .filter(|_| resource.starts_with("ovf:"))
        .or_else(|| path.strip_prefix('/'))?;
    path.strip_prefix(kind)?.strip_prefix('/')
}

/// Parse descriptor for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value consumed by this function.
fn parse_descriptor(text: &str) -> Result<Descriptor> {
    let doc = roxmltree::Document::parse(text).map_err(|e| invalid(format!("invalid OVF: {e}")))?;
    let root = doc.root_element();
    if !root.has_tag_name((OVF, "Envelope")) {
        return Err(invalid("invalid OVF envelope"));
    }
    let mut refs = HashMap::new();
    for file in root
        .children()
        .filter(|n| n.has_tag_name((OVF, "References")))
        .flat_map(|n| n.children().filter(|f| f.has_tag_name((OVF, "File"))))
    {
        let id = file
            .attribute((OVF, "id"))
            .ok_or_else(|| invalid("OVF file lacks ID"))?;
        let href = file
            .attribute((OVF, "href"))
            .ok_or_else(|| invalid("OVF file lacks path"))?;
        if refs.insert(id, relative(href)?).is_some() {
            return Err(invalid("duplicate OVF file ID"));
        }
    }
    let mut disks = Vec::new();
    let mut total = 0;
    for disk in root
        .children()
        .filter(|n| n.has_tag_name((OVF, "DiskSection")))
        .flat_map(|n| n.children().filter(|f| f.has_tag_name((OVF, "Disk"))))
    {
        let id = disk
            .attribute((OVF, "diskId"))
            .filter(|id| safe_name(id))
            .ok_or_else(|| invalid("invalid OVF disk ID"))?;
        if disks.iter().any(|d: &Disk| d.disk_id == id) {
            return Err(invalid("duplicate OVF disk ID"));
        }
        let source = disk
            .attribute((OVF, "fileRef"))
            .and_then(|id| refs.get(id))
            .ok_or_else(|| invalid("missing OVF disk source"))?;
        let capacity = crate::ovf_units::capacity_bytes(
            disk.attribute((OVF, "capacity")),
            disk.attribute((OVF, "capacityAllocationUnits")),
            MAX_DISKS,
        )
        .map_err(invalid)?;
        total += capacity;
        if total > MAX_DISKS {
            return Err(invalid("OVA exceeds virtual disk capacity limit"));
        }
        disks.push(Disk {
            disk_id: id.into(),
            source: source.clone(),
            capacity_bytes: capacity,
        });
    }
    if disks.is_empty() || disks.len() > 6 {
        return Err(invalid("OVF must contain one to six SATA disks"));
    }
    let mut order = Vec::new();
    let mut nvram = None;
    let (mut cpu, mut memory, mut networks) = (1, 1024, 0);
    for item in root.descendants().filter(|n| {
        n.has_tag_name((OVF, "Item"))
            && n.parent()
                .is_some_and(|p| p.has_tag_name((OVF, "VirtualHardwareSection")))
    }) {
        let value = |tag| {
            item.children()
                .find(|n| n.has_tag_name((RASD, tag)))
                .and_then(|n| n.text())
                .map(str::trim)
        };
        match value("ResourceType") {
            Some("3") => {
                cpu = value("VirtualQuantity")
                    .unwrap_or("1")
                    .parse()
                    .map_err(|_| invalid("invalid OVF CPU quantity"))?
            }
            Some("4") => {
                memory = value("VirtualQuantity")
                    .unwrap_or("1024")
                    .parse()
                    .map_err(|_| invalid("invalid OVF memory quantity"))?;
                if value("AllocationUnits")
                    .is_some_and(|s| s.to_ascii_lowercase().contains("kilobyte"))
                {
                    memory /= 1024;
                }
            }
            Some("17") => {
                let id = value("HostResource")
                    .and_then(|resource| resource_id(resource, "disk"))
                    .and_then(|id| disks.iter().position(|d| d.disk_id == id))
                    .ok_or_else(|| invalid("OVF hardware refers to missing disk"))?;
                if !order.contains(&id) {
                    order.push(id);
                }
            }
            Some("32768") => {
                let path = value("HostResource")
                    .and_then(|resource| resource_id(resource, "file"))
                    .and_then(|id| refs.get(id))
                    .ok_or_else(|| invalid("OVF NVRAM resource refers to a missing file"))?;
                if nvram.replace(path.clone()).is_some() {
                    return Err(invalid("OVF must not declare multiple NVRAM files"));
                }
            }
            Some("10") => networks += 1,
            _ => {}
        }
    }
    if cpu == 0 || memory < 128 {
        return Err(invalid("invalid OVF resource quantities"));
    }
    let machine = root
        .descendants()
        .find(|node| node.has_tag_name((VBOX, "Machine")));
    let firmware = machine.and_then(|machine| {
        machine.descendants().find_map(|node| {
            node.has_tag_name((OVF, "Firmware"))
                .then(|| node.attribute("type"))
                .flatten()
        })
    });
    let efi = firmware.is_some_and(|value| value.eq_ignore_ascii_case("efi"));
    let firmware_source = firmware.map_or_else(
        || "default".to_owned(),
        |value| format!("VirtualBox Firmware: {value}"),
    );
    let source_ostype = machine
        .and_then(|node| node.attribute("OSType"))
        .map(str::to_owned);
    let mut indexed: Vec<_> = disks.into_iter().enumerate().collect();
    indexed.sort_by_key(|(index, _)| {
        order
            .iter()
            .position(|i| i == index)
            .unwrap_or(order.len() + index)
    });
    Ok(Descriptor {
        disks: indexed.into_iter().map(|(_, disk)| disk).collect(),
        cpu,
        memory,
        efi,
        nvram,
        firmware_source,
        networks,
        source_ostype,
    })
}
/// Bounded output for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(crate) fn bounded_output(program: &str, args: &[&str], seconds: u32) -> io::Result<Output> {
    // Limit both runtime and the amount of output retained by this adapter.
    let mut child = Command::new("timeout")
        .args(["-k", "5", &seconds.to_string(), program])
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    /// Drain for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `stream`: Value consumed by this function.
    fn drain(mut stream: impl Read) -> io::Result<Vec<u8>> {
        let mut kept = Vec::new();
        (&mut stream).take(1024 * 1024 + 1).read_to_end(&mut kept)?;
        io::copy(&mut stream, &mut io::sink())?;
        Ok(kept)
    }
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (status, out, err) = thread::scope(|scope| {
        let out = scope.spawn(|| drain(stdout));
        let err = scope.spawn(|| drain(stderr));
        (
            child.wait(),
            out.join().expect("stdout reader"),
            err.join().expect("stderr reader"),
        )
    });
    let status = status?;
    let out = out?;
    let err = err?;
    if out.len() > 1024 * 1024 || err.len() > 1024 * 1024 {
        return Err(io::Error::other(format!("{program} output exceeds 1 MiB")));
    }
    Ok(Output {
        status,
        stdout: out,
        stderr: err,
    })
}
/// Tool for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(crate) fn tool(program: &str, args: &[&str], seconds: u32) -> Result<String> {
    let Output {
        status,
        stdout: out,
        stderr: err,
    } = bounded_output(program, args, seconds)?;
    if !status.success() {
        let message = format!(
            "{program} exited {status}: {}",
            String::from_utf8_lossy(&err)
                .chars()
                .take(4000)
                .collect::<String>()
        );
        return Err(
            if program == "virsh"
                || status.code().is_none_or(|code| code >= 124)
                || matches!(status.code(), Some(126 | 127))
            {
                OvaError::Platform(message)
            } else {
                invalid(message)
            },
        );
    }
    String::from_utf8(out).map_err(|_| invalid("tool output is not UTF-8"))
}
/// Path str for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
pub(crate) fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| invalid("invalid path encoding"))
}

pub(crate) struct SourceDisk {
    pub(crate) disk_id: String,
    pub(crate) member: PathBuf,
    pub(crate) path: PathBuf,
    pub(crate) format: &'static str,
    pub(crate) virtual_bytes: u64,
}

pub(crate) struct ExtractedOva {
    _scratch: tempfile::TempDir,
    pub(crate) descriptor: Descriptor,
    pub(crate) descriptor_member: PathBuf,
    pub(crate) sha256: String,
    pub(crate) size_bytes: u64,
    pub(crate) extracted_allocated_bytes: u64,
    pub(crate) manifest: Value,
    pub(crate) disks: Vec<SourceDisk>,
    pub(crate) nvram: Option<PathBuf>,
}
/// Open and validate a staged OVA before extracting its bounded contents.
///
/// # Parameters
/// - `staged`: canonical host path to the read-only delivery exposed in the guest.
/// - `scratch_parent`: directory used for bounded temporary extraction.
pub(crate) fn open_ova(staged: &Path, scratch_parent: &Path) -> Result<ExtractedOva> {
    if !GuestFolders::of_this_test().holds_input(staged)
        || staged.canonicalize().map_err(|error| {
            OvaError::Platform(format!(
                "resolve staged OVA path {}: {error}",
                staged.display()
            ))
        })? != staged
        || !fs::symlink_metadata(staged)
            .map_err(|error| {
                OvaError::Platform(format!(
                    "inspect staged OVA file {}: {error}",
                    staged.display()
                ))
            })?
            .is_file()
    {
        return Err(invalid("OVA must be a staged regular file"));
    }
    read_ova(staged, scratch_parent)
}

/// Validate and extract the content of an OVA.
fn read_ova(staged: &Path, scratch_parent: &Path) -> Result<ExtractedOva> {
    let size_bytes = fs::metadata(staged)
        .map_err(|error| {
            OvaError::Platform(format!(
                "read staged OVA metadata {}: {error}",
                staged.display()
            ))
        })?
        .len();
    if size_bytes == 0 || size_bytes > MAX_ARCHIVE {
        return Err(invalid("OVA size exceeds module limit"));
    }
    let sha256 = digest::<Sha256>(staged)?;
    let scratch = tempfile::Builder::new()
        .prefix("thot-ova-")
        .tempdir_in(scratch_parent)
        .map_err(|error| {
            OvaError::Platform(format!(
                "create OVA extraction scratch under {}: {error}",
                scratch_parent.display()
            ))
        })?;
    let root = scratch.path();
    let members = extract(staged, root, size_bytes)?;
    let extracted_allocated_bytes = members.iter().try_fold(0, |total, member| {
        fs::metadata(root.join(member)).map(|metadata| total + metadata.blocks() * 512)
    })?;
    let manifest = verify_manifest(root, &members)?;
    let descriptors: Vec<_> = members.iter().filter(|p| extension(p, "ovf")).collect();
    let [member] = descriptors.as_slice() else {
        return Err(invalid("OVA must contain one OVF descriptor"));
    };
    let descriptor = parse_descriptor(&read_metadata(&root.join(member))?)?;
    let nvram = descriptor
        .nvram
        .as_ref()
        .map(|member| {
            if !members.contains(member) {
                return Err(invalid("OVF NVRAM file is missing from OVA"));
            }
            let path = root.join(member);
            if !path.is_file() {
                return Err(invalid("OVF NVRAM member is not a regular file"));
            }
            Ok(path)
        })
        .transpose()?;
    let mut disks = Vec::new();
    for disk in &descriptor.disks {
        if !members.contains(&disk.source) {
            return Err(invalid("OVF disk is missing from OVA"));
        }
        let mut path = root.join(&disk.source);
        let format = if extension(&path, "vmdk") {
            path = crate::vmdk::prepare(&path, root)?;
            "vmdk"
        } else if extension(&path, "vdi") {
            "vdi"
        } else {
            return Err(invalid("OVA disk format must be VMDK or VDI"));
        };
        let info = tool(
            "qemu-img",
            &["info", "-f", format, "--output=json", path_str(&path)?],
            60,
        )?;
        let info: Value = serde_json::from_str(&info).map_err(|e| invalid(e.to_string()))?;
        if info["virtual-size"].as_u64() != Some(disk.capacity_bytes)
            || info.get("backing-filename").is_some()
        {
            return Err(invalid(
                "OVA disk has an unexpected capacity or backing image",
            ));
        }
        disks.push(SourceDisk {
            disk_id: disk.disk_id.clone(),
            member: disk.source.clone(),
            path,
            format,
            virtual_bytes: disk.capacity_bytes,
        });
    }
    Ok(ExtractedOva {
        _scratch: scratch,
        descriptor,
        descriptor_member: (*member).clone(),
        sha256,
        size_bytes,
        extracted_allocated_bytes,
        manifest,
        disks,
        nvram,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_references_of_other_tools_are_accepted() {
        for resource in ["ovf:/disk/a", "ovf://disk/a", "/disk/a"] {
            assert_eq!(resource_id(resource, "disk"), Some("a"), "{resource}");
        }
        for resource in ["disk/a", "//disk/a", "ovf:disk/a", "ovf:/file/a", "/diska"] {
            assert_eq!(resource_id(resource, "disk"), None, "{resource}");
        }
    }

    #[test]
    /// Ovf matches disk ids and hardware order for Thot native test module behavior.
    ///
    /// # Parameters
    fn ovf_matches_disk_ids_and_hardware_order() {
        let xml = format!(
            r#"<Envelope xmlns="{OVF}" xmlns:ovf="{OVF}" xmlns:rasd="{RASD}" xmlns:vbox="{VBOX}">
              <References><File ovf:id="a" ovf:href="a.vmdk"/><File ovf:id="b" ovf:href="b.vdi"/><File ovf:id="nvram" ovf:href="guest.nvram"/></References>
              <DiskSection><Disk ovf:diskId="a" ovf:fileRef="a" ovf:capacity="512"/>
                           <Disk ovf:diskId="b" ovf:fileRef="b" ovf:capacity="1024"/></DiskSection>
              <VirtualSystem><VirtualHardwareSection>
                <Item><rasd:ResourceType>17</rasd:ResourceType><rasd:HostResource>ovf:/disk/b</rasd:HostResource></Item>
                <Item><rasd:ResourceType>32768</rasd:ResourceType><rasd:HostResource>ovf:/file/nvram</rasd:HostResource></Item>
                <Item><rasd:ResourceType>3</rasd:ResourceType><rasd:VirtualQuantity>4</rasd:VirtualQuantity></Item>
                <Item><rasd:ResourceType>10</rasd:ResourceType></Item>
              </VirtualHardwareSection></VirtualSystem>
              <vbox:Machine><Hardware><Firmware type="EFI"/></Hardware></vbox:Machine>
            </Envelope>"#
        );
        let descriptor = parse_descriptor(&xml).unwrap();
        assert_eq!(descriptor.disks[0].source, Path::new("b.vdi"));
        assert_eq!(descriptor.disks[1].capacity_bytes, 512);
        assert_eq!(descriptor.cpu, 4);
        assert_eq!(descriptor.networks, 1);
        assert!(descriptor.efi);
        assert_eq!(descriptor.nvram.as_deref(), Some(Path::new("guest.nvram")));
        assert!(parse_descriptor(&xml.replace("b.vdi", "../b.vdi")).is_err());
        assert!(parse_descriptor(&xml.replace("ovf:/file/nvram", "ovf:/file/missing")).is_err());
    }

    #[test]
    /// Checks digest entries and rejects duplicate members for Thot native test module behavior.
    ///
    /// # Parameters
    fn checks_digest_entries_and_rejects_duplicate_members() {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("input.ova");
        let target = temp.path().join("output");
        fs::create_dir(&target).unwrap();
        let payload = b"descriptor";
        let manifest = format!("SHA256 (sample.ovf) = {:x}\n", Sha256::digest(payload));
        let build_archive = |duplicate: bool| {
            let mut builder = tar::Builder::new(File::create(&archive).unwrap());
            for (name, data) in [
                ("sample.ovf", payload.as_slice()),
                ("sample.mf", manifest.as_bytes()),
            ]
            .into_iter()
            .chain(duplicate.then_some(("sample.ovf", payload.as_slice())))
            {
                let mut header = tar::Header::new_ustar();
                header.set_mode(0o644);
                header.set_size(data.len() as u64);
                builder.append_data(&mut header, name, data).unwrap();
            }
            builder.finish().unwrap();
        };
        build_archive(false);
        let members = extract(&archive, &target, fs::metadata(&archive).unwrap().len()).unwrap();
        assert_eq!(
            verify_manifest(&target, &members).unwrap()["verified_entries"],
            1
        );
        fs::write(target.join("sample.ovf"), b"modified").unwrap();
        assert!(verify_manifest(&target, &members).is_err());
        let duplicate_target = temp.path().join("duplicates");
        fs::create_dir(&duplicate_target).unwrap();
        build_archive(true);
        assert!(matches!(
            extract(&archive, &duplicate_target, fs::metadata(&archive).unwrap().len()),
            Err(OvaError::Invalid(message)) if message.contains("duplicate")
        ));
    }

    /// A damaged delivery is a fault of the submission, never of the environment.
    #[test]
    fn malformed_ova_is_judged_by_the_checks() {
        use std::io::Write;
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_ustar();
        header.set_mode(0o644);
        header.set_size(4096);
        let noise: Vec<u8> = (0..4096u32).map(|n| (n * n % 251) as u8).collect();
        builder
            .append_data(&mut header, "sample.ovf", noise.as_slice())
            .unwrap();
        let archive = builder.into_inner().unwrap();
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip.write_all(&archive).unwrap();
        let gzip = gzip.finish().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("input.ova");
        for (case, content) in [
            ("empty", &[][..]),
            ("not an archive", &noise),
            ("truncated", &archive[..2000]),
            ("truncated gzip", &gzip[..gzip.len() / 2]),
            ("gzip header only", &gzip[..4]),
            ("unreadable descriptor", &archive),
        ] {
            fs::write(&path, content).unwrap();
            match read_ova(&path, temp.path()) {
                Err(OvaError::Invalid(_)) => {}
                Err(OvaError::Platform(message)) => panic!("{case}: {message}"),
                Ok(_) => panic!("{case}: accepted"),
            }
        }
    }

    #[test]
    /// Rejects dtd and non normal archive paths for Thot native test module behavior.
    ///
    /// # Parameters
    fn rejects_dtd_and_non_normal_archive_paths() {
        assert!(parse_descriptor("<!DOCTYPE Envelope><Envelope/>").is_err());
        for path in ["../disk", "/disk", "a//b", "./disk", "a\\b", "disk\n"] {
            assert!(relative(path).is_err(), "{path:?}");
        }
        assert!(relative("sub/disk.vmdk").is_ok());
    }
}
