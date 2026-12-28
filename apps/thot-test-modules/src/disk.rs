//! Native disk inventory and read-only Linux/Windows partition probes for Thot.
//! Author: Carlos; creation date unknown; last edited by Codex on 2026-12-16.

mod exit_codes;
#[path = "disk/inventory.rs"]
mod inventory;
#[path = "disk/ova.rs"]
mod ova;
mod ovf_units;
#[path = "disk/tinycore.rs"]
mod tinycore;
mod vmdk;
#[path = "disk/windows.rs"]
mod windows;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek, SeekFrom},
    num::NonZeroU32,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use thot_core::native_test::{ModuleError, Observation, TestRequest};
use thot_test_sdk::{TestContext, parameters, serve, standalone};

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
/// Main for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
fn main() -> std::process::ExitCode {
    standalone::guard(run_main)
}

fn run_main() -> std::process::ExitCode {
    if std::env::args_os().nth(1).is_some() {
        run_cli()
    } else {
        serve(run)
    }
}
/// Run for Thot native test module behavior.
///
/// # Parameters
/// - `request`: Value consumed by this function.
/// - `_`: Value consumed by this function.
fn run(request: &TestRequest, _: &mut TestContext) -> Result<Observation, ModuleError> {
    run_operation(request)
}

fn run_operation(request: &TestRequest) -> Result<Observation, ModuleError> {
    let operation = &request.operation;
    if operation == "ova/inspect_disks" {
        return inventory::inspect_ova(request);
    }
    if matches!(
        operation.as_str(),
        "libguestfs/linux_rootfs_info" | "libguestfs/windows_system_info"
    ) {
        return inspect_system(request);
    }
    let parameters: DiskParameters = parameters(request)?;
    let disk = resolve_disk(parameters)?;
    require_inspection_tools(operation, false)?;
    let objects = match storage_inventory(&disk, Instant::now() + Duration::from_secs(120))? {
        Ok(objects) => objects,
        Err(observation) => return Ok(observation),
    };
    match operation.as_str() {
        "libguestfs/disk_info" => disk_info(&disk, objects),
        "libguestfs/linux_tinycore_info" => tinycore::inspect(&disk, &objects),
        _ => Err(ModuleError::InvalidRequest {
            message: format!("unsupported disk operation {operation:?}"),
        }),
    }
}

fn run_cli() -> std::process::ExitCode {
    use std::process::ExitCode;

    let mut args = std::env::args().skip(1);
    let Some(operation) = args.next() else {
        standalone::diagnostic("invalid_invocation", "missing operation ID");
        return standalone::invalid_invocation();
    };
    let allowed: &[&str] = match operation.as_str() {
        "ova/inspect_disks" => &["ova", "imported_vm"],
        "libguestfs/disk_info" | "libguestfs/linux_tinycore_info" => &["disk_path", "disk_name"],
        "libguestfs/linux_rootfs_info" | "libguestfs/windows_system_info" => &[
            "disk_path",
            "disk_name",
            "ova",
            "imported_vm",
            "disk_id",
            "partition_number",
        ],
        _ => {
            standalone::diagnostic(
                "invalid_invocation",
                format!("unsupported operation {operation:?}"),
            );
            return standalone::invalid_invocation();
        }
    };
    let raw = match standalone::named(&args.collect::<Vec<_>>(), allowed) {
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
    let mut parameters = Map::new();
    for (name, values) in raw {
        let value = values.into_iter().next().expect("cardinality checked");
        let value = if name == "partition_number" {
            match value.parse::<u32>() {
                Ok(number) => json!(number),
                Err(_) => {
                    standalone::diagnostic(
                        "invalid_invocation",
                        "partition_number must be a positive integer",
                    );
                    return standalone::invalid_invocation();
                }
            }
        } else {
            json!(value)
        };
        parameters.insert(name, value);
    }
    let request = TestRequest {
        capture: None,
        schema_version: 1,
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
        output_dir: None,
        output_specs: Vec::new(),
    };
    match run_operation(&request) {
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
/// Require inspection tools for Thot native test module behavior.
///
/// # Parameters
/// - `operation`: Value consumed by this function.
/// - `ova_input`: Value consumed by this function.
fn require_inspection_tools(operation: &str, ova_input: bool) -> Result<(), ModuleError> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    require_inspection_tools_in_path(operation, ova_input, &path, inspection_platform_name())
}
/// Require inspection tools in path for Thot native test module behavior.
///
/// # Parameters
/// - `operation`: Value consumed by this function.
/// - `ova_input`: Value consumed by this function.
/// - `path`: Value consumed by this function.
/// - `platform`: Value consumed by this function.
fn require_inspection_tools_in_path(
    operation: &str,
    ova_input: bool,
    path: &std::ffi::OsStr,
    platform: &str,
) -> Result<(), ModuleError> {
    for tool in required_inspection_tools(operation, ova_input) {
        if !command_available_in_path(tool, path) {
            return Err(ModuleError::Infrastructure {
                message: format!(
                    "test operation `{operation}` requires `{tool}`, which is missing from the {platform} inspection guest; install the libguestfs tools during preparation"
                ),
            });
        }
    }
    Ok(())
}
/// Required inspection tools for Thot native test module behavior.
///
/// # Parameters
/// - `operation`: Value consumed by this function.
/// - `ova_input`: Value consumed by this function.
fn required_inspection_tools(operation: &str, ova_input: bool) -> Vec<&'static str> {
    let mut required = match operation {
        "ova/inspect_disks" => vec!["virt-filesystems", "virt-inspector", "guestfish"],
        "libguestfs/disk_info" => vec!["virt-filesystems"],
        "libguestfs/linux_tinycore_info" => vec!["virt-filesystems", "virt-ls", "guestfish"],
        "libguestfs/linux_rootfs_info" => vec!["virt-filesystems", "virt-inspector"],
        "libguestfs/windows_system_info" => vec!["guestfish"],
        _ => Vec::new(),
    };
    if ova_input {
        required.push("qemu-img");
        if operation != "libguestfs/windows_system_info" && !required.contains(&"guestfish") {
            required.push("guestfish");
        }
    }
    required
}
/// Command available in path for Thot native test module behavior.
///
/// # Parameters
/// - `command`: Value consumed by this function.
/// - `path`: Value consumed by this function.
fn command_available_in_path(command: &str, path: &std::ffi::OsStr) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path).any(|directory| {
        let candidate = directory.join(command);
        fs::metadata(candidate)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    })
}
/// Inspection platform name for Thot native test module behavior.
///
/// # Parameters
/// This method uses the current instance as its receiver, or accepts no explicit parameters.
fn inspection_platform_name() -> &'static str {
    let Ok(os_release) = fs::read_to_string("/etc/os-release") else {
        return "sandbox";
    };
    if os_release.lines().any(|line| line == "ID=debian") {
        "Debian"
    } else if os_release.lines().any(|line| line == "ID=alpine") {
        "Alpine"
    } else {
        "sandbox"
    }
}

struct Disk {
    path: PathBuf,
    format: &'static str,
}
/// Resolve disk for Thot native test module behavior.
///
/// # Parameters
/// - `parameters`: Value consumed by this function.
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
/// Image args for Thot native test module behavior.
///
/// # Parameters
/// - `disk`: Value consumed by this function.
fn image_args(disk: &Disk) -> [String; 3] {
    [
        format!("--format={}", disk.format),
        "-a".into(),
        disk.path.display().to_string(),
    ]
}
/// Qemu virtual size for Thot native test module behavior.
///
/// # Parameters
/// - `path`: Value consumed by this function.
fn qemu_virtual_size(path: &Path) -> Result<u64, ModuleError> {
    let output = std::process::Command::new("qemu-img")
        .args([
            "info",
            "--output=json",
            path.to_str().ok_or_else(|| ModuleError::InvalidRequest {
                message: "invalid imported disk path encoding".into(),
            })?,
        ])
        .output()
        .map_err(|e| ModuleError::Infrastructure {
            message: format!("cannot inspect imported QCOW2: {e}"),
        })?;
    if !output.status.success() {
        return Err(ModuleError::Infrastructure {
            message: format!(
                "qemu-img info failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ),
        });
    }
    serde_json::from_slice::<Value>(&output.stdout)
        .ok()
        .and_then(|v| v["virtual-size"].as_u64())
        .ok_or_else(|| ModuleError::Infrastructure {
            message: "qemu-img returned no virtual disk size".into(),
        })
}
/// Storage inventory for Thot native test module behavior.
///
/// # Parameters
/// - `disk`: Value consumed by this function.
/// - `deadline`: Value consumed by this function.
fn storage_inventory(
    disk: &Disk,
    deadline: Instant,
) -> Result<Result<Vec<Value>, Observation>, ModuleError> {
    storage_objects(image_args(disk).into_iter(), deadline)
}
/// Storage objects for Thot native test module behavior.
///
/// # Parameters
/// - `images`: Value consumed by this function.
/// - `deadline`: Value consumed by this function.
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SystemParameters {
    disk_path: Option<PathBuf>,
    disk_name: Option<String>,
    ova: Option<PathBuf>,
    imported_vm: Option<String>,
    disk_id: Option<String>,
    partition_number: Option<NonZeroU32>,
}

enum ImageSource {
    Standalone(Disk),
    Ova {
        disk: Disk,
        archive: Box<ova::ExtractedOva>,
        disk_index: usize,
        extraction_ms: u128,
    },
}

impl ImageSource {
    /// Disk for Thot native test module behavior.
    ///
    /// # Parameters
    fn disk(&self) -> &Disk {
        match self {
            Self::Standalone(disk) | Self::Ova { disk, .. } => disk,
        }
    }
    /// Identity for Thot native test module behavior.
    ///
    /// # Parameters
    /// This method uses the current instance as its receiver, or accepts no explicit parameters.
    fn identity(&self) -> Value {
        match self {
            Self::Standalone(disk) => {
                json!({"disk_name": disk.path.file_name().map(|name| name.to_string_lossy()), "format": disk.format})
            }
            Self::Ova {
                archive,
                disk_index,
                extraction_ms,
                ..
            } => {
                let disk = &archive.disks[*disk_index];
                json!({"ova_sha256": archive.sha256, "disk_id": disk.disk_id, "member": disk.member,
                    "format": disk.format, "virtual_size_bytes": disk.virtual_bytes,
                    "extraction_and_validation_ms": extraction_ms})
            }
        }
    }
}

enum SystemInput {
    Standalone(DiskParameters, Option<NonZeroU32>),
    Ova(PathBuf, String, NonZeroU32),
    Imported(String, String, NonZeroU32),
}

impl SystemParameters {
    /// Input for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `windows`: Value consumed by this function.
    fn input(self, windows: bool) -> Result<SystemInput, ModuleError> {
        match (
            self.disk_path,
            self.ova,
            self.imported_vm,
            self.disk_id,
            self.partition_number,
        ) {
            (Some(disk_path), None, None, None, partition) if !windows || partition.is_some() => {
                Ok(SystemInput::Standalone(
                    DiskParameters {
                        disk_path,
                        disk_name: self.disk_name,
                    },
                    partition,
                ))
            }
            (None, Some(ova), None, Some(id), Some(partition))
                if self.disk_name.is_none() && ova::safe_name(&id) =>
            {
                Ok(SystemInput::Ova(ova, id, partition))
            }
            (None, None, Some(vm), Some(id), Some(partition))
                if self.disk_name.is_none() && ova::safe_name(&vm) && ova::safe_name(&id) =>
            {
                Ok(SystemInput::Imported(vm, id, partition))
            }
            _ => invalid(
                "supply disk_path, ova with disk_id, or imported_vm with disk_id; Windows also requires partition_number",
            ),
        }
    }
}
/// Inspect system for Thot native test module behavior.
///
/// # Parameters
/// - `request`: Value consumed by this function.
fn inspect_system(request: &TestRequest) -> Result<Observation, ModuleError> {
    let windows = request.operation == "libguestfs/windows_system_info";
    let args: SystemParameters = parameters(request)?;
    let (source, partition) = match args.input(windows)? {
        SystemInput::Standalone(disk, partition) => {
            let disk = resolve_disk(disk)?;
            require_inspection_tools(&request.operation, false)?;
            (ImageSource::Standalone(disk), partition)
        }
        SystemInput::Ova(path, id, partition) => {
            require_inspection_tools(&request.operation, true)?;
            let start = Instant::now();
            let archive = match ova::open_ova(&path, &ova::scratch_parent()) {
                Ok(archive) => archive,
                Err(ova::OvaError::Invalid(stderr)) => {
                    return Ok(Observation {
                        exit_code: 1,
                        stderr,
                        stdout: String::new(),
                    });
                }
                Err(ova::OvaError::Platform(message)) => {
                    return Err(ModuleError::Infrastructure { message });
                }
            };
            let Some(disk_index) = archive.disks.iter().position(|disk| disk.disk_id == id) else {
                return invalid("disk_id is absent from the validated OVF");
            };
            let disk = &archive.disks[disk_index];
            let disk = Disk {
                path: disk.path.clone(),
                format: disk.format,
            };
            (
                ImageSource::Ova {
                    disk,
                    archive: Box::new(archive),
                    disk_index,
                    extraction_ms: start.elapsed().as_millis(),
                },
                Some(partition),
            )
        }
        SystemInput::Imported(vm, id, partition) => {
            require_inspection_tools(&request.operation, false)?;
            let (paths, ids) = inventory::imported_disks(&vm)?;
            let Some(index) = ids.iter().position(|candidate| candidate == &id) else {
                return invalid("disk_id is absent from imported VM manifest");
            };
            (
                ImageSource::Standalone(Disk {
                    path: paths[index].clone(),
                    format: "qcow2",
                }),
                Some(partition),
            )
        }
    };
    let Some(partition) = partition else {
        let disk = source.disk();
        let objects = match storage_inventory(disk, Instant::now() + Duration::from_secs(120))? {
            Ok(objects) => objects,
            Err(observation) => return Ok(observation),
        };
        return rootfs_info(disk, objects);
    };
    let deadline = Instant::now() + Duration::from_secs(300);
    let result = if windows {
        windows::windows_system_info(&source, partition, deadline)?
    } else {
        linux_partition_info(&source, partition, deadline)?
    };
    Ok(success(result))
}

// Keep the appliance alive while resolving partition and registry handles. Only
// the numeric listener PID is parsed, and every command is passed as arguments.
struct ReadOnlyFish {
    remote: String,
    deadline: Instant,
    diagnostics: tempfile::NamedTempFile,
}

struct FishOutput {
    ok: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl ReadOnlyFish {
    /// Open for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `disk`: Value consumed by this function.
    /// - `deadline`: Value consumed by this function.
    fn open(disk: &Disk, deadline: Instant) -> Result<Self, ModuleError> {
        let seconds = deadline.saturating_duration_since(Instant::now()).as_secs();
        if seconds == 0 {
            return Err(fish_error("start listener: deadline exhausted", b""));
        }
        // A pipe for stderr would stay open until the listener itself exits.
        let diagnostics = tempfile::NamedTempFile::new().map_err(fish_io_error)?;
        let stderr = diagnostics.as_file().try_clone().map_err(fish_io_error)?;
        let output = std::process::Command::new("timeout")
            .args([
                "-k",
                "5",
                &seconds.to_string(),
                "guestfish",
                "--listen",
                "--ro",
            ])
            .args(image_args(disk))
            .stderr(stderr)
            .output()
            .map_err(|error| fish_error("start listener", error.to_string().as_bytes()))?;
        if !output.status.success() {
            return Err(fish_error(
                "start listener",
                output.status.to_string().as_bytes(),
            ));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let pid = text
            .trim()
            .strip_prefix("GUESTFISH_PID=")
            .and_then(|value| value.split_once(';'))
            .and_then(|(pid, _)| pid.parse::<u32>().ok())
            .filter(|pid| *pid > 1)
            .ok_or_else(|| fish_error("start listener", &output.stderr))?;
        let fish = Self {
            remote: format!("--remote={pid}"),
            deadline,
            diagnostics,
        };
        match fish.command(&["run"], false)? {
            output if output.ok => Ok(fish),
            output => Err(if images_are_readable(&image_args(disk)) {
                fish_error("run", &output.stderr)
            } else {
                unreadable(format!(
                    "guestfish run failed: {}",
                    tool_text(&output.stderr)
                ))
            }),
        }
    }
    /// Command for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `args`: Value consumed by this function.
    /// - `optional`: Value consumed by this function.
    fn command(&self, args: &[&str], optional: bool) -> Result<FishOutput, ModuleError> {
        let mut diagnostics = self.diagnostics.as_file();
        diagnostics.set_len(0).map_err(fish_io_error)?;
        diagnostics
            .seek(SeekFrom::Start(0))
            .map_err(fish_io_error)?;
        // An ordinary failing remote command shuts down the socket server.
        // For optional commands, retain the server and read its diagnostics.
        let command = if optional {
            format!("-{}", args[0])
        } else {
            args[0].to_owned()
        };
        let argv = [self.remote.clone(), "--".into(), command]
            .into_iter()
            .chain(args[1..].iter().map(|arg| (*arg).into()))
            .collect::<Vec<_>>();
        let output = run_tool_until("guestfish", &argv, self.deadline)?;
        let mut stderr = output.stderr;
        self.diagnostics
            .reopen()
            .map_err(fish_io_error)?
            .take(8192)
            .read_to_end(&mut stderr)
            .map_err(fish_io_error)?;
        if optional && !output.status.success() {
            return Err(fish_error(args[0], &stderr));
        }
        let ok = output.status.success() && (!optional || stderr.is_empty());
        Ok(FishOutput {
            ok,
            stdout: output.stdout,
            stderr,
        })
    }
    /// Call for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `args`: Value consumed by this function.
    fn call(&self, args: &[&str]) -> Result<FishOutput, ModuleError> {
        self.command(args, true)
    }
    /// Required for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `args`: Value consumed by this function.
    fn required(&self, args: &[&str]) -> Result<String, ModuleError> {
        let output = self.command(args, false)?;
        if !output.ok {
            return Err(unreadable(format!(
                "guestfish {} failed: {}",
                args[0],
                tool_text(&output.stderr)
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
    /// Optional for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `args`: Value consumed by this function.
    fn optional(&self, args: &[&str]) -> Result<Option<String>, ModuleError> {
        let output = self.call(args)?;
        Ok(output
            .ok
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .filter(|text| !text.is_empty()))
    }
    /// File for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `path`: Value consumed by this function.
    fn file(&self, path: &str) -> Result<Option<String>, ModuleError> {
        const MAX_TEXT_BYTES: u64 = 32 * 1024;
        if !self.exists("is-file", path)? {
            return Ok(None);
        }
        let size = self
            .optional(&["filesize", path])?
            .and_then(|text| text.parse::<u64>().ok());
        if !size.is_some_and(|size| size <= MAX_TEXT_BYTES) {
            return Ok(None);
        }
        self.optional(&["cat", path])
    }
    /// Exists for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `kind`: Value consumed by this function.
    /// - `path`: Value consumed by this function.
    fn exists(&self, kind: &str, path: &str) -> Result<bool, ModuleError> {
        Ok(self.optional(&[kind, path])?.as_deref() == Some("true"))
    }
    /// Selected partition for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `number`: Value consumed by this function.
    fn selected_partition(&self, number: NonZeroU32) -> Result<Value, ModuleError> {
        let devices = self.required(&["list-devices"])?;
        let devices: Vec<_> = devices.lines().collect();
        let [device] = devices.as_slice() else {
            return Err(fish_error("expected one attached disk", b""));
        };
        let partitions = self.required(&["list-partitions"])?;
        let mut selected = None;
        for path in partitions.lines().take(256) {
            let mapped = self.required(&["part-to-partnum", path])?;
            if mapped.trim().parse::<NonZeroU32>().ok() == Some(number) {
                selected = Some(path);
                break;
            }
        }
        let Some(path) = selected else {
            return invalid(
                "partition_number is absent from the appliance partition map or exceeds the supported map size",
            );
        };
        let scheme = self.optional(&["part-get-parttype", device])?;
        let number_arg = number.to_string();
        let (guid, uuid) = if scheme.as_deref() == Some("gpt") {
            (
                self.optional(&["part-get-gpt-type", device, &number_arg])?,
                self.optional(&["part-get-gpt-guid", device, &number_arg])?,
            )
        } else {
            (None, None)
        };
        let size = self
            .optional(&["blockdev-getsize64", path])?
            .and_then(|text| text.parse::<u64>().ok());
        Ok(json!({
            "partition_number": number, "device": path, "disk_device": device,
            "partition_scheme": scheme, "gpt_type_guid": guid, "partition_uuid": uuid,
            "size_bytes": size,
            "filesystem_type": self.optional(&["vfs-type", path])?,
            "filesystem_uuid": self.optional(&["vfs-uuid", path])?,
            "filesystem_label": self.optional(&["vfs-label", path])?,
        }))
    }
    /// Roots on for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `device`: Value consumed by this function.
    fn roots_on(&self, device: &str) -> Result<(Vec<String>, bool), ModuleError> {
        let output = self.call(&["inspect-os"])?;
        if !output.ok {
            return Ok((Vec::new(), false));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let roots = text
            .lines()
            .filter(|root| inspector_device(root).0 == device)
            .map(str::to_owned)
            .collect();
        Ok((roots, true))
    }
}

impl Drop for ReadOnlyFish {
    /// Drop for Thot native test module behavior.
    ///
    /// # Parameters
    fn drop(&mut self) {
        let _ = ova::bounded_output("guestfish", &[&self.remote, "exit"], 5);
    }
}
/// Inspector device for Thot native test module behavior.
///
/// # Parameters
/// - `root`: Value consumed by this function.
fn inspector_device(root: &str) -> (&str, Option<&str>) {
    if let Some(device_path) = root.strip_prefix("btrfsvol:")
        && let Some(delimiter) = device_path
            .strip_prefix("/dev/")
            .and_then(|path| path.find('/'))
    {
        let delimiter = delimiter + "/dev/".len();
        let (device, path) = device_path.split_at(delimiter);
        return (device, Some(path.trim_start_matches('/')));
    }
    (root, None)
}
/// Fish io error for Thot native test module behavior.
///
/// # Parameters
/// - `error`: Value consumed by this function.
fn fish_io_error(error: std::io::Error) -> ModuleError {
    fish_error("diagnostics", error.to_string().as_bytes())
}
/// Fish error for Thot native test module behavior.
///
/// # Parameters
/// - `command`: Value consumed by this function.
/// - `stderr`: Value consumed by this function.
fn fish_error(command: &str, stderr: &[u8]) -> ModuleError {
    ModuleError::Infrastructure {
        message: format!("guestfish {command} failed: {}", tool_text(stderr)),
    }
}

/// Keep the start of the error text of a tool.
fn tool_text(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr).chars().take(1024).collect()
}

/// Failure caused by the content of the submission, not by the environment.
fn unreadable(message: impl std::fmt::Display) -> ModuleError {
    ModuleError::Infrastructure {
        message: format!("{}{message}", exit_codes::UNREADABLE),
    }
}

/// Tell whether every disk image in the arguments of a libguestfs tool can be opened.
///
/// When the tool cannot start, this separates a damaged image from a guest without enough
/// resources. Without an answer, the student is not blamed.
fn images_are_readable(args: &[String]) -> bool {
    let formats = args
        .iter()
        .filter_map(|argument| argument.strip_prefix("--format="));
    let paths = args
        .windows(2)
        .filter(|pair| pair[0] == "-a")
        .map(|pair| pair[1].as_str());
    formats.zip(paths).all(|(format, path)| {
        ova::bounded_output("qemu-img", &["info", "-f", format, path], 30)
            .map_or(true, |output| output.status.code() != Some(1))
    })
}
/// Mount diagnostic for Thot native test module behavior.
///
/// # Parameters
/// - `stderr`: Value consumed by this function.
fn mount_diagnostic(stderr: &[u8]) -> String {
    let details: String = String::from_utf8_lossy(stderr).chars().take(512).collect();
    format!(
        "cannot mount selected filesystem read-only: {}",
        details.trim()
    )
}
/// Encrypted for Thot native test module behavior.
///
/// # Parameters
/// - `partition`: Value consumed by this function.
fn encrypted(partition: &Value) -> bool {
    partition["filesystem_type"]
        .as_str()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("bitlocker") || kind == "crypto_LUKS")
}
/// Linux partition info for Thot native test module behavior.
///
/// # Parameters
/// - `image`: Value consumed by this function.
/// - `number`: Value consumed by this function.
/// - `deadline`: Value consumed by this function.
fn linux_partition_info(
    image: &ImageSource,
    number: NonZeroU32,
    deadline: Instant,
) -> Result<Value, ModuleError> {
    let fish = ReadOnlyFish::open(image.disk(), deadline)?;
    let partition = fish.selected_partition(number)?;
    let device = partition["device"].as_str().expect("selected device");
    let mut observation =
        json!({"schema_version": 1, "image": image.identity(), "partition": partition});
    if encrypted(&partition) {
        observation["status"] = json!("encrypted");
        return Ok(observation);
    }
    let (roots, inspected) = fish.roots_on(device)?;
    observation["inspector_available"] = json!(inspected);
    observation["inspector_roots"] = json!(roots);
    let filesystems = if partition["filesystem_type"] == "btrfs" {
        let mount = fish.call(&["mount-options", "ro,subvolid=5", device, "/"])?;
        if !mount.ok {
            observation["status"] = json!("mount_failed");
            observation["diagnostic"] = json!(mount_diagnostic(&mount.stderr));
            return Ok(observation);
        }
        let subvolumes = fish.call(&["btrfs-subvolume-list", "/"])?;
        let default = fish
            .optional(&["btrfs-subvolume-get-default", "/"])?
            .and_then(|id| id.parse::<u64>().ok());
        fish.required(&["umount-all"])?;
        let parsed = parse_subvolumes(&String::from_utf8_lossy(&subvolumes.stdout));
        let Some(volumes) = parsed.filter(|volumes| subvolumes.ok && volumes.len() <= 32) else {
            observation["status"] = json!("discovery_incomplete");
            observation["diagnostic"] =
                json!("Btrfs subvolume discovery exceeded its limit or is unavailable");
            return Ok(observation);
        };
        let volumes = std::iter::once((Some(5), None))
            .chain(volumes.into_iter().map(|(id, path)| (Some(id), Some(path))))
            .collect::<Vec<_>>();
        (volumes, default)
    } else {
        (vec![(None, None)], None)
    };
    let (filesystems, default_subvolume) = filesystems;
    let mut candidates = Vec::new();
    let mut selected_mount = None;
    let mut failed_mounts = 0;
    let mut diagnostic = None;
    for (subvol_id, subvolume) in filesystems {
        let options = linux_mount_options(subvol_id);
        let mounted = fish.call(&["mount-options", &options, device, "/"])?;
        if !mounted.ok {
            failed_mounts += 1;
            diagnostic.get_or_insert_with(|| mount_diagnostic(&mounted.stderr));
            continue;
        }
        let root = subvolume.as_ref().map_or_else(
            || device.to_owned(),
            |path| format!("btrfsvol:{device}/{path}"),
        );
        let inspector_root = roots
            .iter()
            .find(|root| {
                let (_, path) = inspector_device(root);
                match path {
                    Some(path) => subvolume.as_deref() == Some(path),
                    None => subvol_id.is_none() || subvol_id == default_subvolume,
                }
            })
            .map(String::as_str);
        let inspector_linux = if let Some(root) = inspector_root {
            fish.optional(&["inspect-get-type", root])?.as_deref() == Some("linux")
        } else {
            false
        };
        let release = match fish.file("/etc/os-release")? {
            Some(release) => Some(release),
            None => fish.file("/usr/lib/os-release")?,
        };
        let alpine_release = fish.file("/etc/alpine-release")?;
        let arch_db = fish.exists("is-dir", "/var/lib/pacman/local")?;
        let apk_db = fish.exists("is-file", "/lib/apk/db/installed")?;
        let os_release = release.as_deref().map(parse_os_release);
        let has_id = os_release
            .as_ref()
            .is_some_and(|release| release.contains_key("ID"));
        if inspector_linux || has_id || alpine_release.is_some() && apk_db || arch_db {
            candidates.push(json!({"root": root, "subvolume": subvolume, "subvolume_id": subvol_id,
                "os_release": os_release, "alpine_release": alpine_release.filter(|text| text.len() <= 256),
                "pacman_database": arch_db, "apk_database": apk_db,
            }));
            selected_mount = Some((
                options,
                inspector_root
                    .filter(|_| inspector_linux)
                    .map(str::to_owned),
            ));
        }
        fish.required(&["umount-all"])?;
    }
    observation["status"] = json!(match (candidates.len(), failed_mounts) {
        (0, n) if n > 0 => "mount_failed",
        (0, _) => "no_linux_markers",
        (1, 0) => "identified",
        (1, _) => "discovery_incomplete",
        _ => "ambiguous",
    });
    if let Some(diagnostic) = diagnostic {
        observation["diagnostic"] = json!(diagnostic);
    }
    if let [candidate] = candidates.as_slice()
        && failed_mounts == 0
        && let Some((options, inspector_root)) = selected_mount
    {
        let mut selected = candidate.clone();
        let mounted = fish.call(&["mount-options", &options, device, "/"])?;
        if mounted.ok {
            selected["fstab"] = json!(fish.file("/etc/fstab")?.as_deref().map(parse_fstab));
            selected["arch_release"] = json!(
                fish.file("/etc/arch-release")?
                    .filter(|text| text.len() <= 256)
            );
            if let Some(root) = inspector_root {
                let mountpoints = fish.optional(&["inspect-get-mountpoints", &root])?;
                selected["inspector_mountpoints"] =
                    json!(mountpoints.as_deref().map(parse_mountpoints));
                for (field, command) in [
                    ("distro", "inspect-get-distro"),
                    ("architecture", "inspect-get-arch"),
                    ("product_name", "inspect-get-product-name"),
                ] {
                    selected[field] = json!(
                        fish.optional(&[command, &root])?
                            .filter(|text| text.len() <= 256)
                    );
                }
            }
        } else {
            observation["status"] = json!("mount_failed");
            observation["diagnostic"] = json!(mount_diagnostic(&mounted.stderr));
        }
        observation["selected_root"] = selected;
    }
    observation["failed_mounts"] = json!(failed_mounts);
    observation["root_candidates"] = json!(candidates);
    Ok(observation)
}
/// Linux mount options for Thot native test module behavior.
///
/// # Parameters
/// - `subvolume_id`: Value consumed by this function.
fn linux_mount_options(subvolume_id: Option<u64>) -> String {
    subvolume_id.map_or_else(|| "ro".to_owned(), |id| format!("ro,subvolid={id}"))
}
/// Parse subvolumes for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value consumed by this function.
fn parse_subvolumes(text: &str) -> Option<Vec<(u64, String)>> {
    let mut volumes = Vec::new();
    let mut id = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("btrfssubvolume_id: ") {
            id = value.parse::<u64>().ok().filter(|id| *id > 5);
        }
        if let Some(path) = line.strip_prefix("btrfssubvolume_path: ") {
            let path = path.trim_start_matches("<FS_TREE>/");
            if path.is_empty() || path.len() > 512 {
                return None;
            }
            volumes.push((id.take()?, path.to_owned()));
        }
    }
    let count = text.lines().filter(|line| line.starts_with('[')).count();
    (volumes.len() == count && (count > 0 || text.trim().is_empty())).then_some(volumes)
}
/// Parse mountpoints for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value consumed by this function.
fn parse_mountpoints(text: &str) -> Map<String, Value> {
    text.lines()
        .filter_map(|line| {
            let (target, device) = line.split_once(": ")?;
            Some((target.to_owned(), json!(device)))
        })
        .take(64)
        .collect()
}
/// Parse os release for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value consumed by this function.
fn parse_os_release(text: &str) -> Map<String, Value> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            if !matches!(key, "ID" | "ID_LIKE" | "VERSION_ID" | "PRETTY_NAME") {
                return None;
            }
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(value);
            (!value.is_empty() && value.len() <= 256).then(|| (key.to_owned(), json!(value)))
        })
        .collect()
}
/// Parse fstab for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value consumed by this function.
fn parse_fstab(text: &str) -> Vec<Value> {
    text.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        let source = fields.next().filter(|field| !field.starts_with('#'))?;
        let target = fields.next()?;
        let fs = fields.next()?;
        let options = fields.next()?;
        Some(json!({"source": source, "mountpoint": target, "filesystem_type": fs, "options": options}))
    }).take(128).collect()
}
/// Disk info for Thot native test module behavior.
///
/// # Parameters
/// - `disk`: Value consumed by this function.
/// - `objects`: Value consumed by this function.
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
/// Rootfs info for Thot native test module behavior.
///
/// # Parameters
/// - `disk`: Value consumed by this function.
/// - `objects`: Value consumed by this function.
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
/// Guest accounts for Thot native test module behavior.
///
/// # Parameters
/// - `disk`: Value consumed by this function.
/// - `guest_path`: Value consumed by this function.
/// - `groups`: Value consumed by this function.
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
/// Parse accounts for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value consumed by this function.
/// - `groups`: Value consumed by this function.
fn parse_accounts(text: &str, groups: bool) -> Vec<Value> {
    text.lines().filter_map(|line| { let f=line.split(':').collect::<Vec<_>>(); if groups && f.len()>=4 { Some(json!({"group":f[0],"gid":f[2].parse::<u32>().ok(),"members":f[3].split(',').filter(|v| !v.is_empty()).collect::<Vec<_>>() })) } else if !groups && f.len()>=7 { Some(json!({"username":f[0],"uid":f[2].parse::<u32>().ok(),"gid":f[3].parse::<u32>().ok(),"home":f[5],"shell":f[6]})) } else { None } }).collect()
}
/// Run tool for Thot native test module behavior.
///
/// # Parameters
/// - `tool`: Value consumed by this function.
/// - `args`: Value consumed by this function.
fn run_tool(tool: &str, args: &[String]) -> Result<std::process::Output, ModuleError> {
    run_tool_until(tool, args, Instant::now() + Duration::from_secs(120))
}
/// Run tool until for Thot native test module behavior.
///
/// # Parameters
/// - `tool`: Value consumed by this function.
/// - `args`: Value consumed by this function.
/// - `deadline`: Value consumed by this function.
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
    if matches!(output.status.code(), Some(126 | 127)) {
        return Err(infrastructure(format!(
            "required inspection command `{tool}` could not be executed: {}",
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(1000)
                .collect::<String>()
        )));
    }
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
    if !output.status.success()
        && String::from_utf8_lossy(&output.stderr).contains("guestfs_launch")
        && images_are_readable(args)
    {
        return Err(infrastructure(format!(
            "{tool} could not start its inspection appliance: {}",
            tool_text(&output.stderr)
        )));
    }
    Ok(output)
}
/// Parse filesystems csv for Thot native test module behavior.
///
/// # Parameters
/// - `output`: Value consumed by this function.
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
/// Parse usage csv for Thot native test module behavior.
///
/// # Parameters
/// - `output`: Value consumed by this function.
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
/// Parse csv for Thot native test module behavior.
///
/// # Parameters
/// - `input`: Value consumed by this function.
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
/// Success for Thot native test module behavior.
///
/// # Parameters
/// - `observation`: Value consumed by this function.
fn success(observation: Value) -> Observation {
    Observation {
        exit_code: 0,
        stdout: serde_json::to_string(&observation).unwrap_or_default(),
        stderr: String::new(),
    }
}

fn invalid<T>(message: impl Into<String>) -> Result<T, ModuleError> {
    Err(ModuleError::InvalidRequest {
        message: message.into(),
    })
}

#[cfg(test)]
mod targeted_tests {
    use super::*;

    /// Ensure inventory observations are emitted as complete JSON objects.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn inventory_observation_stdout_is_json() {
        let expected = json!({
            "schema_version": 1,
            "disks": [{"disk_id": "disk1", "partition_scheme": "gpt"}],
            "partitions": []
        });
        let observation = success(expected.clone());
        let decoded: Value = serde_json::from_str(&observation.stdout).unwrap();

        assert_eq!(decoded, expected);
    }

    #[test]
    /// Enforces partition and input mode requirements for Thot native test module behavior.
    ///
    /// # Parameters
    fn enforces_partition_and_input_mode_requirements() {
        let input = |value| serde_json::from_value::<SystemParameters>(value).unwrap();
        assert!(matches!(
            input(json!({"disk_path":"/work/fixture.vdi"})).input(false),
            Ok(SystemInput::Standalone(_, None))
        ));
        assert!(
            input(json!({"disk_path":"/work/fixture.vdi"}))
                .input(true)
                .is_err()
        );
        assert!(
            input(json!({"ova":"/work/a.ova","disk_id":"disk1"}))
                .input(false)
                .is_err()
        );
        assert!(
            input(json!({"ova":"/work/a.ova","partition_number":2}))
                .input(false)
                .is_err()
        );
        assert!(input(json!({"disk_path":"/work/a.vdi","ova":"/work/a.ova","disk_id":"disk1","partition_number":2})).input(true).is_err());
        assert!(
            serde_json::from_value::<SystemParameters>(
                json!({"disk_path":"/work/a.vdi","partition_number":0})
            )
            .is_err()
        );
        assert!(matches!(
            input(json!({"ova":"/work/a.ova","disk_id":"disk1","partition_number":2})).input(true),
            Ok(SystemInput::Ova(_, _, number)) if number.get() == 2
        ));
    }

    #[test]
    /// Parses btrfs subvolume ids and paths from the appliance for Thot native test module behavior.
    ///
    /// # Parameters
    fn parses_btrfs_subvolume_ids_and_paths_from_the_appliance() {
        let listing = "[0] = {\n  btrfssubvolume_id: 256\n  btrfssubvolume_top_level_id: 5\n  btrfssubvolume_path: @arch\n}\n[1] = {\n  btrfssubvolume_id: 257\n  btrfssubvolume_top_level_id: 256\n  btrfssubvolume_path: @arch/snapshots/old root\n}\n";
        assert_eq!(
            parse_subvolumes(listing).unwrap(),
            [
                (256, "@arch".into()),
                (257, "@arch/snapshots/old root".into())
            ]
        );
        assert!(parse_subvolumes("[0] = {\n btrfssubvolume_id: 256\n}").is_none());
        assert_eq!(parse_subvolumes("").unwrap(), []);
    }

    #[test]
    /// Keeps fstab label and mount options in configuration evidence for Thot native test module behavior.
    ///
    /// # Parameters
    fn keeps_fstab_label_and_mount_options_in_configuration_evidence() {
        let entries = parse_fstab(
            "# Example\nUUID=1234 / btrfs defaults,subvol=@ 0 1\nLABEL=DADES /mnt/shared\\040disk ntfs noauto,uid=1000 0 0\n",
        );
        assert_eq!(entries[0]["source"], "UUID=1234");
        assert_eq!(entries[1]["source"], "LABEL=DADES");
        assert_eq!(entries[1]["mountpoint"], "/mnt/shared\\040disk");
        assert_eq!(entries[1]["options"], "noauto,uid=1000");
        assert_eq!(
            parse_os_release("ID='arch'\nPRETTY_NAME=\"Arch Linux\"\nOTHER=ignored")["ID"],
            "arch"
        );
    }

    #[test]
    /// Inspection dependencies follow the operation and input format for Thot native test module behavior.
    ///
    /// # Parameters
    fn inspection_dependencies_follow_the_operation_and_input_format() {
        assert_eq!(
            required_inspection_tools("libguestfs/disk_info", false),
            ["virt-filesystems"]
        );
        assert_eq!(
            required_inspection_tools("ova/inspect_disks", true),
            [
                "virt-filesystems",
                "virt-inspector",
                "guestfish",
                "qemu-img"
            ]
        );
        assert_eq!(
            required_inspection_tools("libguestfs/windows_system_info", true),
            ["guestfish", "qemu-img"]
        );
        assert!(
            required_inspection_tools("libguestfs/disk_info", false)
                .iter()
                .all(|tool| !["virt-df", "virt-cat"].contains(tool))
        );
    }

    #[test]
    /// Missing required inspection tool is platform infrastructure for Thot native test module behavior.
    ///
    /// # Parameters
    fn missing_required_inspection_tool_is_platform_infrastructure() {
        let error = require_inspection_tools_in_path(
            "libguestfs/disk_info",
            false,
            std::ffi::OsStr::new(""),
            "Alpine",
        )
        .unwrap_err();
        assert!(matches!(error, ModuleError::Infrastructure { message }
            if message.contains("requires `virt-filesystems`")
                && message.contains("Alpine inspection guest")));
    }
}
