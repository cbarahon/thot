use super::{
    Failure, Ownership, Result, invalid, load_owned_vm, path_str, quote, read_metadata,
    require_space, safe_name, tool, virsh,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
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
    #[serde(default = "default_delay")]
    time_to_capture_ms: u64,
}

fn yes() -> bool {
    true
}
fn default_delay() -> u64 {
    60_000
}
fn default_detection_timeout() -> u64 {
    60_000
}

fn valid_capture_delay(delay_ms: u64) -> bool {
    delay_ms <= 150_000
}

fn requested_keys(position: u32) -> Vec<&'static str> {
    let mut keys = vec!["KEY_DOWN"; position.saturating_sub(1) as usize];
    keys.push("KEY_ENTER");
    keys
}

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

    fn excerpt(&self) -> String {
        self.text
            .chars()
            .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
            .take(500)
            .collect()
    }
}

impl Drop for SerialCapture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        self.input.take();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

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
    let (parent_dir, parent, parent_uuid, parent_xml) = load_owned_vm(&params.name)?;
    let parent_state = virsh(&["domstate", &parent_uuid], 30)?;
    if !matches!(parent_state.trim(), "shut off" | "shutoff") {
        return Err(invalid(
            "boot capture requires the owned baseline VM to be powered off",
        ));
    }
    reap_attempts(&parent_dir)?;
    let out = output_root(request)?;
    let started = Instant::now();
    ctx.progress("boot-attempt-prepare")
        .map_err(|e| Failure::Platform(e.to_string()))?;
    let attempt = prepare_attempt(&parent_dir, &parent, &parent_uuid, &parent_xml)?;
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

fn attempt_resources(owner: &AttemptOwner) -> Value {
    json!({
        "child_domain":owner.domain,
        "disk_overlays":owner.disks.len(),
        "firmware":if owner.efi {"efi"} else {"bios"},
        "firmware_variables_source":if owner.efi {"private copy of the imported baseline"} else {"not applicable for BIOS"},
        "private_firmware_variables":owner.nvram.is_some()
    })
}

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
    fs::create_dir_all(&root)?;
    let canonical = root.canonicalize()?;
    if !canonical.starts_with("/run/thot/outputs/attempts") {
        return Err(invalid("unsafe output directory"));
    }
    for (role, path) in [
        ("menu", "menu.png"),
        ("selected_highlight", "selected-highlight.png"),
        ("post_selection", "post-selection.png"),
        ("last_frame", "last-frame.png"),
    ] {
        let output = canonical.join(path);
        match fs::symlink_metadata(&output) {
            Ok(_) => {
                return Err(invalid(format!(
                    "output artifact path already exists: {path}"
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if request
            .output_specs
            .iter()
            .any(|spec| spec.role == role && spec.path != path)
        {
            return Err(invalid(format!("output role {role} must use path {path}")));
        }
    }
    Ok(Some(canonical))
}

fn prepare_attempt(
    parent_dir: &Path,
    parent: &Ownership,
    parent_uuid: &str,
    parent_xml: &str,
) -> Result<Attempt> {
    let uuid = fs::read_to_string("/proc/sys/kernel/random/uuid")?
        .trim()
        .to_owned();
    let short = uuid.replace('-', "");
    let attempts = parent_dir.join("attempts");
    fs::create_dir_all(&attempts)?;
    if attempts.canonicalize()? != attempts {
        return Err(invalid("unsafe attempts directory"));
    }
    let dir = attempts.join(&short);
    fs::create_dir(&dir)?;
    let required_space = parent.disk_paths.iter().try_fold(0_u64, |total, path| {
        virtual_disk_size(path).map(|size| total.saturating_add(size))
    })?;
    require_space(&dir, required_space.saturating_add(1024 * 1024 * 1024))?;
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
        )?;
        fs::set_permissions(&overlay, fs::Permissions::from_mode(0o600))?;
        disks.push(overlay);
    }
    let nvram = if parent.efi {
        let source = parent_dir.join("nvram.fd");
        let target = dir.join("nvram.fd");
        if !source.is_file() {
            return Err(invalid("initial EFI variables are missing"));
        }
        fs::copy(source, &target)?;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600))?;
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
    )?;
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
    fs::write(&xml_path, xml)?;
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

fn run_attempt(
    attempt: &Attempt,
    params: &BootCaptureParams,
    out: &Option<PathBuf>,
    began: Instant,
    ctx: &mut TestContext<'_>,
) -> Result<Value> {
    ctx.progress("boot-attempt-start")
        .map_err(|e| Failure::Platform(e.to_string()))?;
    // The VNC endpoint is available while paused. Capture once before resume,
    // then sample the early boot transition from the armed framebuffer.
    let mut last_frame = false;
    let mut sample_frame = false;
    let mut capture_diagnostic = None;
    let mut serial = SerialCapture::start(&attempt.owner.uuid);
    let mut serial_menu_seen = false;
    let mut serial_excerpt = String::new();
    if let Some(root) = out {
        match screenshot(&attempt.owner.uuid, &root.join("last-frame.png")) {
            Ok(()) => last_frame = true,
            Err(error) => {
                capture_diagnostic = Some(format!("initial framebuffer capture failed: {error:?}"))
            }
        }
    }
    virsh(&["resume", &attempt.owner.uuid], 20)?;
    let startup_deadline = Instant::now() + Duration::from_millis(params.detection_timeout_ms);
    let mut menu_frame = false;
    let mut detection = "framebuffer_text";
    let mut recognized_text = String::new();
    let ocr_languages = Command::new("timeout")
        .args(["2", "tesseract", "--list-langs"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| available_ocr_languages(&String::from_utf8_lossy(&output.stdout)));
    let Some(ocr_languages) = ocr_languages.filter(|languages| !languages.is_empty()) else {
        let frame = out.as_ref().map(|root| root.join("last-frame.png"));
        if let Some(path) = &frame {
            match screenshot(&attempt.owner.uuid, path) {
                Ok(()) => last_frame = true,
                Err(error) => {
                    capture_diagnostic = Some(format!("framebuffer capture failed: {error:?}"))
                }
            }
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
            },
        ));
    };
    let mut detected_system = None;
    while Instant::now() < startup_deadline {
        let sample_started = Instant::now();
        if let Some(console) = &mut serial {
            serial_menu_seen |= console.sample();
            serial_excerpt = console.excerpt();
        }
        if let Some(root) = out {
            let path = root.join("last-frame.png");
            match screenshot(&attempt.owner.uuid, &path) {
                Ok(()) => {
                    last_frame = true;
                    sample_frame = true;
                    let text = ocr(&path, &ocr_languages);
                    if let Some(system) = detect_boot_system(&text) {
                        recognized_text = text.chars().take(500).collect();
                        detected_system = Some(system);
                        menu_frame = true;
                        if serial_menu_seen {
                            detection = "serial_timing+framebuffer_ocr";
                        }
                        if params.boot_capture {
                            fs::copy(&path, root.join("menu.png"))?;
                        }
                        break;
                    }
                }
                Err(error) => {
                    capture_diagnostic = Some(format!("framebuffer sampling failed: {error:?}"))
                }
            }
        } else {
            // Without ABI-v2 artifact transport, retain the no-blind-input invariant.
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
                },
            ));
        }
        thread::sleep(Duration::from_millis(400).saturating_sub(sample_started.elapsed()));
    }
    if !menu_frame {
        if !sample_frame {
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
            "timing":{"detection_timeout_ms":params.detection_timeout_ms,"elapsed_ms":began.elapsed().as_millis()},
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
            },
        ));
    }
    let root = out.as_ref().expect("output root checked");
    let current = root.join("last-frame.png");
    let recheck_text = match screenshot(&attempt.owner.uuid, &current) {
        Ok(()) => {
            last_frame = true;
            Some(ocr(&current, &ocr_languages))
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
            match screenshot(&attempt.owner.uuid, &root.join("selected-highlight.png")) {
                Ok(()) => true,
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
    let post_result = screenshot(&attempt.owner.uuid, &post);
    let post_frame = post_result.is_ok();
    let post_diagnostic = post_result
        .err()
        .map(|error| format!("post-selection capture failed: {error:?}"));
    if post_frame {
        let _ = fs::copy(&post, root.join("last-frame.png"));
    }
    // Stop before returning, with the cleanup path also enforcing this on errors.
    let selected_text = if post_frame {
        ocr(&post, &ocr_languages)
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
}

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
        "frames":{"menu":partial.menu && params.boot_capture,"selected_highlight":false,"post_selection":false,"last_frame":partial.last},"stop_method":"forced_destroy_by_cleanup"})
}

fn screenshot(uuid: &str, path: &Path) -> Result<()> {
    let p = path_str(path)?;
    virsh(&["screenshot", uuid, "--file", p], 10)?;
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > 8 * 1024 * 1024 {
        return Err(invalid("screenshot exceeds the 8 MiB frame limit"));
    }
    Ok(())
}

fn virtual_disk_size(path: &Path) -> Result<u64> {
    let output = tool("qemu-img", &["info", "--output=json", path_str(path)?], 30)?;
    let info: Value = serde_json::from_str(&output)
        .map_err(|error| invalid(format!("invalid qemu-img info output: {error}")))?;
    info.get("virtual-size")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("qemu-img info omitted the virtual disk size"))
}

fn ocr(path: &Path, languages: &[&str]) -> String {
    let languages = languages.join("+");
    match Command::new("timeout")
        .arg("2")
        .arg("tesseract")
        .arg(path)
        .arg("stdout")
        .args(["-l", &languages])
        .output()
    {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).into_owned()
        }
        _ => String::new(),
    }
}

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

fn is_menu(text: &str) -> bool {
    detect_boot_system(text).is_some()
}

fn available_ocr_languages(output: &str) -> Vec<&'static str> {
    ["eng", "spa", "cat"]
        .into_iter()
        .filter(|language| output.lines().any(|line| line.trim() == *language))
        .collect()
}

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

fn menu_candidate_stable(initial_candidate: bool, recheck_text: Option<&str>) -> bool {
    initial_candidate && recheck_text.is_some_and(is_menu)
}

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

fn uuid_is_absent(uuid: &str) -> Result<bool> {
    let output = virsh(&["list", "--all", "--uuid"], 20)?;
    Ok(!output.lines().any(|line| line.trim() == uuid))
}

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
        available_ocr_languages, detect_boot_system, menu_candidate_stable, ordinal_is_visible,
        requested_keys, select_menu_position, valid_capture_delay, visible_menu_entries,
    };
    use std::{cell::RefCell, time::Instant};

    #[test]
    fn capture_delay_stays_within_the_attempt_budget() {
        assert!(valid_capture_delay(0));
        assert!(valid_capture_delay(150_000));
        assert!(!valid_capture_delay(150_001));
    }

    #[test]
    fn menu_positions_produce_one_based_down_and_enter_sequences() {
        assert_eq!(requested_keys(1), ["KEY_ENTER"]);
        assert_eq!(requested_keys(2), ["KEY_DOWN", "KEY_ENTER"]);
        assert_eq!(requested_keys(3), ["KEY_DOWN", "KEY_DOWN", "KEY_ENTER"]);
    }

    #[test]
    fn menu_option_count_ignores_the_grub_header_and_help_footer() {
        let text = "GNU GRUB version 2.12\nArch Linux\nWindows Boot Manager\nUse the arrow keys to select an entry";
        assert_eq!(visible_menu_entries(text, "grub").len(), 2);
    }

    #[test]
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
    fn unavailable_menu_ordinal_is_left_unselected() {
        assert!(ordinal_is_visible(3, 3));
        assert!(!ordinal_is_visible(2, 3));
        assert!(!ordinal_is_visible(3, 0));
    }

    #[test]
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
    fn supported_ocr_languages_are_selected_from_installed_data() {
        assert_eq!(available_ocr_languages("eng\nspa\nosd\n"), ["eng", "spa"]);
        assert!(available_ocr_languages("osd\n").is_empty());
    }

    #[test]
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
    fn extracts_visible_menu_lines_for_yaml_result() {
        let entries = visible_menu_entries(
            "GNU GRUB version 2.12\nDebian GNU/Linux\nWindows Boot Manager\nUse the arrow keys to select",
            "grub",
        );
        assert_eq!(entries, ["Debian GNU/Linux", "Windows Boot Manager"]);
    }
}
