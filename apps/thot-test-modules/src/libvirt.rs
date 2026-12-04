use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256, Sha512};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    thread,
    time::{Duration, Instant},
};
use thot_core::native_test::{
    AttemptContext, ModuleError, Observation, Operation, OperationSpecs, Parameters,
};
use thot_test_sdk::{TestContext, parameters, serve};

const GIB: u64 = 1024 * 1024 * 1024;
const MAX_ARCHIVE: u64 = 20 * GIB;
const MAX_DISKS: u64 = 128 * GIB;
const OVF: &str = "http://schemas.dmtf.org/ovf/envelope/1";
const RASD: &str =
    "http://schemas.dmtf.org/wbem/wscim/1/cim-schema/2/CIM_ResourceAllocationSettingData";
const VBOX: &str = "http://www.virtualbox.org/ovf/machine";

type Result<T> = std::result::Result<T, Failure>;

#[derive(Debug)]
enum Failure {
    Invalid(String),
    Platform(String),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Platform(error.to_string())
    }
}

fn invalid(message: impl Into<String>) -> Failure {
    Failure::Invalid(message.into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    name: String,
    #[serde(default = "default_ova")]
    ova: PathBuf,
    #[serde(default = "default_cpu")]
    max_vcpus: u32,
    #[serde(default = "default_memory")]
    max_memory_mib: u64,
}

fn default_ova() -> PathBuf {
    "/work/submission.ova".into()
}
fn default_cpu() -> u32 {
    32
}
fn default_memory() -> u64 {
    65536
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Vm {
    name: String,
}

#[derive(Serialize, Deserialize)]
struct Ownership {
    domain: String,
    uuid: Option<String>,
    disk_paths: Vec<PathBuf>,
    efi: bool,
}

#[derive(Serialize)]
struct Disk {
    disk_id: String,
    source: PathBuf,
    capacity_bytes: u64,
}

struct Descriptor {
    disks: Vec<Disk>,
    cpu: u32,
    memory: u64,
    efi: bool,
    networks: usize,
    source_ostype: Option<String>,
}

fn main() -> ExitCode {
    serve(&operation_specs(), run)
}

fn operation_specs() -> OperationSpecs {
    #[derive(Deserialize)]
    struct CatalogueEntry {
        parameter_specs: OperationSpecs,
    }
    serde_json::from_str::<CatalogueEntry>(include_str!(
        "../../../packaging/native-tests/libvirt.json"
    ))
    .expect("packaged libvirt operation specs are valid")
    .parameter_specs
}

fn run(
    operation: &Operation,
    values: &Parameters,
    _: &AttemptContext,
    ctx: &mut TestContext<'_>,
) -> std::result::Result<Observation, ModuleError> {
    let result = match operation.as_str() {
        "libvirt/import_ova" | "VirtualBox/import_ova" => {
            import(parameters(values)?, operation, ctx)
        }
        "libvirt/start_vm"
        | "libvirt/stop_vm"
        | "libvirt/destroy_vm"
        | "VirtualBox/start_vm"
        | "VirtualBox/stop_vm"
        | "VirtualBox/destroy_vm" => lifecycle(parameters(values)?, operation),
        _ => {
            return Err(ModuleError::InvalidRequest {
                message: "unsupported libvirt operation".into(),
            });
        }
    };
    match result {
        Ok(value) => Ok(Observation {
            exit_code: 0,
            stdout: format!("{value}\n"),
            stderr: String::new(),
        }),
        Err(Failure::Invalid(message)) => Ok(Observation {
            exit_code: 1,
            stdout: String::new(),
            stderr: message,
        }),
        Err(Failure::Platform(message)) => Err(ModuleError::Infrastructure { message }),
    }
}

fn safe_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 41
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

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

fn directory(name: &str) -> Result<PathBuf> {
    if !safe_name(name) {
        return Err(invalid("invalid VM name"));
    }
    let root = Path::new("/tmp/thot-libvirt");
    if let Err(error) = fs::create_dir(root)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    if root.canonicalize()? != root {
        return Err(invalid("unsafe libvirt storage root"));
    }
    Ok(root.join(name))
}

fn require_space(path: &Path, required: u64) -> Result<()> {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| invalid("invalid storage path"))?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let stat = unsafe { stat.assume_init() };
    let available = (stat.f_bavail as u128) * (stat.f_frsize as u128);
    if available < u128::from(required) {
        return Err(Failure::Platform(format!(
            "insufficient disk space: need {required} bytes, have {available}"
        )));
    }
    Ok(())
}

fn archive(path: &Path) -> Result<tar::Archive<Box<dyn Read>>> {
    use std::io::BufRead;
    let mut file = BufReader::new(File::open(path)?);
    let stream: Box<dyn Read> = if file.fill_buf()?.starts_with(&[0x1f, 0x8b]) {
        Box::new(flate2::read::MultiGzDecoder::new(file))
    } else {
        Box::new(file)
    };
    Ok(tar::Archive::new(stream))
}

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
        fs::create_dir_all(target.parent().expect("member has parent"))?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&target)?;
        let copied = io::copy(&mut item, &mut output)?;
        if copied != item.size() {
            return Err(invalid("truncated OVA member"));
        }
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644))?;
    }
    Ok(seen)
}

fn read_metadata(path: &Path) -> Result<String> {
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
    io::copy(&mut File::open(path)?, &mut digest)?;
    let bytes = digest.finalize();
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn extension(path: &Path, suffix: &str) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case(suffix))
}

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
    Ok(json!({"present":true,"verified_entries":entries.len()}))
}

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
        let capacity = disk
            .attribute((OVF, "capacity"))
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|n| (1..=MAX_DISKS).contains(n))
            .ok_or_else(|| invalid("invalid OVF disk capacity"))?;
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
                    .and_then(|s| s.strip_prefix("ovf:/disk/"))
                    .and_then(|id| disks.iter().position(|d| d.disk_id == id))
                    .ok_or_else(|| invalid("OVF hardware refers to missing disk"))?;
                if !order.contains(&id) {
                    order.push(id);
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
    let efi = machine.is_some_and(|machine| {
        machine.descendants().any(|node| {
            node.has_tag_name((OVF, "Firmware"))
                && node
                    .attribute("type")
                    .is_some_and(|value| value.eq_ignore_ascii_case("efi"))
        })
    });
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
        networks,
        source_ostype,
    })
}

fn tool(program: &str, args: &[&str], seconds: u32) -> Result<String> {
    // Limit both runtime and the amount of output retained by this adapter.
    use std::process::Stdio;
    let mut child = Command::new("timeout")
        .args(["-k", "5", &seconds.to_string(), program])
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    fn drain(mut stream: impl Read) -> io::Result<Vec<u8>> {
        let mut kept = Vec::new();
        (&mut stream).take(128 * 1024).read_to_end(&mut kept)?;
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
    if !status.success() {
        let message = format!(
            "{program} exited {status}: {}",
            String::from_utf8_lossy(&err)
                .chars()
                .take(4000)
                .collect::<String>()
        );
        return Err(
            if program == "virsh" || status.code().is_none_or(|code| code >= 124) {
                Failure::Platform(message)
            } else {
                invalid(message)
            },
        );
    }
    String::from_utf8(out).map_err(|_| invalid("tool output is not UTF-8"))
}

fn virsh(args: &[&str], seconds: u32) -> Result<String> {
    let mut full = vec!["-c", "qemu:///system"];
    full.extend_from_slice(args);
    tool("virsh", &full, seconds)
}

fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| invalid("invalid path encoding"))
}

fn save(root: &Path, owner: &Ownership) -> Result<()> {
    let path = root.join(".ownership.pending");
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)?;
    serde_json::to_writer(&mut file, owner).map_err(|e| Failure::Platform(e.to_string()))?;
    file.sync_all()?;
    fs::rename(path, root.join("ownership.json"))?;
    Ok(())
}

fn quote(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&apos;")
        .replace('"', "&quot;")
}

fn import(params: Import, operation: &str, ctx: &mut TestContext<'_>) -> Result<Value> {
    if !(1..=default_cpu()).contains(&params.max_vcpus)
        || !(128..=default_memory()).contains(&params.max_memory_mib)
    {
        return Err(invalid("invalid CPU or memory cap"));
    }
    if !params.ova.starts_with("/work")
        || params.ova.canonicalize()? != params.ova
        || !fs::symlink_metadata(&params.ova)?.is_file()
    {
        return Err(invalid("OVA must be a staged regular file below /work"));
    }
    let size = fs::metadata(&params.ova)?.len();
    if size == 0 || size > MAX_ARCHIVE {
        return Err(invalid("OVA size exceeds module limit"));
    }
    if !Path::new("/dev/kvm").exists() {
        return Err(Failure::Platform("nested KVM is unavailable".into()));
    }
    let root = directory(&params.name)?;
    fs::create_dir(&root)?;
    let mut owner = Ownership {
        domain: format!("thot-ova-{}", params.name),
        uuid: None,
        disk_paths: vec![],
        efi: false,
    };
    save(&root, &owner)?;
    let source_root = root.join("source");
    fs::create_dir(&source_root)?;
    ctx.progress("extract")?;
    let members = extract(&params.ova, &source_root, size)?;
    ctx.progress("verify-manifest")?;
    let hashes = verify_manifest(&source_root, &members)?;
    let descriptors: Vec<_> = members.iter().filter(|p| extension(p, "ovf")).collect();
    let [descriptor] = descriptors.as_slice() else {
        return Err(invalid("OVA must contain one OVF descriptor"));
    };
    let ovf = parse_descriptor(&read_metadata(&source_root.join(descriptor))?)?;
    require_space(&root, ovf.disks.iter().map(|d| d.capacity_bytes).sum())?;
    ctx.progress("convert")?;
    let mut disk_observations = Vec::new();
    for (index, disk) in ovf.disks.iter().enumerate() {
        if !members.contains(&disk.source) {
            return Err(invalid("OVF disk is missing from OVA"));
        }
        let source = source_root.join(&disk.source);
        let format = if extension(&source, "vmdk") {
            "vmdk"
        } else if extension(&source, "vdi") {
            "vdi"
        } else {
            return Err(invalid("OVA disk format must be VMDK or VDI"));
        };
        let info = tool(
            "qemu-img",
            &["info", "-f", format, "--output=json", path_str(&source)?],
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
        let target = root.join(format!("disk-{index}.qcow2"));
        tool(
            "qemu-img",
            &[
                "convert",
                "-f",
                format,
                "-O",
                "qcow2",
                path_str(&source)?,
                path_str(&target)?,
            ],
            1800,
        )?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644))?;
        disk_observations.push(json!({
            "disk_id": disk.disk_id,
            "source": disk.source,
            "capacity_bytes": disk.capacity_bytes,
            "source_format": format,
            "virtual_size_bytes": disk.capacity_bytes,
            "qcow2_size_bytes": fs::metadata(&target)?.len(),
        }));
        owner.disk_paths.push(target);
    }
    fs::remove_dir_all(&source_root)?;
    let removed = match fs::remove_file(&params.ova) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => false,
        Err(e) => return Err(e.into()),
    };
    owner.efi = ovf.efi;
    let cpu = ovf.cpu.min(params.max_vcpus);
    let memory = ovf.memory.min(params.max_memory_mib);
    let mut firmware = String::new();
    if ovf.efi {
        let code = "/usr/share/OVMF/OVMF_CODE.fd";
        let template = "/usr/share/OVMF/OVMF_VARS.fd";
        let nvram = root.join("nvram.fd");
        fs::copy(template, &nvram)?;
        fs::set_permissions(&nvram, fs::Permissions::from_mode(0o666))?;
        firmware = format!(
            "<loader readonly='yes' type='pflash'>{code}</loader><nvram template='{template}'>{}</nvram>",
            quote(path_str(&nvram)?)
        );
    }
    let mut disks = String::new();
    for (index, disk) in owner.disk_paths.iter().enumerate() {
        let name = char::from(b'a' + index as u8);
        disks.push_str(&format!("<disk type='file' device='disk'><driver name='qemu' type='qcow2'/><source file='{}'/><target dev='sd{name}' bus='sata'/><address type='drive' controller='0' bus='0' target='0' unit='{index}'/></disk>",quote(path_str(disk)?)));
    }
    let xml = format!(
        "<domain type='kvm'><name>{}</name><memory unit='MiB'>{memory}</memory><vcpu>{cpu}</vcpu><os><type arch='x86_64' machine='q35'>hvm</type>{firmware}<boot dev='hd'/></os><features><acpi/><apic/></features><devices><controller type='sata' index='0'/>{disks}<serial type='pty'/><console type='pty'/></devices></domain>",
        owner.domain
    );
    let xml_path = root.join("domain.xml");
    fs::write(&xml_path, xml)?;
    ctx.progress("define")?;
    owner.uuid = Some(
        fs::read_to_string("/proc/sys/kernel/random/uuid")?
            .trim()
            .into(),
    );
    let xml = fs::read_to_string(&xml_path)?.replace(
        "<memory ",
        &format!(
            "<uuid>{}</uuid><memory ",
            owner.uuid.as_deref().expect("assigned UUID")
        ),
    );
    fs::write(&xml_path, xml)?;
    save(&root, &owner)?;
    virsh(&["define", path_str(&xml_path)?], 60)?;
    let uuid = virsh(&["domuuid", &owner.domain], 30)?;
    if Some(uuid.trim()) != owner.uuid.as_deref() {
        return Err(invalid(
            "defined domain UUID differs from ownership manifest",
        ));
    }
    Ok(
        json!({"operation":operation,"status":"imported","domain_name":owner.domain,"domain_uuid":owner.uuid,
        "summary":{"descriptor":descriptor,"disks":disk_observations,"vcpus":cpu,"memory_mib":memory,"requested_vcpus":ovf.cpu,
            "requested_memory_mib":ovf.memory,"network_adapters_omitted":ovf.networks,"network_isolated":true,
            "firmware":if ovf.efi {"efi"} else {"bios"},"verified_manifest":hashes,"ova_size_bytes":size,
            "staged_ova_removed":removed,"converted_disks":owner.disk_paths,
            "source_ostype":ovf.source_ostype,
            "firmware_variables_source":if ovf.efi {"fresh OVMF template; VirtualBox NVRAM not imported"} else {"BIOS"},
            "resource_limits":{"max_vcpus":params.max_vcpus,"max_memory_mib":params.max_memory_mib}}}),
    )
}

fn lifecycle(params: Vm, action: &str) -> Result<Value> {
    let dir = directory(&params.name)?;
    if dir.canonicalize()? != dir {
        return Err(invalid("unsafe VM workspace"));
    }
    let path = dir.join("ownership.json");
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(invalid("invalid ownership manifest"));
    }
    let owner: Ownership =
        serde_json::from_str(&read_metadata(&path)?).map_err(|e| invalid(e.to_string()))?;
    if owner.domain != format!("thot-ova-{}", params.name) {
        return Err(invalid("VM name does not match ownership manifest"));
    }
    let uuid = owner
        .uuid
        .as_deref()
        .ok_or_else(|| invalid("VM import did not produce an identity"))?;
    let found = virsh(&["domuuid", &owner.domain], 30)?;
    if found.trim() != uuid {
        return Err(invalid(
            "libvirt domain UUID does not match ownership manifest",
        ));
    }
    let xml = virsh(&["dumpxml", uuid], 30)?;
    let doc = roxmltree::Document::parse(&xml).map_err(|e| invalid(e.to_string()))?;
    let actual = doc
        .descendants()
        .filter(|n| n.has_tag_name("source") && n.parent().is_some_and(|p| p.has_tag_name("disk")))
        .map(|n| {
            n.attribute("file")
                .map(PathBuf::from)
                .ok_or_else(|| invalid("domain contains non-file disk"))
        })
        .collect::<Result<HashSet<_>>>()?;
    let expected: HashSet<_> = owner.disk_paths.iter().cloned().collect();
    if actual != expected
        || actual.is_empty()
        || actual
            .iter()
            .any(|p| p.parent() != Some(dir.as_path()) || p.canonicalize().ok().as_ref() != Some(p))
    {
        return Err(invalid("domain disks differ from its owned workspace"));
    }
    let state = || virsh(&["domstate", uuid], 30).map(|s| s.trim().to_owned());
    let off = |s: &str| matches!(s, "shut off" | "shutoff" | "crashed");
    let summary = match action {
        "libvirt/start_vm" | "VirtualBox/start_vm" => {
            let already_running = state()? == "running";
            if !already_running {
                virsh(&["start", uuid], 120)?;
            }
            let observed = state()?;
            if observed != "running" {
                return Err(invalid(format!(
                    "VM start did not reach running state: {observed}"
                )));
            }
            json!({"status":observed,"start_method":if already_running {"already_running"} else {"started"},"acceleration":"kvm"})
        }
        "libvirt/stop_vm" | "VirtualBox/stop_vm" => {
            let mut method = "already_off";
            if !off(&state()?) {
                virsh(&["shutdown", "--mode", "acpi", uuid], 30)?;
                let deadline = Instant::now() + Duration::from_secs(45);
                while Instant::now() < deadline && !off(&state()?) {
                    thread::sleep(Duration::from_secs(1));
                }
                method = "acpi";
                if !off(&state()?) {
                    virsh(&["destroy", uuid], 30)?;
                    method = "forced_destroy";
                }
                if !off(&state()?) {
                    return Err(invalid("VM remains active after stop"));
                }
            }
            json!({"status":"stopped","shutdown_method":method})
        }
        "libvirt/destroy_vm" | "VirtualBox/destroy_vm" => {
            if !off(&state()?) {
                virsh(&["destroy", uuid], 30)?;
            }
            if owner.efi {
                let nvram = doc
                    .descendants()
                    .find(|n| n.has_tag_name("nvram"))
                    .and_then(|n| n.text());
                if nvram.map(Path::new) != Some(dir.join("nvram.fd").as_path()) {
                    return Err(invalid("domain has unexpected NVRAM path"));
                }
                virsh(&["undefine", uuid, "--nvram"], 30)?;
            } else {
                virsh(&["undefine", uuid], 30)?;
            }
            fs::remove_dir_all(&dir)?;
            json!({"status":"destroyed","vm_files_removed":true,"domain_existed":true})
        }
        _ => return Err(invalid("unsupported lifecycle action")),
    };
    let mut value = summary;
    value["operation"] = json!(action);
    value["domain_name"] = json!(owner.domain);
    value["domain_uuid"] = json!(uuid);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ovf_matches_disk_ids_and_hardware_order() {
        let xml = format!(
            r#"<Envelope xmlns="{OVF}" xmlns:ovf="{OVF}" xmlns:rasd="{RASD}" xmlns:vbox="{VBOX}">
              <References><File ovf:id="a" ovf:href="a.vmdk"/><File ovf:id="b" ovf:href="b.vdi"/></References>
              <DiskSection><Disk ovf:diskId="a" ovf:fileRef="a" ovf:capacity="512"/>
                           <Disk ovf:diskId="b" ovf:fileRef="b" ovf:capacity="1024"/></DiskSection>
              <VirtualSystem><VirtualHardwareSection>
                <Item><rasd:ResourceType>17</rasd:ResourceType><rasd:HostResource>ovf:/disk/b</rasd:HostResource></Item>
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
        assert!(parse_descriptor(&xml.replace("b.vdi", "../b.vdi")).is_err());
    }

    #[test]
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
            Err(Failure::Invalid(message)) if message.contains("duplicate")
        ));
    }

    #[test]
    fn rejects_dtd_and_non_normal_archive_paths() {
        assert!(parse_descriptor("<!DOCTYPE Envelope><Envelope/>").is_err());
        for path in ["../disk", "/disk", "a//b", "./disk", "a\\b", "disk\n"] {
            assert!(relative(path).is_err(), "{path:?}");
        }
        assert!(relative("sub/disk.vmdk").is_ok());
    }
}
