//! Owned libvirt OVA import and teardown operations for Thot's Debian guest agent.
//! Author: Carlos; creation date unknown; last edited by Codex on 2026-12-16.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[path = "libvirt/boot.rs"]
mod boot;
mod exit_codes;
#[path = "ova.rs"]
mod ova;
mod ovf_units;
mod vmdk;
use ova::{
    OvaError as Failure, invalid, open_ova, path_str, read_metadata, require_space, safe_name, tool,
};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};
use thot_core::native_test::{ModuleError, Observation, OutputSpec, TestRequest};
use thot_test_sdk::{TestContext, parameters, serve, standalone};

type Result<T> = std::result::Result<T, Failure>;

/// Count the number of descriptor references to each extracted source disk.
///
/// # Parameters
/// - `disks`: ordered source disks referenced by the validated OVA descriptor.
///
/// # Returns
/// Remaining conversion uses keyed by each extracted source path.
fn source_disk_uses(disks: &[ova::SourceDisk]) -> HashMap<PathBuf, usize> {
    let mut uses = HashMap::new();
    for disk in disks {
        *uses.entry(disk.path.clone()).or_insert(0) += 1;
    }
    uses
}

/// Unlink an extracted disk after its final successful conversion.
///
/// # Parameters
/// - `path`: extracted source disk whose conversion just completed.
/// - `remaining`: outstanding descriptor references for extracted source paths.
///
/// # Errors
/// Returns an error when the path is not tracked or its final source cannot be removed.
fn release_converted_source(path: &Path, remaining: &mut HashMap<PathBuf, usize>) -> Result<()> {
    let uses = remaining
        .get_mut(path)
        .ok_or_else(|| invalid("converted OVA source disk was not tracked"))?;
    *uses -= 1;
    if *uses == 0 {
        fs::remove_file(path)?;
        remaining.remove(path);
    }
    Ok(())
}

/// Determine whether the immutable guest share prevents unlinking its staged OVA.
///
/// # Parameters
/// - `error`: filesystem error returned while removing the read-only shared file.
fn shared_ova_cannot_be_unlinked(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(libc::EBUSY) | Some(libc::EROFS))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    name: String,
    #[serde(default)]
    ova: Option<PathBuf>,
    #[serde(default = "default_cpu")]
    max_vcpus: u32,
    #[serde(default = "default_memory")]
    max_memory_mib: u64,
}
/// Default cpu for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
fn default_cpu() -> u32 {
    32
}
/// Default memory for Thot native test module behavior.
///
/// # Parameters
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
    #[serde(default)]
    disk_ids: Vec<String>,
    efi: bool,
}

#[derive(Debug)]
struct UefiFirmware {
    code: PathBuf,
    variables: PathBuf,
}

const UEFI_FIRMWARE_PAIRS: &[(&str, &str)] = &[
    (
        "/usr/share/OVMF/OVMF_CODE_4M.fd",
        "/usr/share/OVMF/OVMF_VARS_4M.fd",
    ),
    (
        "/usr/share/OVMF/OVMF_CODE.fd",
        "/usr/share/OVMF/OVMF_VARS.fd",
    ),
    (
        "/usr/share/edk2-ovmf/x64/OVMF_CODE.fd",
        "/usr/share/edk2-ovmf/x64/OVMF_VARS.fd",
    ),
    (
        "/usr/share/qemu/OVMF_CODE.fd",
        "/usr/share/qemu/OVMF_VARS.fd",
    ),
];
/// Resolve uefi firmware for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
fn resolve_uefi_firmware() -> Result<UefiFirmware> {
    let candidates = UEFI_FIRMWARE_PAIRS
        .iter()
        .map(|(code, variables)| (PathBuf::from(code), PathBuf::from(variables)))
        .collect::<Vec<_>>();
    resolve_uefi_firmware_from(&candidates)
}
/// Resolve uefi firmware from for Thot native test module behavior.
///
/// # Parameters
/// - `candidates`: Value consumed by this function.
fn resolve_uefi_firmware_from(candidates: &[(PathBuf, PathBuf)]) -> Result<UefiFirmware> {
    for (code, variables) in candidates {
        let valid_file = |path: &Path| {
            path.is_file()
                && fs::metadata(path)
                    .map(|metadata| metadata.len() > 0)
                    .unwrap_or(false)
        };
        if valid_file(code) && valid_file(variables) {
            return Ok(UefiFirmware {
                code: code.clone(),
                variables: variables.clone(),
            });
        }
    }
    let expected = candidates
        .iter()
        .map(|(code, variables)| format!("{} + {}", code.display(), variables.display()))
        .collect::<Vec<_>>()
        .join(", ");
    Err(Failure::Platform(format!(
        "no compatible UEFI firmware code/variables pair is installed; expected one of: {expected}"
    )))
}

/// Seed an owned OVMF variable file from a compatible archive NVRAM or template.
///
/// VirtualBox exports a standard EDK2 variable-store image with its configured
/// boot entries. Preserve those entries when the store header and size match
/// the installed OVMF template; otherwise reject the archive instead of letting
/// firmware read an incompatible variable format.
///
/// # Parameters
/// - `source`: optional NVRAM member from the verified OVA extraction.
/// - `firmware`: installed OVMF code and variable-template pair.
/// - `destination`: owned variable file path for the imported VM.
fn seed_uefi_variables(
    source: Option<&Path>,
    firmware: &UefiFirmware,
    destination: &Path,
) -> Result<&'static str> {
    const HEADER_BYTES: usize = 64;
    let template_size = fs::metadata(&firmware.variables)?.len();
    if let Some(source) = source
        && fs::metadata(source)?.len() != template_size
    {
        return Err(invalid(
            "OVA NVRAM size does not match the installed OVMF variable store",
        ));
    }
    let template = fs::read(&firmware.variables)?;
    let source_bytes = match source {
        Some(source) => fs::read(source)?,
        None => template.clone(),
    };
    if source_bytes.len() != template.len()
        || source_bytes.len() < HEADER_BYTES
        || source_bytes[..HEADER_BYTES] != template[..HEADER_BYTES]
    {
        return Err(invalid(
            "OVA NVRAM format does not match the installed OVMF variable store",
        ));
    }
    fs::write(destination, source_bytes)?;
    fs::set_permissions(destination, fs::Permissions::from_mode(0o666))?;
    Ok(if source.is_some() {
        "verified OVA NVRAM imported"
    } else {
        "fresh OVMF template"
    })
}
/// Main for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
fn main() -> ExitCode {
    standalone::guard(run_main)
}

fn run_main() -> ExitCode {
    if std::env::args_os().nth(1).is_some() {
        run_cli()
    } else {
        serve(run)
    }
}
/// Run for Thot native test module behavior.
///
/// # Parameters
/// - `req`: Value consumed by this function.
/// - `ctx`: Value consumed by this function.
fn run(
    req: &TestRequest,
    ctx: &mut TestContext<'_>,
) -> std::result::Result<Observation, ModuleError> {
    let mut progress = |stage: &str| {
        ctx.progress(stage)
            .map_err(|error| Failure::Platform(error.to_string()))
    };
    run_with_progress(req, &mut progress)
}

fn run_with_progress(
    req: &TestRequest,
    progress: &mut impl FnMut(&str) -> Result<()>,
) -> std::result::Result<Observation, ModuleError> {
    if req.operation == "libvirt/import_ova" && !req.parameters.contains_key("ova") {
        return Ok(Observation {
            exit_code: 2,
            stdout: String::new(),
            stderr: "required OVA was not supplied".into(),
        });
    }
    if req.operation == "libvirt/boot_capture" {
        return boot::run(parameters(req)?, req, progress);
    }
    let result = match req.operation.as_str() {
        "libvirt/import_ova" => import(parameters(req)?, &req.operation, progress),
        "libvirt/start_vm" | "libvirt/stop_vm" | "libvirt/destroy_vm" => {
            lifecycle(parameters(req)?, &req.operation)
        }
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

fn run_cli() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(operation) = args.next() else {
        standalone::diagnostic("invalid_invocation", "missing operation ID");
        return standalone::invalid_invocation();
    };
    let allowed: &[&str] = match operation.as_str() {
        "libvirt/import_ova" => &["ova", "name", "max_vcpus", "max_memory_mib"],
        "libvirt/boot_capture" => &[
            "name",
            "boot_capture",
            "boot_option",
            "time_to_capture_ms",
            "detection_timeout_ms",
            "capture_interval_ms",
            "diagnostic_frame_count",
        ],
        "libvirt/start_vm" | "libvirt/stop_vm" | "libvirt/destroy_vm" => &["name"],
        _ => {
            standalone::diagnostic(
                "invalid_invocation",
                format!("unsupported operation {operation:?}"),
            );
            return standalone::invalid_invocation();
        }
    };
    let argv = args.collect::<Vec<_>>();
    let mut named_args = Vec::new();
    let mut output_dir = None;
    let mut index = 0;
    while index < argv.len() {
        let option = &argv[index];
        let Some(value) = argv.get(index + 1) else {
            standalone::diagnostic("invalid_invocation", format!("{option} requires a value"));
            return standalone::invalid_invocation();
        };
        if option == "--output_dir" {
            if operation != "libvirt/boot_capture" || output_dir.replace(value.clone()).is_some() {
                standalone::diagnostic(
                    "invalid_invocation",
                    "output_dir is reserved for boot_capture and may occur once",
                );
                return standalone::invalid_invocation();
            }
        } else {
            named_args.extend([option.clone(), value.clone()]);
        }
        index += 2;
    }
    let raw = match standalone::named(&named_args, allowed) {
        Ok(raw) => raw,
        Err(message) => {
            standalone::diagnostic("invalid_invocation", message);
            return standalone::invalid_invocation();
        }
    };
    if raw.values().any(|values| values.len() != 1) {
        standalone::diagnostic(
            "invalid_invocation",
            "each parameter accepts exactly one value",
        );
        return standalone::invalid_invocation();
    }
    if operation == "libvirt/boot_capture" && output_dir.is_none() {
        standalone::diagnostic("invalid_invocation", "boot_capture requires --output_dir");
        return standalone::invalid_invocation();
    }
    let integer_parameters: &[&str] = match operation.as_str() {
        "libvirt/import_ova" => &["max_vcpus", "max_memory_mib"],
        "libvirt/boot_capture" => &[
            "boot_option",
            "time_to_capture_ms",
            "detection_timeout_ms",
            "capture_interval_ms",
            "diagnostic_frame_count",
        ],
        _ => &[],
    };
    let bool_parameters: &[&str] = if operation == "libvirt/boot_capture" {
        &["boot_capture"]
    } else {
        &[]
    };
    let mut parameters = serde_json::Map::new();
    for (name, values) in raw {
        let value = values.into_iter().next().expect("cardinality checked");
        let decoded = if integer_parameters.contains(&name.as_str()) {
            match value.parse::<u64>() {
                Ok(number) => json!(number),
                Err(_) => {
                    standalone::diagnostic(
                        "invalid_invocation",
                        format!("{name} must be an unsigned integer"),
                    );
                    return standalone::invalid_invocation();
                }
            }
        } else if bool_parameters.contains(&name.as_str()) {
            match value.as_str() {
                "true" => json!(true),
                "false" => json!(false),
                _ => {
                    standalone::diagnostic(
                        "invalid_invocation",
                        format!("{name} must be true or false"),
                    );
                    return standalone::invalid_invocation();
                }
            }
        } else {
            json!(value)
        };
        parameters.insert(name, decoded);
    }
    let output_specs = if operation == "libvirt/boot_capture" {
        match boot_output_specs() {
            Ok(specs) => specs,
            Err(message) => {
                standalone::diagnostic("measurement_failed", message);
                return ExitCode::from(115);
            }
        }
    } else {
        Vec::new()
    };
    let request = TestRequest {
        capture: None,
        schema_version: 2,
        key: thot_core::native_test::AttemptKey {
            run_id: "standalone".into(),
            unit_id: "standalone".into(),
            platform_id: "kvm-debian".into(),
            test_id: "standalone".into(),
            repetition: 1,
            attempt: 1,
        },
        operation,
        parameters,
        prior_results: Vec::new(),
        output_dir,
        output_specs,
    };
    let mut progress = |stage: &str| {
        standalone::progress(stage);
        Ok(())
    };
    match run_with_progress(&request, &mut progress) {
        Ok(observation) => {
            print!("{}", observation.stdout);
            if !observation.stdout.ends_with('\n') && !observation.stdout.is_empty() {
                println!();
            }
            eprint!("{}", observation.stderr);
            if !observation.stderr.ends_with('\n') && !observation.stderr.is_empty() {
                eprintln!();
            }
            ExitCode::from(u8::try_from(observation.exit_code).unwrap_or(1))
        }
        Err(ModuleError::InvalidRequest { message }) => {
            standalone::diagnostic("invalid_invocation", message);
            standalone::invalid_invocation()
        }
        Err(ModuleError::Infrastructure { message }) => {
            let code = exit_codes::failure_code(&message);
            standalone::diagnostic("measurement_failed", message);
            ExitCode::from(code)
        }
    }
}

fn boot_output_specs() -> std::result::Result<Vec<OutputSpec>, String> {
    let contracts: serde_json::Value = serde_json::from_str(include_str!(
        "../../../packaging/native-tests/contracts/standalone-v1.json"
    ))
    .map_err(|error| error.to_string())?;
    serde_json::from_value(contracts["libvirt/boot_capture"]["output_specs"].clone())
        .map_err(|error| error.to_string())
}
/// Directory for Thot native test module behavior.
///
/// # Parameters
/// - `name`: Value consumed by this function.
fn directory(name: &str) -> Result<PathBuf> {
    if !safe_name(name) {
        return Err(invalid("invalid VM name"));
    }
    let root = ova::libvirt_storage_root();
    if let Err(error) = fs::create_dir(&root)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    if root.canonicalize()? != root {
        return Err(invalid("unsafe libvirt storage root"));
    }
    Ok(root.join(name))
}
/// Virsh for Thot native test module behavior.
///
/// # Parameters
/// - `args`: Value consumed by this function.
/// - `seconds`: Value consumed by this function.
fn virsh(args: &[&str], seconds: u32) -> Result<String> {
    let mut full = vec!["-c", "qemu:///system"];
    full.extend_from_slice(args);
    tool("virsh", &full, seconds)
}
/// Save for Thot native test module behavior.
///
/// # Parameters
/// - `root`: Value consumed by this function.
/// - `owner`: Value consumed by this function.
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
/// Quote for Thot native test module behavior.
///
/// # Parameters
/// - `value`: Value consumed by this function.
fn quote(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&apos;")
        .replace('"', "&quot;")
}
/// Verify and import a staged OVA into an owned, network-isolated nested VM.
///
/// # Parameters
/// - `params`: VM name and resource caps from the validated module request.
/// - `operation`: registered operation identifier used in the observation.
/// - `ctx`: authenticated guest task context used for progress reporting.
fn import(
    params: Import,
    operation: &str,
    progress: &mut impl FnMut(&str) -> Result<()>,
) -> Result<Value> {
    let ova = params
        .ova
        .as_ref()
        .ok_or_else(|| invalid("required OVA was not supplied"))?;
    if !(1..=default_cpu()).contains(&params.max_vcpus)
        || !(128..=default_memory()).contains(&params.max_memory_mib)
    {
        return Err(invalid("invalid CPU or memory cap"));
    }
    progress("extract-and-verify")?;
    let extracted = open_ova(ova, &ova::scratch_parent()).map_err(|error| match error {
        Failure::Invalid(message) => invalid(format!("open assigned OVA: {message}")),
        Failure::Platform(message) => Failure::Platform(format!("open assigned OVA: {message}")),
    })?;
    if !Path::new("/dev/kvm").exists() {
        return Err(Failure::Platform("nested KVM is unavailable".into()));
    }
    let root = directory(&params.name)?;
    fs::create_dir(&root)?;
    let mut owner = Ownership {
        domain: format!("thot-ova-{}", params.name),
        uuid: None,
        disk_paths: vec![],
        disk_ids: vec![],
        efi: false,
    };
    save(&root, &owner)?;
    let ovf = &extracted.descriptor;
    require_space(&root, extracted.disks.iter().map(|d| d.virtual_bytes).sum())?;
    progress("convert")?;
    let mut disk_observations = Vec::new();
    let mut remaining_source_uses = source_disk_uses(&extracted.disks);
    for (index, disk) in extracted.disks.iter().enumerate() {
        let target = root.join(format!("disk-{index}.qcow2"));
        tool(
            "qemu-img",
            &[
                "convert",
                "-f",
                disk.format,
                "-O",
                "qcow2",
                path_str(&disk.path)?,
                path_str(&target)?,
            ],
            1800,
        )?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644))?;
        disk_observations.push(json!({
            "disk_id": disk.disk_id,
            "source": disk.member,
            "capacity_bytes": disk.virtual_bytes,
            "source_format": disk.format,
            "virtual_size_bytes": disk.virtual_bytes,
            "qcow2_size_bytes": fs::metadata(&target)?.len(),
        }));
        owner.disk_paths.push(target);
        owner.disk_ids.push(disk.disk_id.clone());
        // Persist ownership before reclaiming the source so a failed unlink
        // leaves both inputs available and converted output journaled.
        save(&root, &owner)?;
        release_converted_source(&disk.path, &mut remaining_source_uses)?;
    }

    let removed = match fs::remove_file(ova) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => false,
        // Virtiofs exposes the staged OVA through a read-only export. The file
        // remains host-owned and is released after all student consumers finish.
        Err(e) if shared_ova_cannot_be_unlinked(&e) => false,
        Err(e) => return Err(e.into()),
    };
    owner.efi = ovf.efi;
    let cpu = ovf.cpu.min(params.max_vcpus);
    let memory = ovf.memory.min(params.max_memory_mib);
    let mut firmware = String::new();
    let mut firmware_variables_source = "BIOS";
    if ovf.efi {
        let uefi = resolve_uefi_firmware()?;
        let nvram = root.join("nvram.fd");
        firmware_variables_source = seed_uefi_variables(extracted.nvram.as_deref(), &uefi, &nvram)?;
        firmware = format!(
            "<loader readonly='yes' type='pflash'>{}</loader><nvram template='{}'>{}</nvram>",
            quote(path_str(&uefi.code)?),
            quote(path_str(&uefi.variables)?),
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
    progress("define")?;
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
        "summary":{"descriptor":extracted.descriptor_member,"disks":disk_observations,"vcpus":cpu,"memory_mib":memory,"requested_vcpus":ovf.cpu,
            "requested_memory_mib":ovf.memory,"network_adapters_omitted":ovf.networks,"network_isolated":true,
            "firmware_source":ovf.firmware_source,"firmware":if ovf.efi {"efi"} else {"bios"},"verified_manifest":extracted.manifest,"ova_size_bytes":extracted.size_bytes,"ova_sha256":extracted.sha256,"extracted_allocated_bytes":extracted.extracted_allocated_bytes,
            "staged_ova_removed":removed,"converted_disks":owner.disk_paths,
            "source_ostype":ovf.source_ostype,
            "firmware_variables_source":firmware_variables_source,
            "resource_limits":{"max_vcpus":params.max_vcpus,"max_memory_mib":params.max_memory_mib}}}),
    )
}

fn vm_is_off(state: &str) -> bool {
    matches!(state.trim(), "shut off" | "shutoff" | "crashed")
}

fn verify_owned_uuid(expected: &str, observed: &str) -> Result<()> {
    if expected != observed.trim() {
        return Err(invalid(
            "libvirt domain UUID does not match ownership manifest",
        ));
    }
    Ok(())
}

fn start_transition(
    uuid: &str,
    command: &mut impl FnMut(&[&str], u32) -> Result<String>,
) -> Result<&'static str> {
    let current = command(&["domstate", uuid], 30)?;
    if current.trim() == "running" {
        return Ok("already_running");
    }
    command(&["start", uuid], 120)?;
    let observed = command(&["domstate", uuid], 30)?;
    if observed.trim() != "running" {
        return Err(invalid(format!(
            "VM start did not reach running state: {}",
            observed.trim()
        )));
    }
    Ok("started")
}

fn stop_transition(
    uuid: &str,
    command: &mut impl FnMut(&[&str], u32) -> Result<String>,
    timeout: Duration,
    poll_interval: Duration,
) -> Result<&'static str> {
    if vm_is_off(&command(&["domstate", uuid], 30)?) {
        return Ok("already_off");
    }
    command(&["shutdown", "--mode", "acpi", uuid], 30)?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if vm_is_off(&command(&["domstate", uuid], 30)?) {
            return Ok("acpi");
        }
        thread::sleep(poll_interval);
    }
    let final_state = command(&["domstate", uuid], 30)?;
    if vm_is_off(&final_state) {
        return Ok("acpi");
    }
    command(&["destroy", uuid], 30)?;
    if !vm_is_off(&command(&["domstate", uuid], 30)?) {
        return Err(invalid("VM remains active after stop"));
    }
    Ok("forced_destroy")
}

/// Lifecycle for Thot native test module behavior.
///
/// # Parameters
/// - `params`: Value consumed by this function.
/// - `action`: Value consumed by this function.
fn lifecycle(params: Vm, action: &str) -> Result<Value> {
    let (dir, owner, uuid, xml) = load_owned_vm(&params.name)?;
    let doc = roxmltree::Document::parse(&xml).map_err(|e| invalid(e.to_string()))?;
    let summary = match action {
        "libvirt/start_vm" => {
            let method = start_transition(&uuid, &mut virsh)?;
            json!({"status":"running","start_method":method,"acceleration":"kvm"})
        }
        "libvirt/stop_vm" => {
            let method = stop_transition(
                &uuid,
                &mut virsh,
                Duration::from_secs(45),
                Duration::from_secs(1),
            )?;
            json!({"status":"stopped","shutdown_method":method})
        }
        "libvirt/destroy_vm" => {
            boot::reap_attempts(&dir)?;
            if !vm_is_off(&virsh(&["domstate", &uuid], 30)?) {
                virsh(&["destroy", &uuid], 30)?;
            }
            if owner.efi {
                let nvram = doc
                    .descendants()
                    .find(|n| n.has_tag_name("nvram"))
                    .and_then(|n| n.text());
                if nvram.map(Path::new) != Some(dir.join("nvram.fd").as_path()) {
                    return Err(invalid("domain has unexpected NVRAM path"));
                }
                virsh(&["undefine", &uuid, "--nvram"], 30)?;
            } else {
                virsh(&["undefine", &uuid], 30)?;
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
/// Load owned vm for Thot native test module behavior.
///
/// # Parameters
/// - `name`: Value consumed by this function.
fn load_owned_vm(name: &str) -> Result<(PathBuf, Ownership, String, String)> {
    let dir = directory(name)?;
    if !dir.exists() {
        return Err(invalid(format!("there is no imported VM named {name}")));
    }
    if dir.canonicalize()? != dir {
        return Err(invalid("unsafe VM workspace"));
    }
    let path = dir.join("ownership.json");
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(invalid("invalid ownership manifest"));
    }
    let owner: Ownership =
        serde_json::from_str(&read_metadata(&path)?).map_err(|e| invalid(e.to_string()))?;
    if owner.domain != format!("thot-ova-{name}") {
        return Err(invalid("VM name does not match ownership manifest"));
    }
    let uuid = owner
        .uuid
        .as_deref()
        .ok_or_else(|| invalid("VM import did not produce an identity"))?
        .to_owned();
    let found = virsh(&["domuuid", &owner.domain], 30)?;
    verify_owned_uuid(&uuid, &found)?;
    let xml = virsh(&["dumpxml", &uuid], 30)?;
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
    let nvram = doc
        .descendants()
        .find(|node| node.has_tag_name("nvram"))
        .and_then(|node| node.text())
        .map(PathBuf::from);
    if owner.efi != nvram.is_some() {
        return Err(invalid(
            "domain firmware state differs from its ownership manifest",
        ));
    }
    if owner.efi {
        let expected_nvram = dir.join("nvram.fd");
        if nvram.as_ref() != Some(&expected_nvram)
            || expected_nvram.canonicalize().ok().as_ref() != Some(&expected_nvram)
        {
            return Err(invalid("domain NVRAM differs from its owned workspace"));
        }
    } else if nvram.is_some() {
        return Err(invalid("BIOS domain unexpectedly declares NVRAM"));
    }
    Ok((dir, owner, uuid, xml))
}

#[cfg(test)]
mod firmware_tests {
    use super::*;

    #[test]
    fn boot_capture_contract_declares_all_bounded_diagnostic_frames() {
        let specs = boot_output_specs().unwrap();
        let frames = specs
            .iter()
            .filter(|spec| spec.role.starts_with("diagnostic_frame_"))
            .collect::<Vec<_>>();
        assert_eq!(frames.len(), 56);
        assert_eq!(frames.last().unwrap().path, "diagnostic-frame-56.jpg");
        assert!(
            frames
                .iter()
                .all(|spec| spec.max_bytes == 512 * 1024 && !spec.required)
        );
    }

    #[test]
    fn ownership_requires_the_manifest_uuid() {
        assert!(verify_owned_uuid("uuid-a", "uuid-a\n").is_ok());
        assert!(verify_owned_uuid("uuid-a", "uuid-b").is_err());
    }

    #[test]
    fn start_transition_is_idempotent_and_checks_the_final_state() {
        let mut state = "shut off";
        let mut calls = Vec::new();
        let mut command = |args: &[&str], _timeout| {
            calls.push(args[0].to_owned());
            match args[0] {
                "domstate" => Ok(state.to_owned()),
                "start" => {
                    state = "running";
                    Ok(String::new())
                }
                _ => unreachable!(),
            }
        };
        assert_eq!(
            start_transition("owned-uuid", &mut command).unwrap(),
            "started"
        );
        assert_eq!(
            start_transition("owned-uuid", &mut command).unwrap(),
            "already_running"
        );
        assert_eq!(calls, ["domstate", "start", "domstate", "domstate"]);
    }

    #[test]
    fn start_transition_rejects_a_failed_state_change() {
        let mut command = |args: &[&str], _timeout| match args[0] {
            "domstate" => Ok("shut off".to_owned()),
            "start" => Ok(String::new()),
            _ => unreachable!(),
        };
        assert!(start_transition("owned-uuid", &mut command).is_err());
    }

    #[test]
    fn stop_transition_handles_graceful_force_and_already_off_states() {
        let mut graceful_state = "running";
        let mut graceful = |args: &[&str], _timeout| match args[0] {
            "domstate" => Ok(graceful_state.to_owned()),
            "shutdown" => {
                graceful_state = "shut off";
                Ok(String::new())
            }
            _ => unreachable!(),
        };
        assert_eq!(
            stop_transition("owned-uuid", &mut graceful, Duration::ZERO, Duration::ZERO).unwrap(),
            "acpi"
        );

        let mut forced_state = "running";
        let mut forced_calls = Vec::new();
        let mut forced = |args: &[&str], _timeout| {
            forced_calls.push(args[0].to_owned());
            match args[0] {
                "domstate" => Ok(forced_state.to_owned()),
                "shutdown" => Ok(String::new()),
                "destroy" => {
                    forced_state = "shut off";
                    Ok(String::new())
                }
                _ => unreachable!(),
            }
        };
        assert_eq!(
            stop_transition("owned-uuid", &mut forced, Duration::ZERO, Duration::ZERO).unwrap(),
            "forced_destroy"
        );
        assert_eq!(
            forced_calls,
            ["domstate", "shutdown", "domstate", "destroy", "domstate"]
        );

        let mut off = |args: &[&str], _timeout| {
            assert_eq!(args[0], "domstate");
            Ok("crashed".to_owned())
        };
        assert_eq!(
            stop_transition("owned-uuid", &mut off, Duration::ZERO, Duration::ZERO).unwrap(),
            "already_off"
        );
    }

    #[test]
    fn stop_transition_fails_when_force_destroy_does_not_stop_the_vm() {
        let mut command = |args: &[&str], _timeout| match args[0] {
            "domstate" => Ok("running".to_owned()),
            "shutdown" | "destroy" => Ok(String::new()),
            _ => unreachable!(),
        };
        assert!(
            stop_transition("owned-uuid", &mut command, Duration::ZERO, Duration::ZERO).is_err()
        );
    }

    /// Treat a read-only virtiofs mount's EROFS/EBUSY unlink result as expected.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn read_only_shared_ova_unlink_errors_are_nonfatal() {
        assert!(shared_ova_cannot_be_unlinked(
            &io::Error::from_raw_os_error(libc::EROFS)
        ));
        assert!(shared_ova_cannot_be_unlinked(
            &io::Error::from_raw_os_error(libc::EBUSY)
        ));
        assert!(!shared_ova_cannot_be_unlinked(
            &io::Error::from_raw_os_error(libc::EIO)
        ));
    }

    #[test]
    /// Resolves only a complete nonempty firmware pair for Thot native test module behavior.
    ///
    /// # Parameters
    fn resolves_only_a_complete_nonempty_firmware_pair() {
        let directory = tempfile::tempdir().unwrap();
        let code = directory.path().join("OVMF_CODE_4M.fd");
        let variables = directory.path().join("OVMF_VARS_4M.fd");
        fs::write(&code, b"code").unwrap();
        fs::write(&variables, b"vars").unwrap();
        let firmware = resolve_uefi_firmware_from(&[(code.clone(), variables.clone())]).unwrap();
        assert_eq!(firmware.code, code);
        assert_eq!(firmware.variables, variables);
        fs::remove_file(&variables).unwrap();
        assert!(matches!(
            resolve_uefi_firmware_from(&[(code, variables)]).unwrap_err(),
            Failure::Platform(message)
                if message.contains("compatible UEFI firmware code/variables pair")
        ));
    }

    /// Preserve compatible OVA EFI boot entries and reject an incompatible store.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn seeds_uefi_variables_from_a_compatible_ova_store() {
        let directory = tempfile::tempdir().unwrap();
        let code = directory.path().join("OVMF_CODE.fd");
        let template = directory.path().join("OVMF_VARS.fd");
        let source = directory.path().join("guest.nvram");
        let imported = directory.path().join("owned-nvram.fd");
        let mut template_bytes = vec![0_u8; 128];
        template_bytes[16..24].copy_from_slice(b"FVH-OVMF");
        let mut source_bytes = template_bytes.clone();
        source_bytes[80..98].copy_from_slice(b"BootOrder-Boot0000");
        fs::write(&code, b"code").unwrap();
        fs::write(&template, &template_bytes).unwrap();
        fs::write(&source, &source_bytes).unwrap();
        let firmware = UefiFirmware {
            code,
            variables: template.clone(),
        };

        assert_eq!(
            seed_uefi_variables(Some(&source), &firmware, &imported).unwrap(),
            "verified OVA NVRAM imported"
        );
        assert_eq!(fs::read(&imported).unwrap(), source_bytes);

        let fresh = directory.path().join("fresh-nvram.fd");
        assert_eq!(
            seed_uefi_variables(None, &firmware, &fresh).unwrap(),
            "fresh OVMF template"
        );
        assert_eq!(fs::read(&fresh).unwrap(), template_bytes);

        let incompatible = directory.path().join("incompatible.nvram");
        fs::write(&incompatible, vec![0_u8; 64]).unwrap();
        assert!(matches!(
            seed_uefi_variables(Some(&incompatible), &firmware, &imported),
            Err(Failure::Invalid(message))
                if message.contains("does not match the installed OVMF")
        ));
    }

    /// Delete each extracted source only after its last referenced disk conversion succeeds.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn converted_source_disk_is_removed_after_its_last_use() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first.vmdk");
        let second = directory.path().join("second.vmdk");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();
        let mut uses = HashMap::from([(first.clone(), 2), (second.clone(), 1)]);

        release_converted_source(&first, &mut uses).unwrap();
        assert!(first.exists());
        release_converted_source(&second, &mut uses).unwrap();
        assert!(!second.exists());
        release_converted_source(&first, &mut uses).unwrap();
        assert!(!first.exists());
        assert!(uses.is_empty());
    }
}
