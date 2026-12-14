//! Cold-start boot capture and bounded framebuffer diagnostics for Thot's libvirt test module.
//! Author: Carlos; creation date unknown; last edited 2026-12-14.

use super::{
    Failure, Ownership, Result, invalid, load_owned_vm, path_str, quote, read_metadata,
    require_space, safe_name, tool, virsh,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    ffi::CString,
    fs,
    io::Read,
    os::unix::ffi::OsStrExt,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use thot_core::native_test::{ModuleError, Observation, TestRequest};
use thot_test_sdk::TestContext;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BootCaptureParams {
    name: String,
    #[serde(default = "yes")]
    boot_capture: bool,
    #[serde(default)]
    boot_option: Option<u32>,
    #[serde(default = "default_detection_timeout")]
    detection_timeout_ms: u64,
    #[serde(default = "default_capture_interval")]
    capture_interval_ms: u64,
    #[serde(default = "default_diagnostic_frame_count")]
    diagnostic_frame_count: u32,
    #[serde(default = "default_delay")]
    time_to_capture_ms: u64,
}

const MAX_DIAGNOSTIC_FRAMES: u32 = 56;
const DIAGNOSTIC_FRAME_MAX_BYTES: u64 = 512 * 1024;
/// Yes for Thot native test module behavior.
///
/// # Parameters
/// This function takes no explicit parameters.
fn yes() -> bool {
    true
}
/// Default delay for Thot native test module behavior.
///
/// # Parameters
/// This function takes no explicit parameters.
fn default_delay() -> u64 {
    60_000
}
/// Default detection timeout for Thot native test module behavior.
///
/// # Parameters
/// This function takes no explicit parameters.
fn default_detection_timeout() -> u64 {
    60_000
}
/// Default capture interval for Thot native test module behavior.
///
/// # Parameters
/// This function takes no explicit parameters.
fn default_capture_interval() -> u64 {
    400
}
/// Default diagnostic frame count for Thot native test module behavior.
///
/// # Parameters
/// This function takes no explicit parameters.
fn default_diagnostic_frame_count() -> u32 {
    16
}
/// Valid capture interval for Thot native test module behavior.
///
/// # Parameters
/// - `interval_ms`: Value used by this operation.
fn valid_capture_interval(interval_ms: u64) -> bool {
    (100..=2_000).contains(&interval_ms)
}
/// Valid diagnostic frame count for Thot native test module behavior.
///
/// # Parameters
/// - `count`: Value used by this operation.
fn valid_diagnostic_frame_count(count: u32) -> bool {
    count <= MAX_DIAGNOSTIC_FRAMES
}
/// Valid capture delay for Thot native test module behavior.
///
/// # Parameters
/// - `delay_ms`: Value used by this operation.
fn valid_capture_delay(delay_ms: u64) -> bool {
    delay_ms <= 150_000
}
/// Requested keys for Thot native test module behavior.
///
/// # Parameters
/// - `position`: Value used by this operation.
fn requested_keys(position: u32) -> Vec<&'static str> {
    let mut keys = vec!["KEY_DOWN"; position.saturating_sub(1) as usize];
    keys.push("KEY_ENTER");
    keys
}
/// Ordinal is visible for Thot native test module behavior.
///
/// # Parameters
/// - `count`: Value used by this operation.
/// - `position`: Value used by this operation.
fn ordinal_is_visible(count: usize, position: u32) -> bool {
    position > 0 && count >= position as usize
}

fn select_menu_position<F, C>(
    position: u32,
    began: Instant,
    mut send_key: F,
    mut capture_highlight: C,
) -> Result<(Vec<Value>, bool)>
where
    F: FnMut(&str) -> Result<()>,
    C: FnMut() -> bool,
{
    let mut events = Vec::new();
    let mut selected_frame = false;
    for key in requested_keys(position) {
        if key == "KEY_ENTER" {
            selected_frame = capture_highlight();
        }
        send_key(key)?;
        events.push(json!({
            "key":key.to_ascii_lowercase(),
            "elapsed_ms":began.elapsed().as_millis()
        }));
        if key == "KEY_DOWN" {
            thread::sleep(Duration::from_millis(250));
        }
    }
    Ok((events, selected_frame))
}

#[derive(serde::Serialize, Deserialize)]
struct AttemptOwner {
    domain: String,
    uuid: String,
    disks: Vec<PathBuf>,
    efi: bool,
    nvram: Option<PathBuf>,
}

struct Attempt {
    dir: PathBuf,
    owner: AttemptOwner,
}

struct SerialCapture {
    child: Child,
    input: Option<ChildStdin>,
    output: Receiver<Vec<u8>>,
    reader: Option<thread::JoinHandle<()>>,
    text: String,
}

impl SerialCapture {
    /// Start for Thot native test module behavior.
    ///
    /// # Parameters
    /// - `uuid`: Value used by this operation.
    fn start(uuid: &str) -> Option<Self> {
        let mut child = Command::new("virsh")
            .args(["-c", "qemu:///system", "console", uuid])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let input = child.stdin.take();
        let mut stream = child.stdout.take()?;
        let (sender, output) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut buffer = [0_u8; 512];
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(size) => {
                        if sender.send(buffer[..size].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Some(Self {
            child,
            input,
            output,
            reader: Some(reader),
            text: String::new(),
        })
    }
    /// Sample for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn sample(&mut self) -> bool {
        while let Ok(bytes) = self.output.try_recv() {
            self.text.push_str(&String::from_utf8_lossy(&bytes));
            if self.text.len() > 4096 {
                let mut boundary = self.text.len() - 4096;
                while !self.text.is_char_boundary(boundary) {
                    boundary += 1;
                }
                self.text.drain(..boundary);
            }
        }
        is_menu(&self.text)
    }
    /// Excerpt for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn excerpt(&self) -> String {
        self.text
            .chars()
            .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
            .take(500)
            .collect()
    }
}

impl Drop for SerialCapture {
    /// Drop for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn drop(&mut self) {
        let _ = self.child.kill();
        self.input.take();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
/// Run for Thot native test module behavior.
///
/// # Parameters
/// This function takes no explicit parameters.
pub(super) fn run(
    params: BootCaptureParams,
    request: &TestRequest,
    ctx: &mut TestContext<'_>,
) -> std::result::Result<Observation, ModuleError> {
    match capture(params, request, ctx) {
        Ok(value) => Ok(Observation {
            exit_code: value.get("exit_code").and_then(Value::as_i64).unwrap_or(0) as i32,
            stdout: {
                let mut output = value.clone();
                if let Some(object) = output.as_object_mut() {
                    object.remove("stderr");
                }
                serde_yaml::to_string(&output).unwrap_or_else(|_| format!("{output}\n"))
            },
            stderr: value
                .get("stderr")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }),
        Err(Failure::Invalid(message)) => Ok(Observation {
            exit_code: 1,
            stdout: String::new(),
            stderr: message,
        }),
        Err(Failure::Platform(message)) => Err(ModuleError::Infrastructure { message }),
    }
}
/// Capture for Thot native test module behavior.
///
/// # Parameters
/// - `params`: Value used by this operation.
/// - `request`: Value used by this operation.
/// - `ctx`: Value used by this operation.
fn capture(
    params: BootCaptureParams,
    request: &TestRequest,
    ctx: &mut TestContext<'_>,
) -> Result<Value> {
    if !safe_name(&params.name)
        || params
            .boot_option
            .is_some_and(|position| position == 0 || position > 32)
    {
        return Err(invalid(
            "boot capture requires a valid VM name and an optional boot option 1..32",
        ));
    }
    // The test runner's enclosing timeout is the hard outer bound. Keep a
    // bounded startup window and reserve at least 20 seconds for teardown.
    if !valid_capture_delay(params.time_to_capture_ms) {
        return Err(invalid("time_to_capture_ms must not exceed 150000"));
    }
    if params.detection_timeout_ms == 0 || params.detection_timeout_ms > 150_000 {
        return Err(invalid("detection_timeout_ms must be between 1 and 150000"));
    }
    if !valid_capture_interval(params.capture_interval_ms) {
        return Err(invalid("capture_interval_ms must be between 100 and 2000"));
    }
    if !valid_diagnostic_frame_count(params.diagnostic_frame_count) {
        return Err(invalid(format!(
            "diagnostic_frame_count must not exceed {MAX_DIAGNOSTIC_FRAMES}"
        )));
    }
    let (parent_dir, parent, parent_uuid, parent_xml) = context(
        load_owned_vm(&params.name),
        "validating imported VM ownership and storage",
    )?;
    let parent_state = context(
        virsh(&["domstate", &parent_uuid], 30),
        "checking imported VM power state",
    )?;
    if !matches!(parent_state.trim(), "shut off" | "shutoff") {
        return Err(invalid(
            "boot capture requires the owned baseline VM to be powered off",
        ));
    }
    context(
        reap_attempts(&parent_dir),
        "cleaning up stale boot-capture attempts",
    )?;
    let out = context(
        output_root(request),
        "preparing boot-capture output directory",
    )?;
    let started = Instant::now();
    ctx.progress("boot-attempt-prepare")
        .map_err(|e| Failure::Platform(e.to_string()))?;
    let attempt = context(
        prepare_attempt(&parent_dir, &parent, &parent_uuid, &parent_xml),
        "creating a disposable boot-capture VM",
    )?;
    let result = run_attempt(&attempt, &params, &out, started, ctx);
    let cleanup = cleanup_attempt(&attempt);
    match (result, cleanup) {
        (Ok(mut observation), Ok(cleanup)) => {
            observation["attempt_id"] = json!(attempt.owner.uuid);
            observation["attempt_resources"] = attempt_resources(&attempt.owner);
            observation["stop_method"] = cleanup.get("stop_method").cloned().unwrap_or(Value::Null);
            observation["artifact_paths"] = json!(artifact_paths(request, &out));
            observation["cleanup"] = json!(cleanup);
            Ok(observation)
        }
        (Err(error), Ok(cleanup)) => Ok(json!({
            "schema_version":1,
            "status":"capture_failed",
            "exit_code":1,
            "attempt_id":attempt.owner.uuid,
            "attempt_resources":attempt_resources(&attempt.owner),
            "diagnostic":format!("{error:?}"),
            "cleanup":cleanup,
            "artifact_paths":artifact_paths(request, &out)
        })),
        (Ok(mut observation), Err(error)) => {
            observation["status"] = json!("cleanup_failed");
            observation["exit_code"] = json!(1);
            observation["attempt_id"] = json!(attempt.owner.uuid);
            observation["attempt_resources"] = attempt_resources(&attempt.owner);
            observation["diagnostic"] = json!(format!("boot attempt cleanup failed: {error:?}"));
            observation["artifact_paths"] = json!(artifact_paths(request, &out));
            Ok(observation)
        }
        (Err(error), Err(cleanup)) => Ok(json!({
            "schema_version":1,
            "status":"capture_and_cleanup_failed",
            "exit_code":1,
            "attempt_id":attempt.owner.uuid,
            "attempt_resources":attempt_resources(&attempt.owner),
            "diagnostic":format!("{error:?}; cleanup also failed: {cleanup:?}"),
            "artifact_paths":artifact_paths(request, &out)
        })),
    }
}

fn context<T>(result: Result<T>, phase: &str) -> Result<T> {
    result.map_err(|error| match error {
        Failure::Platform(message) => Failure::Platform(format!("{phase}: {message}")),
        Failure::Invalid(message) => Failure::Invalid(format!("{phase}: {message}")),
    })
}
/// Artifact paths for Thot native test module behavior.
///
/// # Parameters
/// - `request`: Value used by this operation.
/// - `root`: Value used by this operation.
fn artifact_paths(request: &TestRequest, root: &Option<PathBuf>) -> Vec<Value> {
    request
        .output_specs
        .iter()
        .filter(|spec| {
            root.as_ref()
                .is_some_and(|root| root.join(&spec.path).is_file())
        })
        .map(|spec| json!({"role":spec.role,"path":spec.path}))
        .collect()
}
/// Attempt resources for Thot native test module behavior.
///
/// # Parameters
/// - `owner`: Value used by this operation.
fn attempt_resources(owner: &AttemptOwner) -> Value {
    json!({
        "child_domain":owner.domain,
        "disk_overlays":owner.disks.len(),
        "firmware":if owner.efi {"efi"} else {"bios"},
        "firmware_variables_source":if owner.efi {"private copy of the imported baseline"} else {"not applicable for BIOS"},
        "private_firmware_variables":owner.nvram.is_some()
    })
}
/// Output root for Thot native test module behavior.
///
/// # Parameters
/// - `request`: Value used by this operation.
fn output_root(request: &TestRequest) -> Result<Option<PathBuf>> {
    if request.schema_version != 2 {
        return Ok(None);
    }
    let root = PathBuf::from(
        request
            .output_dir
            .as_deref()
            .ok_or_else(|| invalid("missing output directory"))?,
    );
    fs::create_dir_all(&root).map_err(|error| {
        Failure::Platform(format!(
            "creating or accessing task output directory {}: {error}",
            root.display()
        ))
    })?;
    let canonical = root.canonicalize().map_err(|error| {
        Failure::Platform(format!(
            "resolving task output directory {}: {error}",
            root.display()
        ))
    })?;
    if !canonical.starts_with("/run/thot/outputs/attempts") {
        return Err(invalid("unsafe output directory"));
    }
    for (role, path) in [
        ("menu", "menu.png"),
        ("selected_highlight", "selected-highlight.png"),
        ("post_selection", "post-selection.png"),
        ("last_frame", "last-frame.png"),
        ("capture_diagnostics", "capture-diagnostics.json"),
    ] {
        let output = canonical.join(path);
        match fs::symlink_metadata(&output) {
            Ok(_) => {
                return Err(invalid(format!(
                    "output artifact path already exists: {path}"
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Failure::Platform(format!(
                    "inspecting existing artifact path {}: {error}",
                    output.display()
                )));
            }
        }
        if request
            .output_specs
            .iter()
            .any(|spec| spec.role == role && spec.path != path)
        {
            return Err(invalid(format!("output role {role} must use path {path}")));
        }
    }
    for index in 1..=MAX_DIAGNOSTIC_FRAMES {
        let role = format!("diagnostic_frame_{index:02}");
        let path = format!("diagnostic-frame-{index:02}.jpg");
        if request
            .output_specs
            .iter()
            .any(|spec| spec.role == role && spec.path != path)
        {
            return Err(invalid(format!("output role {role} must use path {path}")));
        }
        let output = canonical.join(&path);
        match fs::symlink_metadata(&output) {
            Ok(_) => {
                return Err(invalid(format!(
                    "output artifact path already exists: {path}"
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Failure::Platform(format!(
                    "inspecting existing diagnostic path {}: {error}",
                    output.display()
                )));
            }
        }
    }
    Ok(Some(canonical))
}
/// Create an isolated cold-boot attempt with owned overlays and private firmware variables.
///
/// # Parameters
/// - `parent_dir`: directory containing the imported VM's ownership record and disks.
/// - `parent`: verified ownership record for the imported VM.
/// - `parent_uuid`: libvirt UUID that identifies the imported parent domain.
/// - `parent_xml`: validated parent XML used as a template for the transient child.
fn prepare_attempt(
    parent_dir: &Path,
    parent: &Ownership,
    parent_uuid: &str,
    parent_xml: &str,
) -> Result<Attempt> {
    let uuid = fs::read_to_string("/proc/sys/kernel/random/uuid")
        .map_err(|error| Failure::Platform(format!("reading boot-attempt UUID: {error}")))?
        .trim()
        .to_owned();
    let short = uuid.replace('-', "");
    let attempts = parent_dir.join("attempts");
    fs::create_dir_all(&attempts)
        .map_err(|error| Failure::Platform(format!("creating boot-attempt directory: {error}")))?;
    for path in [
        parent_dir.parent().unwrap_or(parent_dir),
        parent_dir,
        attempts.as_path(),
    ] {
        set_qemu_group_access(path, 0o2710).map_err(|error| {
            Failure::Platform(format!(
                "allowing libvirt to traverse {}: {error:?}",
                path.display()
            ))
        })?;
    }
    if attempts
        .canonicalize()
        .map_err(|error| Failure::Platform(format!("resolving boot-attempt directory: {error}")))?
        != attempts
    {
        return Err(invalid("unsafe attempts directory"));
    }
    let dir = attempts.join(&short);
    fs::create_dir(&dir)
        .map_err(|error| Failure::Platform(format!("creating boot-attempt workspace: {error}")))?;
    set_qemu_group_access(&dir, 0o2710).map_err(|error| {
        Failure::Platform(format!(
            "allowing libvirt to traverse {}: {error:?}",
            dir.display()
        ))
    })?;
    let required_space = parent.disk_paths.iter().try_fold(0_u64, |total, path| {
        context(
            allocated_disk_size(path),
            &format!("reading imported disk allocation for {}", path.display()),
        )
        .map(|size| total.saturating_add(size))
    })?;
    require_space(&dir, attempt_space_budget(required_space))?;
    let domain = format!("{}-boot-{}", parent.domain, &short[..12]);
    let mut disks = Vec::new();
    for (index, base) in parent.disk_paths.iter().enumerate() {
        let overlay = dir.join(format!("disk-{index}.qcow2"));
        tool(
            "qemu-img",
            &[
                "create",
                "-f",
                "qcow2",
                "-F",
                "qcow2",
                "-b",
                path_str(base)?,
                path_str(&overlay)?,
            ],
            120,
        )
        .map_err(|error| {
            Failure::Platform(format!(
                "creating boot-attempt disk overlay {}: {error:?}",
                overlay.display()
            ))
        })?;
        set_qemu_group_access(&overlay, 0o660)?;
        disks.push(overlay);
    }
    let nvram = if parent.efi {
        let source = parent_dir.join("nvram.fd");
        let target = dir.join("nvram.fd");
        if !source.is_file() {
            return Err(invalid("initial EFI variables are missing"));
        }
        fs::copy(&source, &target).map_err(|error| {
            Failure::Platform(format!(
                "copying imported EFI variables from {} to {}: {error}",
                source.display(),
                target.display()
            ))
        })?;
        set_qemu_group_access(&target, 0o660)?;
        Some(target)
    } else {
        None
    };
    let owner = AttemptOwner {
        domain: domain.clone(),
        uuid: uuid.clone(),
        disks: disks.clone(),
        efi: parent.efi,
        nvram: nvram.clone(),
    };
    // Durable ownership record is written before the child can be defined or started.
    let manifest = dir.join("attempt.json");
    fs::write(
        &manifest,
        serde_json::to_vec(&owner).map_err(|e| Failure::Platform(e.to_string()))?,
    )
    .map_err(|error| {
        Failure::Platform(format!(
            "writing boot-attempt ownership manifest {}: {error}",
            manifest.display()
        ))
    })?;
    let mut xml = parent_xml.to_owned();
    xml = xml.replace(&parent.domain, &domain);
    xml = xml.replace(parent_uuid, &uuid);
    for (base, overlay) in parent.disk_paths.iter().zip(&disks) {
        xml = xml.replace(
            &format!("file='{}'", quote(path_str(base)?)),
            &format!("file='{}'", quote(path_str(overlay)?)),
        );
        xml = xml.replace(
            &format!("file=\"{}\"", quote(path_str(base)?)),
            &format!("file=\"{}\"", quote(path_str(overlay)?)),
        );
    }
    if let Some(nvram) = &nvram {
        xml = xml.replace(
            &format!(
                ">{}</nvram>",
                quote(path_str(&parent_dir.join("nvram.fd"))?)
            ),
            &format!(">{}</nvram>", quote(path_str(nvram)?)),
        );
    }
    let Some(end) = xml.rfind("</devices>") else {
        return Err(invalid("parent VM has no devices section"));
    };
    xml.insert_str(end, "<graphics type='vnc' autoport='yes' listen='127.0.0.1'/><video><model type='vga' vram='16384' heads='1'/></video>");
    let xml_path = dir.join("domain.xml");
    fs::write(&xml_path, xml).map_err(|error| {
        Failure::Platform(format!(
            "writing boot-attempt domain definition {}: {error}",
            xml_path.display()
        ))
    })?;
    // `virsh create` makes a transient domain. Its definition disappears when
    // stopped, while the durable attempt manifest lets teardown find its files.
    virsh(&["create", "--paused", path_str(&xml_path)?], 60)?;
    let actual = virsh(&["domuuid", &domain], 30)?;
    if actual.trim() != uuid {
        return Err(invalid(
            "boot-attempt domain UUID differs from ownership manifest",
        ));
    }
    Ok(Attempt { dir, owner })
}

/// Grant the QEMU group access to one boot-attempt directory or file.
///
/// The Thot account is a member of `libvirt-qemu`; setgid directories preserve
/// that group for newly created files. QEMU can traverse private directories
/// and read or write files without making them accessible to other users.
///
/// # Parameters
/// - `path`: owned path whose group and permission mode are being restricted.
/// - `mode`: Unix mode that grants the QEMU group only the required access.
fn set_qemu_group_access(path: &Path, mode: u32) -> Result<()> {
    let group = CString::new("libvirt-qemu").expect("group name has no NUL bytes");
    let entry = unsafe { libc::getgrnam(group.as_ptr()) };
    if entry.is_null() {
        return Err(Failure::Platform("libvirt-qemu group is missing".into()));
    }
    let gid = unsafe { (*entry).gr_gid };
    let encoded = CString::new(path.as_os_str().as_bytes())
        .map_err(|error| Failure::Platform(format!("encoding attempt file path: {error}")))?;
    if unsafe { libc::chown(encoded.as_ptr(), libc::geteuid(), gid) } != 0 {
        return Err(Failure::Platform(format!(
            "assigning {} to the libvirt-qemu group: {}",
            path.display(),
            std::io::Error::last_os_error()
        )));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|error| {
        Failure::Platform(format!(
            "setting QEMU access mode on {}: {error}",
            path.display()
        ))
    })
}

/// Run attempt for Thot native test module behavior.
///
/// # Parameters
/// - `attempt`: Value used by this operation.
/// - `params`: Value used by this operation.
/// - `out`: Value used by this operation.
/// - `began`: Value used by this operation.
/// - `ctx`: Value used by this operation.
fn run_attempt(
    attempt: &Attempt,
    params: &BootCaptureParams,
    out: &Option<PathBuf>,
    began: Instant,
    ctx: &mut TestContext<'_>,
) -> Result<Value> {
    ctx.progress("boot-attempt-start")
        .map_err(|e| Failure::Platform(e.to_string()))?;
    let mut last_frame = false;
    let mut capture_diagnostic = None;
    let mut serial = SerialCapture::start(&attempt.owner.uuid);
    let mut serial_menu_seen = false;
    let mut serial_excerpt = String::new();
    let sample_path = out.as_ref().map(|root| root.join(".sample-frame.png"));
    if let Some(root) = out {
        match screenshot(&attempt.owner.uuid, &root.join("last-frame.png")) {
            Ok(()) => last_frame = true,
            Err(error) => {
                capture_diagnostic = Some(format!("initial framebuffer capture failed: {error:?}"))
            }
        }
    }
    virsh(&["resume", &attempt.owner.uuid], 20)?;
    let wall_started = Instant::now();
    let mut active_elapsed = Duration::ZERO;
    let mut running_since = Instant::now();
    let mut next_capture = Duration::from_millis(params.capture_interval_ms);
    let mut menu_frame = false;
    let mut detection = "framebuffer_text";
    let mut recognized_text = String::new();
    let mut sample_trace = Vec::new();
    let mut sample_count = 0u32;
    let mut previous_sample_active_elapsed = None::<Duration>;
    let ocr_languages = Command::new("timeout")
        .args(["2", "tesseract", "--list-langs"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| available_ocr_languages(&String::from_utf8_lossy(&output.stdout)));
    let Some(ocr_languages) = ocr_languages.filter(|languages| !languages.is_empty()) else {
        if let Some(root) = out {
            let (capture_result, _) = capture_while_paused(&attempt.owner.uuid, || {
                screenshot(&attempt.owner.uuid, &root.join("last-frame.png"))
            })?;
            match capture_result {
                Ok(()) => last_frame = true,
                Err(error) => {
                    capture_diagnostic = Some(format!("framebuffer capture failed: {error:?}"))
                }
            }
            persist_capture_trace(
                root,
                params,
                &sample_trace,
                active_elapsed,
                wall_started.elapsed(),
            )?;
        }
        if let Some(console) = &mut serial {
            serial_menu_seen |= console.sample();
            serial_excerpt = console.excerpt();
        }
        if !last_frame {
            return Err(Failure::Platform(
                capture_diagnostic.unwrap_or_else(|| "framebuffer capture unavailable".into()),
            ));
        }
        return Ok(partial_observation(
            params,
            began,
            PartialObservation {
                status: "menu_detection_unavailable_ocr_missing",
                menu: false,
                last: last_frame,
                selected: false,
                method: "framebuffer_text_unavailable",
                text: "",
                visible_options: 0,
                diagnostic: Some("Tesseract language data (eng, spa, or cat) is unavailable"),
                serial_menu_seen,
                serial_excerpt: &serial_excerpt,
                sample_count,
                active_elapsed_ms: active_elapsed.as_millis(),
                wall_elapsed_ms: wall_started.elapsed().as_millis(),
            },
        ));
    };
    let mut detected_system = None;
    while active_elapsed + running_since.elapsed()
        < Duration::from_millis(params.detection_timeout_ms)
    {
        let current_active = active_elapsed + running_since.elapsed();
        if current_active < next_capture {
            thread::sleep(next_capture - current_active);
        }
        active_elapsed += running_since.elapsed();
        let capture_started = Instant::now();
        let sample_number = sample_count + 1;
        let guest_active_interval = previous_sample_active_elapsed
            .map(|previous| active_elapsed.saturating_sub(previous))
            .unwrap_or(active_elapsed);
        let scheduled_guest_active_elapsed = next_capture;
        let destination = if params.boot_capture && sample_number <= params.diagnostic_frame_count {
            out.as_ref()
                .map(|root| root.join(format!("diagnostic-frame-{sample_number:02}.jpg")))
        } else {
            None
        };
        let Some(root) = out else {
            return Ok(partial_observation(
                params,
                began,
                PartialObservation {
                    status: "capture_output_unavailable",
                    menu: false,
                    last: false,
                    selected: false,
                    method: "none",
                    text: "",
                    visible_options: 0,
                    diagnostic: None,
                    serial_menu_seen,
                    serial_excerpt: &serial_excerpt,
                    sample_count,
                    active_elapsed_ms: active_elapsed.as_millis(),
                    wall_elapsed_ms: wall_started.elapsed().as_millis(),
                },
            ));
        };
        let sample_path = sample_path.as_ref().expect("output root has a sample path");
        let ocr_path = root.join(".ocr-frame.jpg");
        let (sample_result, pause_ms) = capture_while_paused(&attempt.owner.uuid, || {
            screenshot(&attempt.owner.uuid, sample_path)?;
            fs::copy(sample_path, root.join("last-frame.png"))?;
            // OCR the same bounded-resolution representation that is saved for
            // instructors. Running Tesseract on the full framebuffer PNG can
            // exceed its timeout and return empty text for a clearly visible
            // GRUB menu.
            save_diagnostic_frame(sample_path, &ocr_path)?;
            let ocr_started = Instant::now();
            let mut ocr_result = ocr(&ocr_path, &ocr_languages);
            let system = detect_boot_system(&ocr_result.text);
            let highlighted_row = if system == Some("grub") {
                recognize_highlighted_row(sample_path, root, &ocr_languages)
            } else {
                HighlightedRowResult::not_applicable()
            };
            if highlighted_row.is_first_entry
                && let Some(entry) = &highlighted_row.text
            {
                ocr_result.text = merge_highlighted_entry(&ocr_result.text, entry);
            }
            let ocr_ms = ocr_started.elapsed().as_millis();
            if let Some(destination) = &destination {
                fs::copy(&ocr_path, destination)?;
            }
            if system.is_some() && params.boot_capture {
                fs::copy(sample_path, root.join("menu.png"))?;
            }
            Ok((ocr_result, system, ocr_ms, highlighted_row))
        })?;
        running_since = Instant::now();
        sample_count = sample_number;
        let capture_result = match sample_result {
            Ok(sample) => sample,
            Err(error) => {
                let diagnostic = format!("paused framebuffer sample failed: {error:?}");
                sample_trace.push(json!({
                    "sample": sample_number,
                    "outcome": "failed",
                    "guest_was_paused": true,
                    "scheduled_guest_running_elapsed_ms": scheduled_guest_active_elapsed.as_millis(),
                    "guest_running_elapsed_ms": active_elapsed.as_millis(),
                    "guest_active_interval_ms": guest_active_interval.as_millis(),
                    "wall_elapsed_ms": wall_started.elapsed().as_millis(),
                    "pause_and_capture_ms": pause_ms,
                    "sample_processing_ms": capture_started.elapsed().as_millis(),
                    "error": diagnostic
                }));
                persist_capture_trace(
                    root,
                    params,
                    &sample_trace,
                    active_elapsed,
                    wall_started.elapsed(),
                )?;
                capture_diagnostic = Some(diagnostic);
                break;
            }
        };
        let (ocr_result, system, ocr_ms, highlighted_row) = capture_result;
        let text = ocr_result.text;
        if let Some(console) = &mut serial {
            serial_menu_seen |= console.sample();
            serial_excerpt = console.excerpt();
        }
        last_frame = true;
        recognized_text = text.chars().take(500).collect();
        sample_trace.push(json!({
            "sample": sample_number,
            "outcome": "captured",
            "guest_was_paused": true,
            "scheduled_guest_running_elapsed_ms": scheduled_guest_active_elapsed.as_millis(),
            "guest_running_elapsed_ms": active_elapsed.as_millis(),
            "guest_active_interval_ms": guest_active_interval.as_millis(),
            "wall_elapsed_ms": wall_started.elapsed().as_millis(),
            "pause_and_capture_ms": pause_ms,
            "sample_processing_ms": capture_started.elapsed().as_millis(),
            "ocr_ms": ocr_ms,
            "ocr_status": ocr_result.status,
            "ocr_diagnostic": ocr_result.diagnostic,
            "ocr_text": text.chars().take(300).collect::<String>(),
            "highlighted_row_status": highlighted_row.status,
            "highlighted_row_text": highlighted_row.text,
            "highlighted_row_is_first_entry": highlighted_row.is_first_entry,
            "highlighted_row_diagnostic": highlighted_row.diagnostic,
            "detected_system": system,
            "frame_artifact": destination.as_ref().and_then(|path| path.file_name()).and_then(|name| name.to_str())
        }));
        persist_capture_trace(
            root,
            params,
            &sample_trace,
            active_elapsed,
            wall_started.elapsed(),
        )?;
        previous_sample_active_elapsed = Some(active_elapsed);
        if let Some(system) = system {
            detected_system = Some(system);
            menu_frame = true;
            if serial_menu_seen {
                detection = "serial_timing+framebuffer_ocr";
            }
            break;
        }
        next_capture += Duration::from_millis(params.capture_interval_ms);
    }
    if !menu_frame {
        if !last_frame {
            return Err(Failure::Platform(capture_diagnostic.unwrap_or_else(|| {
                "framebuffer sampling produced no frames".into()
            })));
        }
        detection = "no_menu_signal";
        return Ok(partial_observation(
            params,
            began,
            PartialObservation {
                status: "menu_not_detected_no_keys_sent",
                menu: false,
                last: last_frame,
                selected: false,
                method: detection,
                text: if serial_menu_seen {
                    &serial_excerpt
                } else {
                    &recognized_text
                },
                visible_options: visible_option_count(if serial_menu_seen {
                    &serial_excerpt
                } else {
                    &recognized_text
                }),
                diagnostic: capture_diagnostic.as_deref().or(Some(
                    "No supported boot menu was detected before detection_timeout_ms expired",
                )),
                serial_menu_seen,
                serial_excerpt: &serial_excerpt,
                sample_count,
                active_elapsed_ms: active_elapsed.as_millis(),
                wall_elapsed_ms: wall_started.elapsed().as_millis(),
            },
        ));
    }
    let visible_options =
        visible_menu_entries(&recognized_text, detected_system.unwrap_or("unknown"));
    if params.boot_option.is_none() {
        return Ok(json!({
            "schema_version":1,"status":"boot_system_detected","attempt_id":attempt.owner.uuid,
            "parent_domain":params.name,"boot_system":detected_system,"recognized_text":recognized_text,
            "menu_entries":visible_options,"selection":{"sent":false,"reason":"no boot_option configured"},
            "menu_detection":{"method":detection,"candidate_detected":true,"serial_timing_signal_seen":serial_menu_seen,
                "serial_excerpt":serial_excerpt,"visible_options":visible_options.len()},
            "timing":{"detection_timeout_ms":params.detection_timeout_ms,"capture_interval_ms":params.capture_interval_ms,
                "elapsed_ms":began.elapsed().as_millis()},
            "capture_diagnostics":{"mode":"pause-capture-ocr-resume","interval_ms":params.capture_interval_ms,
                "samples":sample_count,"frames_saved":sample_trace.iter().filter(|sample| sample["frame_artifact"].is_string()).count(),
                "guest_running_elapsed_ms":active_elapsed.as_millis(),"wall_elapsed_ms":wall_started.elapsed().as_millis(),
                "trace_artifact":"capture-diagnostics.json"},
            "frames":{"menu":params.boot_capture && menu_frame,"last_frame":last_frame},"stop_method":"forced_destroy_by_cleanup"
        }));
    }
    let boot_option = params.boot_option.expect("checked above");
    if !ordinal_is_visible(visible_options.len(), boot_option) {
        return Ok(partial_observation(
            params,
            began,
            PartialObservation {
                status: "requested_ordinal_not_visible_no_keys_sent",
                menu: true,
                last: last_frame,
                selected: false,
                method: detection,
                text: &recognized_text,
                visible_options: visible_options.len(),
                diagnostic: None,
                serial_menu_seen,
                serial_excerpt: &serial_excerpt,
                sample_count,
                active_elapsed_ms: active_elapsed.as_millis(),
                wall_elapsed_ms: wall_started.elapsed().as_millis(),
            },
        ));
    }
    let root = out.as_ref().expect("output root checked");
    let current = root.join("last-frame.png");
    let (recheck_result, _) = capture_while_paused(&attempt.owner.uuid, || {
        screenshot(&attempt.owner.uuid, &current)?;
        let ocr_image = root.join(".ocr-frame.jpg");
        save_diagnostic_frame(&current, &ocr_image)?;
        Ok(ocr(&ocr_image, &ocr_languages).text)
    })?;
    let recheck_text = match recheck_result {
        Ok(text) => {
            last_frame = true;
            Some(text)
        }
        Err(error) => {
            capture_diagnostic = Some(format!("menu recheck capture failed: {error:?}"));
            None
        }
    };
    let menu_still_visible = menu_candidate_stable(menu_frame, recheck_text.as_deref());
    if !menu_still_visible {
        return Ok(partial_observation(
            params,
            began,
            PartialObservation {
                status: if capture_diagnostic.is_some() {
                    "menu_recheck_capture_failed_no_keys_sent"
                } else {
                    "menu_candidate_disappeared_before_keys_sent"
                },
                menu: true,
                last: true,
                selected: false,
                method: "framebuffer_text",
                text: &recognized_text,
                visible_options: visible_options.len(),
                diagnostic: capture_diagnostic.as_deref(),
                serial_menu_seen,
                serial_excerpt: &serial_excerpt,
                sample_count,
                active_elapsed_ms: active_elapsed.as_millis(),
                wall_elapsed_ms: wall_started.elapsed().as_millis(),
            },
        ));
    }
    let mut highlight_diagnostic = None;
    let (events, selected_frame) = select_menu_position(
        boot_option,
        began,
        |key| virsh(&["send-key", &attempt.owner.uuid, key], 10).map(|_| ()),
        || {
            if !params.boot_capture {
                return false;
            }
            match capture_while_paused(&attempt.owner.uuid, || {
                screenshot(&attempt.owner.uuid, &root.join("selected-highlight.png"))
            }) {
                Ok((Ok(()), _)) => true,
                Ok((Err(error), _)) => {
                    highlight_diagnostic =
                        Some(format!("selected highlight capture failed: {error:?}"));
                    false
                }
                Err(error) => {
                    highlight_diagnostic =
                        Some(format!("selected highlight capture failed: {error:?}"));
                    false
                }
            }
        },
    )?;
    thread::sleep(Duration::from_millis(params.time_to_capture_ms));
    let post = root.join("post-selection.png");
    let (post_result, _) = capture_while_paused(&attempt.owner.uuid, || {
        screenshot(&attempt.owner.uuid, &post)
    })?;
    let post_frame = post_result.is_ok();
    let post_diagnostic = post_result
        .err()
        .map(|error| format!("post-selection capture failed: {error:?}"));
    if post_frame {
        let _ = fs::copy(&post, root.join("last-frame.png"));
    }
    // Stop before returning, with the cleanup path also enforcing this on errors.
    let selected_text = if post_frame {
        let ocr_image = root.join(".ocr-frame.jpg");
        save_diagnostic_frame(&post, &ocr_image)?;
        ocr(&ocr_image, &ocr_languages)
            .text
            .chars()
            .take(500)
            .collect::<String>()
    } else {
        String::new()
    };
    Ok(json!({
        "schema_version":1,"status":if post_frame {"captured"} else {"partial"},"attempt_id":attempt.owner.uuid,
        "parent_domain":params.name,"requested_position":boot_option,"boot_system":detected_system,
        "menu_detection":{"method":detection,"candidate_detected":true,"recognized_text":recognized_text},
        "serial_timing_signal_seen":serial_menu_seen,"serial_excerpt":serial_excerpt,
        "visible_menu_options":visible_options.len(),"menu_entries":visible_options,
        "key_events":events,"selection":{"sent":true,"ordinal_confidence":"visible_entries_counted_from_top;initial_highlight_assumed_first","ordinal_uncertainty":"saved_default_or_submenu_layout_may_shift_position","highlight_captured":selected_frame},
        "diagnostics":{"selected_highlight":highlight_diagnostic,"post_selection":post_diagnostic},
        "timing":{"time_to_capture_ms":params.time_to_capture_ms,"detection_timeout_ms":params.detection_timeout_ms,"elapsed_ms":began.elapsed().as_millis()},
        "capture_diagnostics":{"mode":"pause-capture-ocr-resume","interval_ms":params.capture_interval_ms,"samples":sample_count,"frames_saved":sample_trace.iter().filter(|sample| sample["frame_artifact"].is_string()).count(),"guest_running_elapsed_ms":active_elapsed.as_millis(),"wall_elapsed_ms":wall_started.elapsed().as_millis(),"trace_artifact":"capture-diagnostics.json"},
        "frames":{"menu":params.boot_capture && menu_frame,"selected_highlight":selected_frame,"post_selection":post_frame,"last_frame":last_frame || post_frame},
        "post_selection_text":selected_text,"stop_method":"forced_destroy_by_cleanup"
    }))
}

struct PartialObservation<'a> {
    status: &'a str,
    menu: bool,
    last: bool,
    selected: bool,
    method: &'a str,
    text: &'a str,
    visible_options: usize,
    diagnostic: Option<&'a str>,
    serial_menu_seen: bool,
    serial_excerpt: &'a str,
    sample_count: u32,
    active_elapsed_ms: u128,
    wall_elapsed_ms: u128,
}
/// Partial observation for Thot native test module behavior.
///
/// # Parameters
/// - `params`: Value used by this operation.
/// - `began`: Value used by this operation.
/// - `partial`: Value used by this operation.
fn partial_observation(
    params: &BootCaptureParams,
    began: Instant,
    partial: PartialObservation<'_>,
) -> Value {
    json!({"schema_version":1,"status":"partial","reason":partial.status,"attempt_id":Value::Null,"parent_domain":params.name,
        "requested_position":params.boot_option,"menu_detection":{"method":partial.method,"candidate_detected":partial.menu,"recognized_text":partial.text},
        "exit_code":if partial.status == "menu_not_detected_no_keys_sent" {1} else {0},
        "stderr":if partial.status == "menu_not_detected_no_keys_sent" {partial.diagnostic} else {None},
        "diagnostic":partial.diagnostic,
        "serial_timing_signal_seen":partial.serial_menu_seen,"serial_excerpt":partial.serial_excerpt,
        "visible_menu_options":partial.visible_options,
        "key_events":[],"selection":{"sent":partial.selected,"ordinal_confidence":"unavailable"},
        "timing":{"time_to_capture_ms":params.time_to_capture_ms,"elapsed_ms":began.elapsed().as_millis()},
        "capture_diagnostics":{"mode":"pause-capture-ocr-resume","interval_ms":params.capture_interval_ms,"samples":partial.sample_count,"guest_running_elapsed_ms":partial.active_elapsed_ms,"wall_elapsed_ms":partial.wall_elapsed_ms,"trace_artifact":"capture-diagnostics.json"},
        "frames":{"menu":partial.menu && params.boot_capture,"selected_highlight":false,"post_selection":false,"last_frame":partial.last},"stop_method":"forced_destroy_by_cleanup"})
}

fn capture_while_paused<T>(
    uuid: &str,
    capture: impl FnOnce() -> Result<T>,
) -> Result<(Result<T>, u128)> {
    let pause_started = Instant::now();
    let state = virsh(&["domstate", uuid], 10)?;
    let already_paused = state.trim() == "paused";
    if !already_paused {
        if state.trim() != "running" {
            return Err(invalid(format!(
                "cannot pause boot capture domain while in state {:?}",
                state.trim()
            )));
        }
        virsh(&["suspend", uuid], 10)?;
    }
    let result = capture();
    if !already_paused && let Err(resume_error) = virsh(&["resume", uuid], 10) {
        return Err(Failure::Platform(format!(
            "could not resume VM after paused framebuffer capture: {resume_error:?}"
        )));
    }
    Ok((result, pause_started.elapsed().as_millis()))
}
/// Persist capture trace for Thot native test module behavior.
///
/// # Parameters
/// - `root`: Value used by this operation.
/// - `params`: Value used by this operation.
/// - `samples`: Value used by this operation.
/// - `guest_running_elapsed`: Value used by this operation.
/// - `wall_elapsed`: Value used by this operation.
fn persist_capture_trace(
    root: &Path,
    params: &BootCaptureParams,
    samples: &[Value],
    guest_running_elapsed: Duration,
    wall_elapsed: Duration,
) -> Result<()> {
    let trace = json!({
        "schema_version": 1,
        "mode": "pause-capture-ocr-resume",
        "capture_interval_ms": params.capture_interval_ms,
        "detection_timeout_ms": params.detection_timeout_ms,
        "sample_count": samples.len(),
        "guest_running_elapsed_ms": guest_running_elapsed.as_millis(),
        "wall_elapsed_ms": wall_elapsed.as_millis(),
        "samples": samples
    });
    let encoded = serde_json::to_vec_pretty(&trace).map_err(|error| {
        Failure::Platform(format!("encoding capture diagnostic trace: {error}"))
    })?;
    fs::write(root.join("capture-diagnostics.json"), encoded)
        .map_err(|error| Failure::Platform(format!("writing capture diagnostic trace: {error}")))
}
/// Screenshot for Thot native test module behavior.
///
/// # Parameters
/// - `uuid`: Value used by this operation.
/// - `path`: Value used by this operation.
fn screenshot(uuid: &str, path: &Path) -> Result<()> {
    let p = path_str(path)?;
    virsh(&["screenshot", uuid, "--file", p], 10)?;
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > 8 * 1024 * 1024 {
        return Err(invalid("screenshot exceeds the 8 MiB frame limit"));
    }
    Ok(())
}
/// Save diagnostic frame for Thot native test module behavior.
///
/// # Parameters
/// - `source`: Value used by this operation.
/// - `destination`: Value used by this operation.
fn save_diagnostic_frame(source: &Path, destination: &Path) -> Result<()> {
    use image::{ImageEncoder, imageops::FilterType};
    let image = image::open(source)
        .map_err(|error| invalid(format!("cannot decode diagnostic framebuffer PNG: {error}")))?;
    let thumbnail = image.resize(960, 600, FilterType::Triangle).to_rgb8();
    let file = fs::File::create(destination)?;
    image::codecs::jpeg::JpegEncoder::new_with_quality(file, 60)
        .write_image(
            thumbnail.as_raw(),
            thumbnail.width(),
            thumbnail.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|error| {
            invalid(format!(
                "cannot encode diagnostic framebuffer JPEG: {error}"
            ))
        })?;
    let size = fs::metadata(destination)?.len();
    if size > DIAGNOSTIC_FRAME_MAX_BYTES {
        fs::remove_file(destination)?;
        return Err(invalid(format!(
            "diagnostic framebuffer JPEG exceeds {} bytes",
            DIAGNOSTIC_FRAME_MAX_BYTES
        )));
    }
    Ok(())
}
/// Return allocated storage for a qcow2 disk rather than its sparse virtual capacity.
///
/// # Parameters
/// - `path`: imported qcow2 disk whose allocated bytes will be cloned by the attempt overlay.
fn allocated_disk_size(path: &Path) -> Result<u64> {
    let output = tool("qemu-img", &["info", "--output=json", path_str(path)?], 30)?;
    let info: Value = serde_json::from_str(&output)
        .map_err(|error| invalid(format!("invalid qemu-img info output: {error}")))?;
    info.get("actual-size")
        .and_then(Value::as_u64)
        .or_else(|| {
            fs::metadata(path)
                .ok()
                .map(|metadata| metadata.blocks().saturating_mul(512))
        })
        .ok_or_else(|| invalid("qemu-img info omitted the allocated disk size"))
}

/// Add bounded writable headroom for a disposable sparse boot overlay.
///
/// Boot capture pauses at the boot menu, so the retry clone needs room for its
/// actual qcow2 backing allocation and 1 GiB of copy-on-write boot changes.
/// Reserving its full virtual capacity made sparse multi-disk fixtures fail
/// even when their measured allocations and expected writes fit comfortably.
///
/// # Parameters
/// - `allocated_bytes`: combined actual allocation of imported qcow2 backings.
fn attempt_space_budget(allocated_bytes: u64) -> u64 {
    allocated_bytes.saturating_add(1024 * 1024 * 1024)
}

struct OcrResult {
    text: String,
    status: &'static str,
    diagnostic: Option<String>,
}
/// Ocr for Thot native test module behavior.
///
/// # Parameters
/// - `path`: Value used by this operation.
/// - `languages`: Value used by this operation.
fn ocr(path: &Path, languages: &[&str]) -> OcrResult {
    ocr_with_page_segmentation(path, languages, "6")
}
/// Ocr with page segmentation for Thot native test module behavior.
///
/// # Parameters
/// - `path`: Value used by this operation.
/// - `languages`: Value used by this operation.
/// - `psm`: Value used by this operation.
fn ocr_with_page_segmentation(path: &Path, languages: &[&str], psm: &str) -> OcrResult {
    let languages = languages.join("+");
    match Command::new("timeout")
        // The nested guest can be CPU-bound while the framebuffer changes
        // during boot. The VM is paused for OCR, so this wall-clock limit does
        // not consume the guest's boot-menu countdown.
        .arg("12")
        .arg("tesseract")
        .arg(path)
        .arg("stdout")
        .args(["-l", &languages])
        // Full framebuffer text uses a uniform block; an isolated highlighted
        // row uses a single-line layout. Both avoid automatic page analysis.
        .args(["--psm", psm])
        .output()
    {
        Ok(output) if output.status.success() => OcrResult {
            text: String::from_utf8_lossy(&output.stdout).into_owned(),
            status: "success",
            diagnostic: None,
        },
        Ok(output) => OcrResult {
            text: String::new(),
            status: if output.status.code() == Some(124) {
                "timeout"
            } else {
                "failed"
            },
            diagnostic: Some(
                String::from_utf8_lossy(&output.stderr)
                    .chars()
                    .take(300)
                    .collect(),
            ),
        },
        Err(error) => OcrResult {
            text: String::new(),
            status: "spawn_error",
            diagnostic: Some(error.to_string()),
        },
    }
}

struct HighlightedRowResult {
    status: &'static str,
    text: Option<String>,
    is_first_entry: bool,
    diagnostic: Option<String>,
}

impl HighlightedRowResult {
    /// Not applicable for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn not_applicable() -> Self {
        Self {
            status: "not_applicable",
            text: None,
            is_first_entry: false,
            diagnostic: None,
        }
    }
}
/// Recognize highlighted row for Thot native test module behavior.
///
/// # Parameters
/// - `frame`: Value used by this operation.
/// - `output_dir`: Value used by this operation.
/// - `languages`: Value used by this operation.
fn recognize_highlighted_row(
    frame: &Path,
    output_dir: &Path,
    languages: &[&str],
) -> HighlightedRowResult {
    let image = match image::open(frame) {
        Ok(image) => image.to_rgb8(),
        Err(error) => {
            return HighlightedRowResult {
                status: "preprocessing_failed",
                text: None,
                is_first_entry: false,
                diagnostic: Some(format!(
                    "cannot decode framebuffer for highlighted-row OCR: {error}"
                )),
            };
        }
    };
    let Some((row, is_first_entry)) = highlighted_row_crop(&image) else {
        return HighlightedRowResult {
            status: "highlight_not_found",
            text: None,
            is_first_entry: false,
            diagnostic: None,
        };
    };
    let row_path = output_dir.join(".highlighted-row.png");
    if let Err(error) = row.save(&row_path) {
        return HighlightedRowResult {
            status: "preprocessing_failed",
            text: None,
            is_first_entry: false,
            diagnostic: Some(format!("cannot save highlighted-row OCR image: {error}")),
        };
    }
    let result = ocr_with_page_segmentation(&row_path, languages, "7");
    let _ = fs::remove_file(&row_path);
    let text = result
        .text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned);
    HighlightedRowResult {
        status: result.status,
        text,
        is_first_entry,
        diagnostic: result.diagnostic,
    }
}
/// Highlighted row crop for Thot native test module behavior.
///
/// # Parameters
/// - `image`: Value used by this operation.
fn highlighted_row_crop(image: &image::RgbImage) -> Option<(image::RgbImage, bool)> {
    use image::{Rgb, imageops::FilterType};

    let (width, height) = image.dimensions();
    if width < 160 || height < 80 || u64::from(width) * u64::from(height) > 16_000_000 {
        return None;
    }

    // A standard GRUB text menu draws the selected item as a bright horizontal
    // bar. Its pixel coverage distinguishes it from the sparse white glyphs in
    // unselected rows. Ignore the outer 1% so borders do not skew coverage.
    let edge = (width / 100).max(1);
    let scan_left = edge;
    let scan_right = width.saturating_sub(edge);
    if scan_right <= scan_left {
        return None;
    }
    let scan_width = scan_right - scan_left;
    let mut highlighted_rows = Vec::with_capacity(height as usize);
    for y in 0..height {
        let lit_pixels = (scan_left..scan_right)
            .filter(|x| {
                let [r, g, b] = image.get_pixel(*x, y).0;
                let luma = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
                (55..=240).contains(&luma)
            })
            .count() as u32;
        highlighted_rows.push(lit_pixels * 100 >= scan_width * 65);
    }
    let mut bands = Vec::<(u32, u32)>::new();
    let mut cursor = 0;
    while cursor < height {
        if !highlighted_rows[cursor as usize] {
            cursor += 1;
            continue;
        }
        let start = cursor;
        while cursor < height && highlighted_rows[cursor as usize] {
            cursor += 1;
        }
        bands.push((start, cursor));
    }
    let (selected_band, &(row_top, row_bottom)) = bands
        .iter()
        .enumerate()
        .max_by_key(|(_, (start, end))| end - start)?;
    let row_height = row_bottom.saturating_sub(row_top);
    if row_height < (height / 100).max(5) {
        return None;
    }
    let first_entry = bands
        .get(selected_band.wrapping_sub(1))
        .filter(|_| selected_band > 0)
        .is_some_and(|(_, previous_bottom)| {
            row_top.saturating_sub(*previous_bottom)
                <= (row_height.saturating_mul(3) / 2).max(height / 50)
        });

    // Locate the left edge of the selected bar, then skip the GRUB selector
    // marker. Find the end of actual dark text while ignoring the bar's
    // vertical border, whose dark pixels span almost the whole row height.
    let mut left = None;
    let mut right = None;
    for x in scan_left..scan_right {
        let covered = (row_top..row_bottom)
            .filter(|y| {
                let [r, g, b] = image.get_pixel(x, *y).0;
                let luma = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
                (55..=240).contains(&luma)
            })
            .count() as u32;
        if covered * 2 >= row_height {
            left.get_or_insert(x);
            right = Some(x);
        }
    }
    let (bar_left, bar_right) = (left?, right?);
    let marker_and_glyph_gap = (width / 128).max(4);
    let crop_left = bar_left.saturating_add(marker_and_glyph_gap);
    let inner_top = row_top.saturating_add(1);
    let inner_bottom = row_bottom.saturating_sub(1);
    let mut text_right = None;
    for x in crop_left..bar_right {
        let dark_pixels = (inner_top..inner_bottom)
            .filter(|y| {
                let [r, g, b] = image.get_pixel(x, *y).0;
                let luma = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
                luma < 95
            })
            .count() as u32;
        if dark_pixels > 0 && dark_pixels * 4 < row_height * 3 {
            text_right = Some(x);
        }
    }
    let text_right = text_right?;
    let horizontal_padding = (width / 100).max(8);
    let crop_right = text_right
        .saturating_add(horizontal_padding)
        .min(bar_right)
        .max(crop_left.saturating_add(24));
    let vertical_padding = (height / 400).max(2);
    let crop_top = row_top.saturating_sub(vertical_padding);
    let crop_bottom = row_bottom.saturating_add(vertical_padding).min(height);
    let crop_width = crop_right.saturating_sub(crop_left);
    let crop_height = crop_bottom.saturating_sub(crop_top);
    if crop_width < 24 || crop_height == 0 {
        return None;
    }

    let crop =
        image::imageops::crop_imm(image, crop_left, crop_top, crop_width, crop_height).to_image();
    let scale = 4;
    let enlarged = image::imageops::resize(
        &crop,
        crop_width.saturating_mul(scale),
        crop_height.saturating_mul(scale),
        FilterType::Lanczos3,
    );
    let border = scale * 3;
    let mut bordered = image::RgbImage::from_pixel(
        enlarged.width().saturating_add(border * 2),
        enlarged.height().saturating_add(border * 2),
        Rgb([255, 255, 255]),
    );
    image::imageops::replace(
        &mut bordered,
        &enlarged,
        i64::from(border),
        i64::from(border),
    );
    Some((bordered, first_entry))
}
/// Merge highlighted entry for Thot native test module behavior.
///
/// # Parameters
/// - `screen_text`: Value used by this operation.
/// - `highlighted_entry`: Value used by this operation.
fn merge_highlighted_entry(screen_text: &str, highlighted_entry: &str) -> String {
    let highlighted_entry = highlighted_entry.trim();
    let normalized_entry = normalize_menu_line(highlighted_entry);
    if normalized_entry.is_empty() {
        return screen_text.to_owned();
    }
    let mut lines: Vec<&str> = screen_text.lines().collect();
    if lines
        .iter()
        .any(|line| normalize_menu_line(line) == normalized_entry)
    {
        return screen_text.to_owned();
    }
    if let Some(header) = lines
        .iter()
        .position(|line| line.to_lowercase().contains("grub"))
    {
        lines.insert(header + 1, highlighted_entry);
    } else {
        lines.insert(0, highlighted_entry);
    }
    lines.join("\n")
}
/// Normalize menu line for Thot native test module behavior.
///
/// # Parameters
/// - `line`: Value used by this operation.
fn normalize_menu_line(line: &str) -> String {
    line.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
/// Detect boot system for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value used by this operation.
fn detect_boot_system(text: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    let signals: [(&str, &[&str]); 7] = [
        ("grub", &["gnu grub", "grub version", "grub>"]),
        ("isolinux", &["isolinux", "vesamenu.c32"]),
        ("syslinux", &["syslinux", "boot:"]),
        (
            "windows_boot_manager",
            &[
                "windows boot manager",
                "administrador de arranque de windows",
                "gestor d'arrencada del windows",
                "choose an operating system",
                "elige un sistema operativo",
                "trieu un sistema operatiu",
            ],
        ),
        ("systemd_boot", &["systemd-boot", "boot loader entries"]),
        ("refind", &["refind boot manager", "refind boot menu"]),
        (
            "uefi_boot_manager",
            &[
                "boot manager",
                "boot option",
                "gestor de arranque",
                "gestor d'arrencada",
            ],
        ),
    ];
    signals.iter().find_map(|(name, hints)| {
        hints
            .iter()
            .any(|hint| lower.contains(hint))
            .then_some(*name)
    })
}
/// Is menu for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value used by this operation.
fn is_menu(text: &str) -> bool {
    detect_boot_system(text).is_some()
}
/// Available ocr languages for Thot native test module behavior.
///
/// # Parameters
/// - `output`: Value used by this operation.
fn available_ocr_languages(output: &str) -> Vec<&'static str> {
    ["eng", "spa", "cat"]
        .into_iter()
        .filter(|language| output.lines().any(|line| line.trim() == *language))
        .collect()
}
/// Visible menu entries for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value used by this operation.
/// - `_system`: Value used by this operation.
fn visible_menu_entries(text: &str, _system: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            let lower = line.to_lowercase();
            ![
                "gnu grub",
                "grub version",
                "use the",
                "arrow keys",
                "press enter",
                "command line",
                "booting",
                "version ",
                "boot loader",
                "systemd-boot",
                "refind",
            ]
            .iter()
            .any(|hint| lower.contains(hint))
        })
        .take(32)
        .map(str::to_owned)
        .collect()
}
/// Menu candidate stable for Thot native test module behavior.
///
/// # Parameters
/// - `initial_candidate`: Value used by this operation.
/// - `recheck_text`: Value used by this operation.
fn menu_candidate_stable(initial_candidate: bool, recheck_text: Option<&str>) -> bool {
    initial_candidate && recheck_text.is_some_and(is_menu)
}
/// Visible option count for Thot native test module behavior.
///
/// # Parameters
/// - `text`: Value used by this operation.
fn visible_option_count(text: &str) -> usize {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| {
            let line = line.to_ascii_lowercase();
            ![
                "gnu grub",
                "grub version",
                "use the",
                "arrow keys",
                "press enter",
                "command line",
                "booting",
                "version ",
            ]
            .iter()
            .any(|hint| line.contains(hint))
        })
        .count()
}
/// Cleanup attempt for Thot native test module behavior.
///
/// # Parameters
/// - `attempt`: Value used by this operation.
fn cleanup_attempt(attempt: &Attempt) -> Result<Value> {
    let found = match virsh(&["domuuid", &attempt.owner.domain], 20) {
        Ok(found) => found,
        Err(_) if uuid_is_absent(&attempt.owner.uuid)? => {
            fs::remove_dir_all(&attempt.dir)?;
            return Ok(
                json!({"domain_removed":true,"files_removed":true,"domain_already_stopped":true,"stop_method":"guest_exited"}),
            );
        }
        Err(error) => return Err(error),
    };
    if found.trim() != attempt.owner.uuid {
        return Err(invalid("attempt UUID changed; refusing cleanup"));
    }
    let xml = virsh(&["dumpxml", &attempt.owner.uuid], 20)?;
    validate_attempt_xml(&xml, &attempt.owner, &attempt.dir)?;
    let state = virsh(&["domstate", &attempt.owner.uuid], 20)?;
    let stop_method = if matches!(state.trim(), "shut off" | "shutoff") {
        "already_stopped"
    } else {
        virsh(&["destroy", &attempt.owner.uuid], 30)?;
        "destroy"
    };
    fs::remove_dir_all(&attempt.dir)?;
    Ok(json!({"domain_removed":true,"files_removed":true,"stop_method":stop_method}))
}
/// Validate attempt xml for Thot native test module behavior.
///
/// # Parameters
/// - `xml`: Value used by this operation.
/// - `owner`: Value used by this operation.
/// - `dir`: Value used by this operation.
fn validate_attempt_xml(xml: &str, owner: &AttemptOwner, dir: &Path) -> Result<()> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| invalid(e.to_string()))?;
    let domain_name = doc
        .descendants()
        .find(|node| node.has_tag_name("name"))
        .and_then(|node| node.text());
    let uuid = doc
        .descendants()
        .find(|node| node.has_tag_name("uuid"))
        .and_then(|node| node.text());
    if domain_name != Some(owner.domain.as_str()) || uuid != Some(owner.uuid.as_str()) {
        return Err(invalid(
            "attempt identity differs from its ownership record",
        ));
    }
    let disks: Vec<PathBuf> = doc
        .descendants()
        .filter(|n| n.has_tag_name("source") && n.parent().is_some_and(|p| p.has_tag_name("disk")))
        .filter_map(|n| n.attribute("file").map(PathBuf::from))
        .collect();
    if disks != owner.disks
        || disks.is_empty()
        || disks.iter().any(|path| {
            path.parent() != Some(dir)
                || path.canonicalize().ok().as_ref() != Some(path)
                || !owner.disks.contains(path)
        })
    {
        return Err(invalid(
            "attempt disk paths differ from its ownership record",
        ));
    }
    let nvram = doc
        .descendants()
        .find(|node| node.has_tag_name("nvram"))
        .and_then(|node| node.text())
        .map(PathBuf::from);
    if owner.efi != nvram.is_some() {
        return Err(invalid(
            "attempt firmware state differs from its ownership record",
        ));
    }
    if nvram != owner.nvram
        || nvram.as_ref().is_some_and(|path| {
            path.parent() != Some(dir) || path.canonicalize().ok().as_ref() != Some(path)
        })
    {
        return Err(invalid(
            "attempt NVRAM path differs from its ownership record",
        ));
    }
    Ok(())
}
/// Uuid is absent for Thot native test module behavior.
///
/// # Parameters
/// - `uuid`: Value used by this operation.
fn uuid_is_absent(uuid: &str) -> Result<bool> {
    let output = virsh(&["list", "--all", "--uuid"], 20)?;
    Ok(!output.lines().any(|line| line.trim() == uuid))
}
/// Reap attempts for Thot native test module behavior.
///
/// # Parameters
/// - `parent`: Owned libvirt workspace whose capture attempt directories are inspected and reaped.
pub(super) fn reap_attempts(parent: &Path) -> Result<()> {
    let root = parent.join("attempts");
    if !root.exists() {
        return Ok(());
    }
    if root.canonicalize()? != root {
        return Err(invalid("unsafe attempts directory during recovery"));
    }
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        let dir = entry.path();
        if !entry.file_type()?.is_dir() || dir.parent() != Some(root.as_path()) {
            return Err(invalid("unexpected entry in attempts directory"));
        }
        let manifest = dir.join("attempt.json");
        match fs::symlink_metadata(&manifest) {
            Ok(metadata)
                if metadata.file_type().is_symlink()
                    || !metadata.is_file()
                    || metadata.nlink() != 1 =>
            {
                return Err(invalid("invalid attempt ownership record"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::remove_dir_all(&dir)?;
                continue;
            }
            Err(error) => return Err(error.into()),
        }
        let owner: AttemptOwner =
            serde_json::from_str(&read_metadata(&manifest)?).map_err(|e| invalid(e.to_string()))?;
        let expected_prefix = format!(
            "thot-ova-{}-boot-",
            parent.file_name().unwrap_or_default().to_string_lossy()
        );
        if !owner.domain.starts_with(&expected_prefix) {
            return Err(invalid("unexpected attempt domain in ownership record"));
        }
        if !dir.join("domain.xml").exists() {
            fs::remove_dir_all(&dir)?;
            continue;
        }
        let found = match virsh(&["domuuid", &owner.domain], 20) {
            Ok(found) => found,
            Err(_) if uuid_is_absent(&owner.uuid)? => {
                fs::remove_dir_all(&dir)?;
                continue;
            }
            Err(error) => return Err(error),
        };
        if found.trim() != owner.uuid {
            return Err(invalid("orphan attempt UUID mismatch; refusing recovery"));
        }
        let xml = virsh(&["dumpxml", &owner.uuid], 20)?;
        validate_attempt_xml(&xml, &owner, &dir)?;
        let state = virsh(&["domstate", &owner.uuid], 20)?;
        if !matches!(state.trim(), "shut off" | "shutoff") {
            virsh(&["destroy", &owner.uuid], 30)?;
        }
        fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        attempt_space_budget, available_ocr_languages, detect_boot_system, highlighted_row_crop,
        menu_candidate_stable, merge_highlighted_entry, ordinal_is_visible, requested_keys,
        select_menu_position, valid_capture_delay, valid_capture_interval,
        valid_diagnostic_frame_count, visible_menu_entries,
    };
    use std::{cell::RefCell, time::Instant};

    /// Keep sparse boot retries within allocated backing size plus bounded write headroom.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn sparse_boot_attempt_budget_uses_allocated_bytes() {
        assert_eq!(attempt_space_budget(14_910_423_040), 15_984_164_864);
    }

    #[test]
    /// Capture delay stays within the attempt budget for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn capture_delay_stays_within_the_attempt_budget() {
        assert!(valid_capture_delay(0));
        assert!(valid_capture_delay(150_000));
        assert!(!valid_capture_delay(150_001));
    }

    #[test]
    /// Capture interval and diagnostic frame count are bounded for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn capture_interval_and_diagnostic_frame_count_are_bounded() {
        assert!(valid_capture_interval(100));
        assert!(valid_capture_interval(400));
        assert!(valid_capture_interval(2_000));
        assert!(!valid_capture_interval(99));
        assert!(!valid_capture_interval(2_001));
        assert!(valid_diagnostic_frame_count(0));
        assert!(valid_diagnostic_frame_count(56));
        assert!(!valid_diagnostic_frame_count(57));
    }

    #[test]
    /// Menu positions produce one based down and enter sequences for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn menu_positions_produce_one_based_down_and_enter_sequences() {
        assert_eq!(requested_keys(1), ["KEY_ENTER"]);
        assert_eq!(requested_keys(2), ["KEY_DOWN", "KEY_ENTER"]);
        assert_eq!(requested_keys(3), ["KEY_DOWN", "KEY_DOWN", "KEY_ENTER"]);
    }

    #[test]
    /// Menu option count ignores the grub header and help footer for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn menu_option_count_ignores_the_grub_header_and_help_footer() {
        let text = "GNU GRUB version 2.12\nArch Linux\nWindows Boot Manager\nUse the arrow keys to select an entry";
        assert_eq!(visible_menu_entries(text, "grub").len(), 2);
    }

    #[test]
    /// Highlighted grub row is cropped from a bright horizontal bar for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn highlighted_grub_row_is_cropped_from_a_bright_horizontal_bar() {
        let mut frame = image::RgbImage::from_pixel(640, 400, image::Rgb([0, 0, 0]));
        for y in 130..133 {
            for x in 20..620 {
                frame.put_pixel(x, y, image::Rgb([168, 168, 168]));
            }
        }
        for y in 140..158 {
            for x in 20..620 {
                frame.put_pixel(x, y, image::Rgb([168, 168, 168]));
            }
        }
        // Dark glyph-like blocks inside the highlight distinguish text from
        // the gray row while leaving a realistic horizontal selection band.
        for (x0, x1) in [(42, 48), (54, 60), (66, 72), (80, 86), (92, 98)] {
            for y in 144..154 {
                for x in x0..x1 {
                    frame.put_pixel(x, y, image::Rgb([0, 0, 0]));
                }
            }
        }
        let (crop, is_first_entry) =
            highlighted_row_crop(&frame).expect("highlight row should be located");
        assert!(is_first_entry);
        assert!(crop.width() >= 100);
        assert!(crop.width() < 640);
        assert!(crop.height() >= 80);
    }

    #[test]
    /// Highlighted grub row after the first entry is not moved to the top for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn highlighted_grub_row_after_the_first_entry_is_not_moved_to_the_top() {
        let mut frame = image::RgbImage::from_pixel(640, 400, image::Rgb([0, 0, 0]));
        for y in 130..133 {
            for x in 20..620 {
                frame.put_pixel(x, y, image::Rgb([168, 168, 168]));
            }
        }
        for y in 180..198 {
            for x in 20..620 {
                frame.put_pixel(x, y, image::Rgb([168, 168, 168]));
            }
        }
        for y in 184..194 {
            for x in 42..98 {
                frame.put_pixel(x, y, image::Rgb([0, 0, 0]));
            }
        }
        let (_, is_first_entry) =
            highlighted_row_crop(&frame).expect("highlight row should be located");
        assert!(!is_first_entry);
    }

    #[test]
    /// Highlighted row text is inserted before other grub entries once for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn highlighted_row_text_is_inserted_before_other_grub_entries_once() {
        let text = "GNU GRUB version 2.12\n\nAdvanced options for Arch Linux\nWindows Boot Manager";
        let merged = merge_highlighted_entry(text, "Arch Linux");
        assert!(merged.contains("GNU GRUB version 2.12\nArch Linux"));
        assert_eq!(visible_menu_entries(&merged, "grub").len(), 3);
        assert_eq!(
            merge_highlighted_entry(&merged, "Arch Linux"),
            merged,
            "the highlighted entry must not be duplicated"
        );
    }

    #[test]
    /// Selection uses a fake console and captures highlight before enter for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn selection_uses_a_fake_console_and_captures_highlight_before_enter() {
        let sent = RefCell::new(Vec::new());
        let captured_after = RefCell::new(None);
        let (events, captured) = select_menu_position(
            3,
            Instant::now(),
            |key| {
                sent.borrow_mut().push(key.to_owned());
                Ok(())
            },
            || {
                *captured_after.borrow_mut() = Some(sent.borrow().len());
                true
            },
        )
        .unwrap();
        assert_eq!(*sent.borrow(), ["KEY_DOWN", "KEY_DOWN", "KEY_ENTER"]);
        assert_eq!(*captured_after.borrow(), Some(2));
        assert_eq!(events.len(), 3);
        assert!(captured);
    }

    #[test]
    /// Unavailable menu ordinal is left unselected for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn unavailable_menu_ordinal_is_left_unselected() {
        assert!(ordinal_is_visible(3, 3));
        assert!(!ordinal_is_visible(2, 3));
        assert!(!ordinal_is_visible(3, 0));
    }

    #[test]
    /// Disappeared or unreadable menu candidate is not selectable for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn disappeared_or_unreadable_menu_candidate_is_not_selectable() {
        assert!(menu_candidate_stable(
            true,
            Some("GNU GRUB version 2.12\nArch Linux")
        ));
        assert!(!menu_candidate_stable(true, Some("Windows sign-in")));
        assert!(!menu_candidate_stable(true, None));
        assert!(!menu_candidate_stable(false, Some("GNU GRUB version 2.12")));
    }

    #[test]
    /// Supported ocr languages are selected from installed data for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn supported_ocr_languages_are_selected_from_installed_data() {
        assert_eq!(available_ocr_languages("eng\nspa\nosd\n"), ["eng", "spa"]);
        assert!(available_ocr_languages("osd\n").is_empty());
    }

    #[test]
    /// Detects common bootloaders in english spanish and catalan for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn detects_common_bootloaders_in_english_spanish_and_catalan() {
        assert_eq!(detect_boot_system("GNU GRUB version 2.12"), Some("grub"));
        assert_eq!(detect_boot_system("ISOLINUX 6.04 boot:"), Some("isolinux"));
        assert_eq!(
            detect_boot_system("Choose an operating system"),
            Some("windows_boot_manager")
        );
        assert_eq!(
            detect_boot_system("Elige un sistema operativo"),
            Some("windows_boot_manager")
        );
        assert_eq!(
            detect_boot_system("Trieu un sistema operatiu"),
            Some("windows_boot_manager")
        );
        assert_eq!(
            detect_boot_system("Gestor d'arrencada del Windows"),
            Some("windows_boot_manager")
        );
    }

    #[test]
    /// Extracts visible menu lines for yaml result for Thot native test module behavior.
    ///
    /// # Parameters
    /// This function takes no explicit parameters.
    fn extracts_visible_menu_lines_for_yaml_result() {
        let entries = visible_menu_entries(
            "GNU GRUB version 2.12\nDebian GNU/Linux\nWindows Boot Manager\nUse the arrow keys to select",
            "grub",
        );
        assert_eq!(entries, ["Debian GNU/Linux", "Windows Boot Manager"]);
    }
}
