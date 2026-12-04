pub mod settings;
use sha2::{Digest, Sha256, Sha512};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use thot_core::{sandbox_contracts::*, sandbox_project::*, sandbox_protocol::*};
use thot_delivery::{DeliveryInfo, build_agent, default_student_input_root};

// KVM's asynchronous page-fault path can leave nested guest vCPUs stuck in
// kvm_async_pf_task_wait_schedule on some hosts. This is a platform-owned
// boot policy for the Alpine guest that runs nested KVM, not the OVA guest.
const KVM_ALPINE_PREPARATION_REVISION: u32 = 3;
const KVM_ALPINE_REQUIRED_KERNEL_ARGUMENTS: &[&str] = &["no-kvmapf"];
const KVM_ALPINE_KERNEL_ARGUMENT_SETUP: &str = r#"
# Keep Thot's nested-KVM workaround in Alpine's source configuration so
# update-extlinux preserves it when kernel packages are upgraded.
if [ ! -f /etc/update-extlinux.conf ] || ! grep -q '^default_kernel_opts="' /etc/update-extlinux.conf; then
  echo 'Alpine extlinux kernel options are unavailable' >&2
  exit 1
fi
if ! grep -Eq '^default_kernel_opts="([^"]* )?no-kvmapf([[:space:]]|")' /etc/update-extlinux.conf; then
  if ! sed -i '/^default_kernel_opts="/ s/"$/ no-kvmapf"/' /etc/update-extlinux.conf; then
    echo 'cannot persist no-kvmapf in update-extlinux.conf' >&2
    exit 1
  fi
fi
if ! update-extlinux; then
  echo 'cannot regenerate Alpine extlinux configuration' >&2
  exit 1
fi
if ! grep -Eq '^[[:space:]]*APPEND[[:space:]].*[[:space:]]no-kvmapf([[:space:]]|$)' /boot/extlinux.conf; then
  echo 'no-kvmapf is missing from generated Alpine kernel command line' >&2
  exit 1
fi
grep -E '^[[:space:]]*APPEND[[:space:]]' /boot/extlinux.conf > /var/lib/thot-preparation/kernel-command-line.txt || exit 1
"#;
thread_local! {
    static TEMP_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    static HOST_TIMEOUT: std::cell::Cell<u32> = const { std::cell::Cell::new(300) };
}
fn host_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new("timeout");
    cmd.arg("--kill-after=5s")
        .arg(HOST_TIMEOUT.get().to_string())
        .arg(program);
    if std::env::var_os("LIBVIRT_DEFAULT_URI").is_none() {
        cmd.env("LIBVIRT_DEFAULT_URI", "qemu:///system");
    }
    TEMP_DIR.with(|v| {
        if let Some(p) = v.borrow().as_ref() {
            cmd.env("TMPDIR", p);
        }
    });
    cmd
}
fn progress(message: impl std::fmt::Display) {
    eprintln!(
        "{}  {}",
        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        message
    );
}

pub fn run_project(
    project_path: &std::path::Path,
    agent_path: &std::path::Path,
) -> Result<(), String> {
    run_with_id(project_path, agent_path, uuid::Uuid::new_v4(), None)
}
pub fn run_with_id(
    project_path: &std::path::Path,
    agent_path: &std::path::Path,
    id: uuid::Uuid,
    delivery: Option<&str>,
) -> Result<(), String> {
    validate_project(project_path)?;
    let mut repository = None;
    let result = execute_project(project_path, agent_path, id, delivery, &mut repository);
    if let Err(error) = &result
        && let Some(mut repo) = repository
    {
        repo.mark_failed(error)?;
    }
    result
}

/// Validate a sandbox project through the same settings, operation resolver,
/// binding compiler and effective-plan path used immediately before execution.
pub struct ProjectValidation {
    pub config: SandboxProject,
    pub runtime: settings::Runtime,
    pub effective_plan: serde_json::Value,
}

pub fn validate_project(project_path: &Path) -> Result<ProjectValidation, String> {
    let project = project_path
        .canonicalize()
        .map_err(|error| format!("cannot resolve project directory: {error}"))?;
    let (config, runtime) = settings::load(&project)?;
    validate_builtins(&project, &config)?;
    let effective_plan = effective_test_plan(&project, &config)?;
    Ok(ProjectValidation {
        config,
        runtime,
        effective_plan,
    })
}

/// Verify that every operation advertised by an installed distribution has
/// one valid target, manifest and digest-checked executable.
pub fn validate_distribution(root: &Path, target: &str) -> Result<(), String> {
    use std::{collections::BTreeMap, os::unix::fs::PermissionsExt};

    if target != ALPINE_NATIVE_TARGET {
        return Err(format!("unsupported native distribution target `{target}`"));
    }
    let root = root
        .canonicalize()
        .map_err(|error| format!("cannot resolve distribution directory: {error}"))?;
    let bytes = read_project_file_bounded(&root, "catalogue.json", 1024 * 1024)?;
    let catalogue: InstalledCatalogue =
        serde_json::from_slice(&bytes).map_err(|error| format!("invalid catalogue: {error}"))?;
    if catalogue.0.is_empty() {
        return Err("native catalogue contains no operations".into());
    }
    let mut identities = BTreeMap::<String, (String, String)>::new();
    for (operation, entry) in &catalogue.0 {
        validate_catalogue_entry(operation, entry)?;
        if entry.target != target {
            return Err(format!(
                "operation `{operation}` targets `{}`, expected `{target}`",
                entry.target
            ));
        }
        let valid_operation = operation.split_once('/').is_some_and(|(family, name)| {
            !family.is_empty()
                && !name.is_empty()
                && family
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
                && !name.contains('/')
        });
        if !valid_operation || operation.starts_with("extern/") {
            return Err(format!("invalid packaged operation `{operation}`"));
        }
        let package_path = project_input(&root, &entry.package)?;
        let metadata = fs::symlink_metadata(&package_path)
            .map_err(|error| format!("cannot inspect package `{}`: {error}", entry.package))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(format!("package `{}` is not a regular file", entry.package));
        }
        #[cfg(unix)]
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(format!("package `{}` is not executable", entry.package));
        }
        let package = read_project_file_bounded(&root, &entry.package, 512 * 1024 * 1024)?;
        let manifest_bytes = read_project_file_bounded(&root, &entry.manifest, 1024 * 1024)?;
        let manifest: TestModuleManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|error| format!("invalid manifest `{}`: {error}", entry.manifest))?;
        let reference = manifest.reference().map_err(|error| error.to_string())?;
        manifest
            .verify_package_bytes(&package)
            .map_err(|error| error.to_string())?;
        if reference.module_id != entry.module_id
            || reference.package_sha256 != format!("{:x}", Sha256::digest(&package))
            || reference.capabilities != entry.capabilities
            || !reference
                .capabilities
                .iter()
                .any(|capability| capability.id == "module.native-args" && capability.version == 2)
            || !reference.capabilities.iter().any(|capability| {
                capability.id == "module.linux-x86_64-elf" && capability.version == 1
            })
        {
            return Err(format!(
                "catalogue metadata for `{operation}` does not match its manifest"
            ));
        }
        let identity = (reference.version, reference.package_sha256);
        if let Some(previous) = identities.insert(entry.module_id.clone(), identity.clone())
            && previous != identity
        {
            return Err(format!(
                "module `{}` is advertised with conflicting versions or package digests",
                entry.module_id
            ));
        }
    }
    Ok(())
}

fn execute_project(
    project_path: &std::path::Path,
    agent_path: &std::path::Path,
    id: uuid::Uuid,
    delivery: Option<&str>,
    repository: &mut Option<thot_engine::sandbox_repository::ProjectRunRepository>,
) -> Result<(), String> {
    let project = project_path.canonicalize().map_err(|e| e.to_string())?;
    progress("Loading project and checking submission inventory");
    let (mut config, runtime) = settings::load(&project)?;
    if let Some(path) = delivery {
        config.delivery_agent = Some(DeliveryAgentConfig::Local {
            path: Some(path.to_owned()),
        });
    }
    HOST_TIMEOUT.set(runtime.host_command_timeout_seconds);
    let config_bytes = serde_yaml::to_string(&config)
        .map_err(|e| e.to_string())?
        .into_bytes();
    let p = &config.sandbox_platforms[0];
    let preparation_scripts = resolve_preparation_scripts(&project, p)?;
    let input_root = default_student_input_root(&config);
    let mut delivery_agent = build_agent(
        config.delivery_agent.as_ref(),
        &project,
        config.delivery_folder.as_deref(),
        input_root.as_deref(),
        &config.delivery_limits,
    )
    .map_err(|error| error.to_string())?;
    let delivery_inventory = delivery_agent.list().map_err(|error| error.to_string())?;
    let roster = load_roster(
        &project,
        &config,
        p.lifecycle.student_clone.name_prefix.as_str(),
        &delivery_inventory,
    )?;
    // Native tests are scheduled from their binding plan. A scalar-only test
    // therefore needs a VM even when the student has no file assignments.
    let mut needs_vm =
        !roster.is_empty() && !p.tests.is_empty() && config.schema_version != "thot.dev/v4";
    let test_modules = if p.tests.iter().any(|test| test.builtin.is_some()) {
        resolve_test_modules(&project, p)?
    } else {
        Default::default()
    };
    if config.schema_version == "thot.dev/v4" {
        for test in &p.tests {
            let Some(module) = test_modules.get(&test.id) else {
                continue;
            };
            if module.parameter_specs.is_empty() {
                needs_vm = true;
                continue;
            }
            let Some(operation) = test.builtin.as_ref() else {
                continue;
            };
            let catalog = std::collections::BTreeMap::from([(
                operation.clone(),
                module.parameter_specs.clone(),
            )]);
            let templates = thot_engine::test_binding::compile_tests(
                std::slice::from_ref(test),
                &config.schema_version,
                &catalog,
            )?;
            for entry in &roster {
                if let Some(template) = templates.first() {
                    match thot_engine::test_binding::bind_task(
                        template,
                        &entry.context.properties,
                        &entry.context.origins,
                    ) {
                        Ok(thot_engine::test_binding::BindingOutcome::Ready(_)) => {
                            needs_vm = true;
                        }
                        Ok(thot_engine::test_binding::BindingOutcome::MissingRequired(_)) => (),
                        Err(error) => return Err(format!("{}: {error}", test.id)),
                    }
                }
            }
        }
    }
    if config.schema_version == "thot.dev/v4"
        && p.tests.iter().any(|test| test.builtin.is_none())
        && !roster.is_empty()
    {
        needs_vm = true;
    }
    let protocol = ALPINE_PROTOCOL_VERSION;
    let agent = if needs_vm {
        for input in &p.inputs {
            if let Some(path) = &input.path {
                let _ = project_input(&project, path)?;
            }
        }
        progress("Checking KVM host tools, memory and libvirt network");
        preflight_host(p.lifecycle.template_vm.memory_mib)?;
        let agent = agent_path
            .canonicalize()
            .map_err(|error| format!("guest agent binary unavailable: {error}"))?;
        progress("Checking the installed guest agent");
        let agent_version = host_command(&agent)
            .arg("--version")
            .output()
            .map_err(|error| format!("cannot execute the Alpine guest agent: {error}"))?;
        let installed = String::from_utf8_lossy(&agent_version.stdout);
        let expected = format!("{} protocol={protocol}", p.lifecycle.agent.version);
        if !agent_version.status.success() || installed.trim() != expected {
            return Err(format!(
                "guest agent version mismatch; project requires {expected}"
            ));
        }
        Some(agent)
    } else {
        None
    };
    let evaluation_id = id.to_string();
    let snapshot_files = vec![
        ("configuration.thot.yaml".to_owned(), config_bytes),
        (
            "authored-configuration.yaml".to_owned(),
            read_project_file(&project, "configuration.thot.yaml")?,
        ),
        (
            config.students_file.clone(),
            read_project_file(&project, &config.students_file)?,
        ),
        (
            config.assignments_file.clone(),
            read_project_file(&project, &config.assignments_file)?,
        ),
    ];
    let run_repository = repository.insert(
        thot_engine::sandbox_repository::ProjectRunRepository::begin(
            &project,
            &evaluation_id,
            &config.project_id,
            &snapshot_files,
        )?,
    );
    let result_dir = run_repository.run_dir().to_path_buf();
    run_repository.start()?;
    for module in test_modules.values() {
        let manifest_artifact =
            run_repository.put_artifact(&module.manifest_bytes, "application/json", true)?;
        let package_artifact = run_repository.put_artifact(
            &module.package_bytes,
            if module.guest_path.ends_with(".sh") {
                "text/x-shellscript"
            } else {
                "application/octet-stream"
            },
            true,
        )?;
        run_repository.append_event(
            "test_module.pinned",
            serde_json::json!({
                "module_id": module.reference.module_id,
                "version": module.reference.version,
                "package_sha256": module.reference.package_sha256,
                "capabilities": module.reference.capabilities,
                "manifest_artifact": manifest_artifact,
                "package_artifact": package_artifact
            }),
        )?;
    }
    let root = runtime.storage_root;
    let baseline_disk = root.join(format!("{}.qcow2", p.lifecycle.project_clone.name));
    let _lock = if needs_vm {
        fs::create_dir_all(&root)
            .map_err(|e| format!("cannot create storage {}: {e}", root.display()))?;
        let temp_dir = runtime.temp_dir.unwrap_or_else(|| root.join("tmp"));
        fs::create_dir_all(&temp_dir)
            .map_err(|e| format!("cannot create {}: {e}", temp_dir.display()))?;
        TEMP_DIR.with(|v| *v.borrow_mut() = Some(temp_dir.clone()));
        let lock = RunLock::acquire(root.join(".thot-alpine.lock"))?;
        let removed = clean_stale_delivery_temps(&temp_dir)?;
        if removed > 0 {
            let unit = if removed == 1 {
                "directory"
            } else {
                "directories"
            };
            progress(format!(
                "Removed {removed} abandoned delivery staging {unit}"
            ));
        }
        check_disk_capacity(&root)?;
        prepare_baseline(
            &root,
            &baseline_disk,
            p,
            &config.project_id,
            &preparation_scripts,
            run_repository,
        )?;
        Some(lock)
    } else {
        None
    };
    let mut domain_names = std::collections::HashSet::new();
    let mut delivery_digests = std::collections::HashMap::new();
    let total = roster.len();
    let unassigned = roster
        .iter()
        .filter(|entry| entry.selections.is_empty())
        .count();
    let mut students_with_failed_tests = 0;
    for (index, entry) in roster.into_iter().enumerate() {
        let id = entry.context.student_id.clone();
        let selections = entry.selections;
        // Bindings select resources by stable locator, preserving each
        // assignment's identity and order through staging.
        let mut needed = std::collections::HashSet::new();
        let mut student_has_runnable_test = config.schema_version == "thot.dev/v4"
            && p.tests.iter().any(|test| test.builtin.is_none());
        if config.schema_version == "thot.dev/v4" {
            for test in &p.tests {
                let (Some(operation), Some(module)) =
                    (test.builtin.as_ref(), test_modules.get(&test.id))
                else {
                    continue;
                };
                if module.parameter_specs.is_empty() {
                    student_has_runnable_test = true;
                    continue;
                }
                let specs = std::collections::BTreeMap::from([(
                    operation.clone(),
                    module.parameter_specs.clone(),
                )]);
                let templates = thot_engine::test_binding::compile_tests(
                    std::slice::from_ref(test),
                    &config.schema_version,
                    &specs,
                )?;
                if let Some(template) = templates.first()
                    && let thot_engine::test_binding::BindingOutcome::Ready(task) =
                        thot_engine::test_binding::bind_task(
                            template,
                            &entry.context.properties,
                            &entry.context.origins,
                        )
                        .map_err(|error| error.to_string())?
                {
                    student_has_runnable_test = true;
                    for locator in bound_resource_locators(&task) {
                        if let Some(position) = selections
                            .iter()
                            .position(|selected| selected_locator(selected) == locator)
                        {
                            needed.insert(position);
                        }
                    }
                }
            }
        } else {
            needed.extend(0..selections.len());
            student_has_runnable_test = !p.tests.is_empty();
        }
        let has_assignments = !selections.is_empty();
        if !student_has_runnable_test {
            let results = p
                .tests
                .iter()
                .map(|test| (test.id.clone(), not_delivered(test)))
                .collect();
            if persist_student_result(
                run_repository,
                p,
                StudentResult {
                    id: &id,
                    run_id: &evaluation_id,
                    has_assignments,
                    results,
                    provenances: Vec::new(),
                    cleanup_status: "not_required",
                    infrastructure_pending: false,
                },
            )? {
                students_with_failed_tests += 1;
            }
            continue;
        }
        let agent = agent
            .as_ref()
            .ok_or("guest agent unavailable for runnable tests")?;
        let declared_bytes = selections
            .iter()
            .enumerate()
            .filter(|(position, _)| needed.contains(position))
            .fold(0u64, |total, (_, item)| {
                total.saturating_add(item.info.size_bytes)
            });
        if declared_bytes > config.delivery_limits.max_bytes {
            return Err(format!(
                "{id}: assigned deliveries exceed the configured byte limit"
            ));
        }
        if p.inputs.iter().any(|input| {
            let destination = input.copy_to.replace("{student_id}", &id);
            let normalized = Path::new(&destination).components().collect::<PathBuf>();
            ["/work/.thot/deliveries", "/work/.thot/inputs"]
                .iter()
                .map(Path::new)
                .any(|reserved| {
                    normalized.starts_with(reserved) || reserved.starts_with(&normalized)
                })
        }) {
            return Err(format!(
                "{id}: configured input destination overlaps a reserved student input path"
            ));
        }
        progress(format!(
            "Student {}/{} ({id}): preparing delivery set",
            index + 1,
            total
        ));
        let domain = format!(
            "{}-{}",
            p.lifecycle.student_clone.name_prefix,
            id.replace(|c: char| !c.is_ascii_alphanumeric(), "-")
        );
        if domain.len() > 55 || !domain_names.insert(domain.clone()) {
            return Err(format!(
                "student IDs produce an invalid or duplicate libvirt name `{domain}`"
            ));
        }
        let disk = root.join(format!("{domain}.qcow2"));
        if disk_in_use(&disk)? {
            let _ = run(&["virsh", "destroy", &domain]);
            let _ = run(&["virsh", "undefine", &domain, "--nvram"]);
            if disk_in_use(&disk)? {
                return Err(format!(
                    "refusing to replace student disk `{}` while domain `{domain}` still references it",
                    disk.display()
                ));
            }
        }
        let _ = fs::remove_file(&disk);
        run(&[
            "qemu-img",
            "create",
            "-f",
            "qcow2",
            "-F",
            "qcow2",
            "-b",
            baseline_disk.to_str().unwrap(),
            disk.to_str().unwrap(),
        ])?;
        let mut cleanup = StudentCleanup {
            domain: domain.clone(),
            disk: disk.clone(),
            seed: None,
            work: None,
        };
        let run_id = evaluation_id.clone();
        let unit_id = format!("{run_id}-{id}");
        let token = new_session_token()?;
        let port = 49152
            + (u16::from_le_bytes([
                *token.as_bytes().first().unwrap_or(&1),
                *token.as_bytes().get(1).unwrap_or(&2),
            ]) % 16383);
        let listener = vsock_listener(port)?;
        let work = root.join(format!("seed-{id}"));
        fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let agent_bytes = fs::read(agent).map_err(|e| e.to_string())?;
        let mut user = String::from(
            "#cloud-config\nusers:\n  - default\n  - name: thot-student\n    uid: 1001\n    primary_group: thot-student\n    groups: [thot-student]\n    shell: /bin/ash\n    lock_passwd: true\n    sudo: []\nwrite_files:\n  - path: /usr/local/bin/thot-alpine-agent\n    permissions: '0755'\n    encoding: b64\n    content: ",
        );
        user.push_str(&base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            agent_bytes,
        ));
        user.push_str("\n  - path: /etc/thot-agent-token\n    permissions: '0400'\n    content: ");
        user.push_str(&yaml_quote(&token));
        user.push_str(
            "\nruncmd:\n  - [mkdir, -p, /work]\n  - [/usr/local/bin/thot-alpine-agent, '2', '",
        );
        user.push_str(&port.to_string());
        user.push_str("', /etc/thot-agent-token, '");
        user.push_str(&run_id);
        user.push_str("', '");
        user.push_str(&unit_id);
        user.push_str("']\n");
        fs::write(work.join("user-data"), user).map_err(|e| e.to_string())?;
        fs::write(
            work.join("meta-data"),
            format!("instance-id: {domain}\nlocal-hostname: {domain}\n"),
        )
        .map_err(|e| e.to_string())?;
        let seed = root.join(format!("seed-{id}.iso"));
        cleanup.seed = Some(seed.clone());
        cleanup.work = Some(work.clone());
        run(&[
            "cloud-localds",
            seed.to_str().unwrap(),
            work.join("user-data").to_str().unwrap(),
            work.join("meta-data").to_str().unwrap(),
        ])?;
        let seed_disk = format!("{},device=cdrom", seed.display());
        run(&[
            "virt-install",
            "--name",
            &domain,
            "--import",
            "--osinfo",
            "generic",
            "--memory",
            &p.lifecycle.template_vm.memory_mib.to_string(),
            "--vcpus",
            &p.lifecycle.template_vm.vcpu.to_string(),
            "--cpu",
            "host-passthrough",
            "--disk",
            disk.to_str().unwrap(),
            "--disk",
            &seed_disk,
            "--network",
            "none",
            "--vsock",
            "cid.auto=yes",
            "--graphics",
            "none",
            "--noautoconsole",
        ])?;
        progress(format!("{id}: waiting for the Alpine guest agent"));
        socket_deadline(&listener, runtime.guest_boot_timeout_seconds)?;
        let (mut stream, peer) = accept_vsock(&listener, runtime.guest_boot_timeout_seconds)?;
        socket_deadline(&stream, runtime.agent_idle_seconds)?;
        if peer == libc::VMADDR_CID_ANY {
            return Err("unexpected wildcard VSOCK peer CID".into());
        }
        let handshake = HandshakeRequest {
            protocol_version: protocol,
            run_id: run_id.clone(),
            student_unit_id: unit_id.clone(),
            expected_peer_cid: "2".into(),
            nonce: uuid::Uuid::new_v4().to_string(),
            secret: token.clone(),
        };
        write_frame(&mut stream, &AgentRequest::Handshake(handshake.clone()))
            .map_err(|e| e.to_string())?;
        let response: AgentResponse = read_frame(&mut stream).map_err(|e| e.to_string())?;
        let guest_capabilities = match response {
            AgentResponse::Handshake(answer)
                if answer.protocol_version == protocol && answer.nonce == handshake.nonce =>
            {
                if answer.native_target.as_deref() != Some(ALPINE_NATIVE_TARGET) {
                    return Err("guest agent lacks the installed native module target".into());
                }
                answer.capabilities
            }
            _ => return Err("agent handshake rejected".into()),
        };
        if !guest_capabilities
            .iter()
            .any(|c| c.id == "task.progress" && c.version == 1)
        {
            return Err("the Alpine agent lacks task heartbeats; install the guest agent shipped with this CLI".into());
        }
        for module in test_modules.values() {
            for required in &module.reference.capabilities {
                if !guest_capabilities.iter().any(|available| {
                    available.id == required.id && available.version == required.version
                }) {
                    return Err(format!(
                        "guest agent lacks required module capability {}@{}; refusing execution",
                        required.id, required.version
                    ));
                }
            }
        }
        let offered = if test_modules.is_empty() {
            Default::default()
        } else {
            let deadline =
                Instant::now() + Duration::from_secs(runtime.transfer_timeout_seconds.into());
            negotiate_modules(&mut stream, &run_id, &unit_id, p, &test_modules, deadline)?
        };
        let mut staging_budget = StagingBudget::new(
            config
                .delivery_limits
                .max_bytes
                .saturating_add(32 * 1024 * 1024),
            config.delivery_limits.max_files.saturating_add(100),
            runtime.transfer_timeout_seconds,
        );
        let mut delivery_budget = StagingBudget::new(
            config.delivery_limits.max_bytes,
            config.delivery_limits.max_files,
            runtime.transfer_timeout_seconds,
        );
        let mut provenances = Vec::with_capacity(selections.len());
        let mut guest_paths_by_locator = std::collections::BTreeMap::new();
        for (position, selected) in selections.iter().enumerate() {
            if !needed.contains(&position) {
                continue;
            }
            let intake = TemporaryDirectory::create()?;
            let destination = intake.0.join("submission");
            let acquired = match &selected.selector {
                DeliverySelector::Name(name) => {
                    delivery_agent.get_for_execution(name.as_str(), &destination)
                }
                DeliverySelector::ProviderId(id) => {
                    delivery_agent.get_by_id_for_execution(id.as_str(), &destination)
                }
            }
            .map_err(|error| error.to_string())?;
            let result = (|| {
                if acquired.info != selected.info {
                    return Err(format!(
                        "{id}: delivery {:?} changed after inventory",
                        selected.info.name
                    ));
                }
                let expected_digest = delivery_digests
                    .entry(selected.selector.clone())
                    .or_insert_with(|| acquired.sha256.clone());
                if *expected_digest != acquired.sha256 {
                    return Err(format!(
                        "{id}: shared delivery {:?} changed since its first acquisition",
                        selected.info.name
                    ));
                }
                let guest_path = format!("/work/.thot/inputs/{}", position + 1);
                delivery_budget.deadline =
                    Instant::now() + Duration::from_secs(runtime.transfer_timeout_seconds.into());
                stage_input(
                    &mut stream,
                    &acquired.path,
                    &guest_path,
                    &mut delivery_budget,
                )?;
                let provenance = DeliveryProvenance {
                    source_kind: match config.delivery_agent.as_ref() {
                        Some(DeliveryAgentConfig::Gdrive { .. }) => "gdrive",
                        _ => "local",
                    }
                    .into(),
                    selector: match &selected.selector {
                        DeliverySelector::Name(value) | DeliverySelector::ProviderId(value) => {
                            value.clone()
                        }
                    },
                    provider_id: acquired.info.provider_id.clone(),
                    revision: acquired.info.revision.clone(),
                    name: acquired.info.name.clone(),
                    mime_type: acquired.info.mime_type.clone(),
                    source_checksum: acquired.info.source_checksum.clone(),
                    source_checksum_algorithm: acquired.info.source_checksum_algorithm.clone(),
                    size_bytes: acquired.info.size_bytes,
                    created_at: acquired.info.created_at.clone(),
                    modified_at: acquired.info.modified_at.clone(),
                    acquired_at: chrono::Utc::now().to_rfc3339(),
                    sha256: acquired.sha256.clone(),
                };
                Ok((provenance, guest_path))
            })();
            let released = delivery_agent.release(&acquired);
            let (provenance, guest_path) = result?;
            released.map_err(|error| format!("could not release delivery for {id}: {error}"))?;
            guest_paths_by_locator.insert(selected_locator(selected), guest_path.clone());
            let mut record = serde_json::to_value(provenance).map_err(|error| error.to_string())?;
            record["guest_paths"] = serde_json::json!([guest_path]);
            provenances.push(record);
            progress(format!(
                "{id}: verified staged delivery {:?} ({} bytes, sha256 {})",
                acquired.info.name, acquired.info.size_bytes, acquired.sha256
            ));
        }
        staging_budget.deadline =
            Instant::now() + Duration::from_secs(runtime.transfer_timeout_seconds.into());
        staging_budget.bytes = delivery_budget.bytes;
        staging_budget.files = delivery_budget.files;
        for input in p
            .inputs
            .iter()
            .filter(|input| input.role != "student-deliverable")
        {
            let source = input
                .path_template
                .as_ref()
                .map(|template| template.replace("{student_id}", &id))
                .or(input.path.clone())
                .ok_or("input missing source path")?;
            let guest_destination = input.copy_to.replace("{student_id}", &id);
            stage_input(
                &mut stream,
                &project_input(&project, &source)?,
                &guest_destination,
                &mut staging_budget,
            )?;
            guest_paths_by_locator.insert(source, guest_destination);
        }
        let mut staged_modules = std::collections::HashSet::new();
        for module in test_modules.values() {
            if staged_modules.insert(module.reference.package_sha256.clone()) {
                staging_budget.bytes = staging_budget
                    .bytes
                    .saturating_add(module.package_bytes.len() as u64);
                staging_budget.files = staging_budget.files.saturating_add(1);
                if staging_budget.bytes > staging_budget.max_bytes
                    || staging_budget.files > staging_budget.max_files
                {
                    return Err("submission, instructor inputs and module packages exceed the configured staging budget".into());
                }
                if offered.contains(&module.reference.package_sha256) {
                    continue;
                }
                stage_stream(
                    &mut stream,
                    module.package_bytes.as_slice(),
                    &module.guest_path,
                    module.package_bytes.len() as u64,
                    &module.reference.package_sha256,
                    staging_budget.deadline,
                )?;
            }
        }
        let mut test_results: Vec<TestResult> = Vec::new();
        let mut infrastructure_pending = false;
        for test in &p.tests {
            progress(format!("{id}: checking {}", test.id));
            let requirements = if test.authoring_requirements.is_empty() {
                test.requires
                    .iter()
                    .cloned()
                    .map(thot_core::sandbox_project::Requirement::Test)
                    .collect::<Vec<_>>()
            } else {
                test.authoring_requirements.clone()
            };
            let history = observation_history(&test_results);
            let launch_decision = thot_engine::sandbox::decide_launch(&requirements, &history);
            if launch_decision != thot_engine::sandbox::LaunchDecision::Run {
                let (assessment, reason) = match launch_decision {
                    thot_engine::sandbox::LaunchDecision::Run => unreachable!(),
                    thot_engine::sandbox::LaunchDecision::Skip { test_id, reason } => (
                        "skipped",
                        format!(
                            "required test `{test_id}` did not satisfy its requirement: {reason}"
                        ),
                    ),
                    thot_engine::sandbox::LaunchDecision::Pending { test_id, cause } => (
                        "pending",
                        format!("required test `{test_id}` has unavailable evidence: {cause}"),
                    ),
                };
                let skipped = serde_json::json!({"status":"skipped","pending":assessment == "pending","reason":reason});
                test_results.push((test.id.clone(), skipped));
                continue;
            }
            let module_launch = test_modules.get(&test.id).map(|module| ModuleLaunch {
                module_id: module.reference.module_id.clone(),
                version: module.reference.version.clone(),
                package_sha256: module.reference.package_sha256.clone(),
                package_path: module.guest_path.clone().into(),
                capabilities: module.reference.capabilities.clone(),
                launch_kind: module.launch_kind,
            });
            let mut argv = test.argv.clone();
            let mut native_context = None;
            let resolved = test_modules.get(&test.id);
            if let Some(operation) = &test.builtin {
                let mut parameters = test.parameters.clone();
                if config.schema_version == "thot.dev/v4"
                    && let Some(module) = resolved
                    && !module.parameter_specs.is_empty()
                {
                    let specs = std::collections::BTreeMap::from([(
                        operation.clone(),
                        module.parameter_specs.clone(),
                    )]);
                    let mut binding_test = test.clone();
                    binding_test.parameters = parameters.clone();
                    let templates = thot_engine::test_binding::compile_tests(
                        std::slice::from_ref(&binding_test),
                        &config.schema_version,
                        &specs,
                    )?;
                    if let Some(template) = templates.first() {
                        let bound = match thot_engine::test_binding::bind_task(
                            template,
                            &entry.context.properties,
                            &entry.context.origins,
                        ) {
                            Ok(thot_engine::test_binding::BindingOutcome::Ready(bound)) => bound,
                            Ok(thot_engine::test_binding::BindingOutcome::MissingRequired(_)) => {
                                test_results.push((test.id.clone(), not_delivered(test)));
                                continue;
                            }
                            Err(error) => return Err(error.to_string()),
                        };
                        let projected = thot_engine::test_binding::project_inputs(
                            &bound,
                            &guest_paths_by_locator,
                        )
                        .map_err(|error| format!("{id}: {error}"))?;
                        parameters = projected.parameters.into_iter().collect();
                    }
                }
                if let Some(module_launch) = &module_launch {
                    let is_native = module_launch.launch_kind
                        == thot_core::sandbox_protocol::ModuleLaunchKind::Native;
                    let prior_results = if is_native {
                        resolved
                            .and_then(|module| module.prior_results_parameter.as_ref())
                            .map(|parameter| {
                                select_native_prior_results(
                                    parameters.get(parameter),
                                    &test_results,
                                )
                            })
                            .transpose()?
                    } else {
                        None
                    }
                    .unwrap_or_default();
                    let context = thot_core::native_test::AttemptContext {
                        schema_version: thot_core::native_test::VERSION,
                        key: thot_core::native_test::AttemptKey {
                            run_id: run_id.clone(),
                            unit_id: unit_id.clone(),
                            platform_id: p.id.clone(),
                            test_id: test.id.clone(),
                            repetition: 1,
                            attempt: 1,
                        },
                        prior_results,
                        artifact_roles: Default::default(),
                    };
                    context.validate().map_err(str::to_owned)?;
                    let operation_specs = std::collections::BTreeMap::from([(
                        operation.clone(),
                        resolved
                            .ok_or_else(|| format!("{}: operation was not resolved", test.id))?
                            .parameter_specs
                            .clone(),
                    )]);
                    let encoded = thot_core::native_test::encode_args(
                        operation,
                        &parameters.into_iter().collect(),
                        &operation_specs,
                    )
                    .map_err(|error| format!("{}: {error}", test.id))?
                    .into_iter()
                    .map(|argument| {
                        argument.into_string().map_err(|_| {
                            format!("{}: encoded native argument is not UTF-8", test.id)
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                    argv = if is_native {
                        encoded
                    } else {
                        encoded.into_iter().skip(1).collect()
                    };
                    native_context = Some(context);
                } else {
                    argv = vec![
                        operation.clone(),
                        serde_json::to_string(&parameters).map_err(|e| e.to_string())?,
                    ];
                }
            }
            if module_launch.is_some() && native_context.is_none() {
                return Err(format!("{}: module is missing attempt context", test.id));
            }
            let request = ExecuteTaskRequest {
                task_id: uuid::Uuid::new_v4().to_string(),
                run_id: run_id.clone(),
                student_unit_id: unit_id.clone(),
                working_dir: "/work".into(),
                argv,
                limits: ExecutionLimits {
                    cpu_time_limit: 0,
                    memory_limit: 0,
                    output_limits: StreamOutputLimits {
                        stdout: p.limits.stdout_bytes,
                        stderr: p.limits.stderr_bytes,
                    },
                },
                timeout: test.timeout_seconds.min(p.limits.student_timeout_seconds),
                stdout_limit: p.limits.stdout_bytes,
                stderr_limit: p.limits.stderr_bytes,
                is_preparation: false,
                native_context,
                module: module_launch,
            };
            let deadline = Instant::now() + Duration::from_secs(u64::from(request.timeout) + 15);
            write_frame(
                &mut stream,
                &AgentRequest::ExecuteTaskWithProgress(request.clone()),
            )
            .map_err(|e| e.to_string())?;
            let result = loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(format!("{}: guest exceeded task deadline", test.id));
                }
                let wait = remaining.as_secs().max(1) as u32;
                socket_deadline(&stream, wait.min(runtime.agent_idle_seconds))?;
                match read_frame(&mut stream)
                    .map_err(|e| format!("{}: lost contact with Alpine agent: {e}", test.id))?
                {
                    AgentResponse::TaskProgress {
                        task_id,
                        elapsed_seconds,
                    } if task_id == request.task_id => {
                        check_disk_capacity(&root)?;
                        progress(format!(
                            "{id}: {} running in Alpine ({elapsed_seconds}s)",
                            test.id
                        ));
                    }
                    AgentResponse::ExecuteTaskResult(r) => break r,
                    _ => return Err("unexpected guest task response".into()),
                }
            };
            socket_deadline(&stream, runtime.agent_idle_seconds)?;
            if result.task_id != request.task_id
                || result.run_id != request.run_id
                || result.student_unit_id != request.student_unit_id
            {
                return Err("agent returned a result for a different task or student unit".into());
            }
            infrastructure_pending |= matches!(
                result.status,
                ExecutionStatus::ResourceExceeded
                    | ExecutionStatus::PlatformError
                    | ExecutionStatus::Cancelled
                    | ExecutionStatus::Interrupted
                    | ExecutionStatus::Unsupported
            );
            progress(format!(
                "{id}: {} observed status {:?}, exit {:?}, {} ms",
                test.id, result.status, result.exit_code, result.elapsed_ms
            ));
            if result.status != ExecutionStatus::Completed || result.exit_code != Some(0) {
                eprintln!(
                    "  diagnostic: {:?}   stderr: {:?}",
                    result.diagnostics.chars().take(512).collect::<String>(),
                    result.stderr.chars().take(1024).collect::<String>()
                );
            }
            let stdout_artifact = run_repository.put_artifact(
                result.stdout.as_bytes(),
                "text/plain; charset=utf-8",
                !result.truncated,
            )?;
            let stderr_artifact = run_repository.put_artifact(
                result.stderr.as_bytes(),
                "text/plain; charset=utf-8",
                !result.truncated,
            )?;
            let mut v = serde_json::json!({"task_id":result.task_id,"run_id":result.run_id,"student_unit_id":result.student_unit_id,"status":execution_status_name(result.status),"exit_code":result.exit_code,"signal":result.signal,"stdout":result.stdout,"stderr":result.stderr,"stdout_artifact":stdout_artifact,"stderr_artifact":stderr_artifact,"duration_ms":result.elapsed_ms,"timed_out":result.timed_out,"truncated":result.truncated,"diagnostics":result.diagnostics,"module":test_modules.get(&test.id).map(|module|serde_json::json!({"module_id":module.reference.module_id,"version":module.reference.version,"package_sha256":module.reference.package_sha256}))});
            let attempt_key = thot_core::native_test::AttemptKey {
                run_id: run_id.clone(),
                unit_id: unit_id.clone(),
                platform_id: p.id.clone(),
                test_id: test.id.clone(),
                repetition: 1,
                attempt: 1,
            };
            v["attempt_key"] =
                serde_json::to_value(&attempt_key).map_err(|error| error.to_string())?;
            let observation_ref = run_repository.save_observation(&attempt_key, &v)?;
            v["observation_ref"] =
                serde_json::to_value(observation_ref).map_err(|error| error.to_string())?;
            test_results.push((test.id.clone(), v));
        }
        let seed_path = root.join(format!("seed-{id}.iso"));
        let work_path = root.join(format!("seed-{id}"));
        progress(format!("{id}: removing the disposable student VM"));
        drop(cleanup);
        let cleanup_clean = matches!(disk_in_use(&disk), Ok(false))
            && !disk.exists()
            && !seed_path.exists()
            && !work_path.exists();
        let cleanup_status = if cleanup_clean { "clean" } else { "failed" };
        if persist_student_result(
            run_repository,
            p,
            StudentResult {
                id: &id,
                run_id: &run_id,
                has_assignments,
                results: test_results,
                provenances,
                cleanup_status,
                infrastructure_pending,
            },
        )? {
            students_with_failed_tests += 1;
        }
        if !cleanup_clean {
            return Err(format!(
                "cleanup failed for `{id}`; run was left incomplete and no later delivery was started"
            ));
        }
    }
    let result_paths = roster_result_paths(&result_dir)?;
    run_repository.commit_revision("initial-evaluation", result_paths)?;
    run_repository.verify_journal()?;
    println!(
        "{total} student(s), {unassigned} with no assigned deliveries, {students_with_failed_tests} with failed tests"
    );
    println!("Results: {}", result_dir.display());
    Ok(())
}

type TestResult = (String, serde_json::Value);

struct StudentResult<'a> {
    id: &'a str,
    run_id: &'a str,
    has_assignments: bool,
    results: Vec<TestResult>,
    provenances: Vec<serde_json::Value>,
    cleanup_status: &'static str,
    infrastructure_pending: bool,
}

fn not_delivered(test: &SandboxTest) -> serde_json::Value {
    let reason = match &test.deliverable_filter {
        Some(pattern) => format!("No assigned delivery matched the filename filter `{pattern}`."),
        None => "No delivery was assigned to this student.".into(),
    };
    serde_json::json!({
        "status": "skipped", "reason": reason,
        "stdout": "", "stderr": "", "exit_code": null
    })
}

fn persist_student_result(
    run_repository: &mut thot_engine::sandbox_repository::ProjectRunRepository,
    p: &SandboxPlatform,
    result: StudentResult<'_>,
) -> Result<bool, String> {
    let StudentResult {
        id,
        run_id,
        has_assignments,
        results: test_results,
        provenances,
        cleanup_status,
        infrastructure_pending,
    } = result;
    let cleanup_clean = cleanup_status != "failed";
    let result_path = run_repository.run_dir().join(format!("{id}.json"));
    let persisted_results = persisted_observations(run_repository.run_dir(), &test_results)?;
    let history = observation_history(&persisted_results);
    let check_outcomes = p
        .evaluation
        .checks
        .iter()
        .map(|(name, check)| {
            (
                name.clone(),
                thot_engine::sandbox::evaluate_check(check, &history),
            )
        })
        .collect::<std::collections::HashMap<_, _>>();
    let mut check_json = check_outcomes
        .iter()
        .map(|(name, outcome)| {
            let (status, cause) = match outcome {
                thot_engine::sandbox::CheckOutcome::Passed => ("passed", None),
                thot_engine::sandbox::CheckOutcome::Failed => ("failed", None),
                thot_engine::sandbox::CheckOutcome::Pending { cause } => {
                    ("pending", Some(cause.as_str()))
                }
            };
            serde_json::json!({"check":name,"status":status,"reason":cause})
        })
        .collect::<Vec<_>>();
    check_json.sort_by(|left, right| left["check"].as_str().cmp(&right["check"].as_str()));
    let (grade, grade_scale, earned, item_results, grade_pending) = if let Some(rubric) =
        &p.evaluation.rubric
    {
        let evaluated = thot_engine::sandbox::grade_checks(&check_outcomes, &rubric.criteria)?;
        let pending = evaluated.iter().any(|criterion| criterion.pending);
        let calculated_grade = evaluated
            .iter()
            .map(|criterion| criterion.earned_points)
            .sum();
        let grade = (!pending).then_some(calculated_grade);
        let earned = evaluated
            .iter()
            .map(|criterion| serde_json::json!({"check":criterion.check,"status":if criterion.pending{"pending"}else{"complete"},"points":if criterion.pending{None}else{Some(criterion.earned_points)},"maximum":criterion.maximum_points}))
            .collect::<Vec<_>>();
        (grade, rubric.scale, earned, Vec::new(), pending)
    } else {
        use thot_engine::sandbox::SandboxItemStatus;
        let evaluated =
            thot_engine::sandbox::evaluate_items_from_checks(&check_outcomes, &p.evaluation.items)?;
        let grade_pending = evaluated
            .iter()
            .any(|item| item.status == SandboxItemStatus::Pending);
        let calculated_grade = evaluated.iter().filter_map(|item| item.grade).sum::<u32>();
        let grade_scale = evaluated.iter().map(|item| item.scale).sum::<u32>();
        let grade = (!grade_pending).then_some(calculated_grade);
        let earned = evaluated.iter().flat_map(|item| item.criteria.iter().map(|criterion| serde_json::json!({"item_id":item.id,"check":criterion.check,"status":if criterion.pending{"pending"}else{"complete"},"points":if criterion.pending{None}else{Some(criterion.earned_points)},"maximum":criterion.maximum_points}))).collect::<Vec<_>>();
        let item_results = evaluated.iter().map(|item| serde_json::json!({"id":item.id,"title":item.title,"status":match item.status {SandboxItemStatus::Complete => "complete", SandboxItemStatus::Pending => "pending"},"grade":item.grade,"scale":item.scale,"criteria":item.criteria.iter().map(|criterion| serde_json::json!({"check":criterion.check,"status":if criterion.pending{"pending"}else{"complete"},"points":if criterion.pending{None}else{Some(criterion.earned_points)},"maximum":criterion.maximum_points})).collect::<Vec<_>>()})).collect::<Vec<_>>();
        (grade, grade_scale, earned, item_results, grade_pending)
    };
    let any_failed_check = check_outcomes
        .values()
        .any(|outcome| *outcome == thot_engine::sandbox::CheckOutcome::Failed);
    let mut primary_provenance = provenances
        .first()
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    if let Some(fields) = primary_provenance.as_object_mut() {
        fields.remove("guest_paths");
    }
    run_repository.append_event(
        "student.cleanup_verified",
        serde_json::json!({"student_unit_id": id, "cleanup_status": cleanup_status}),
    )?;
    let test_json: Vec<_> = test_results
        .into_iter()
        .map(|(test_id, result)| serde_json::json!({"test_id":test_id,"result":result}))
        .collect();
    let report = serde_json::json!({"schema_version":"thot.result/v4","student_id":id,"run_id":run_id,"platform":"kvm-alpine","deliverable":primary_provenance,"deliverables":provenances,"tests":test_json,"checks":check_json,"criteria":earned,"evaluation_items":item_results,"grade":grade,"scale":grade_scale,"assessment_status":if cleanup_clean && !grade_pending{"complete"}else{"pending"},"cleanup_status":cleanup_status,"infrastructure_pending":infrastructure_pending,"delivery_status":if has_assignments{"assigned"}else{"not_delivered"}});
    thot_engine::test_result_store::persist_report(&result_path, &report)
        .map_err(|error| error.to_string())?;
    run_repository.append_event(
            "student.result_persisted",
            serde_json::json!({"student_unit_id": id, "result_path": format!("{id}.json"), "grade": grade}),
        )?;
    if let (Some(uid), Some(gid)) = (
        std::env::var("SUDO_UID")
            .ok()
            .and_then(|x| x.parse::<u32>().ok()),
        std::env::var("SUDO_GID")
            .ok()
            .and_then(|x| x.parse::<u32>().ok()),
    ) {
        change_owner(&result_path, uid, gid)?;
    }
    if let Some(grade) = grade {
        println!("{id}: {grade}/{grade_scale}");
    } else {
        println!("{id}: pending infrastructure review");
    }
    Ok(any_failed_check)
}

fn prepare_baseline(
    root: &Path,
    baseline_disk: &Path,
    p: &SandboxPlatform,
    project_id: &str,
    preparation_scripts: &[ResolvedPreparationScript],
    run_repository: &mut thot_engine::sandbox_repository::ProjectRunRepository,
) -> Result<(), String> {
    let image = root.join(format!(
        "alpine-{}.qcow2",
        p.lifecycle.template_image.release
    ));
    progress("Verifying Alpine image and preparing the project VM");
    ensure_image(
        &image,
        &p.lifecycle.template_image.image_url,
        &p.lifecycle.template_image.sha512,
    )?;
    let template_disk = root.join(format!("{}.qcow2", p.lifecycle.template_name));
    let base_manifest = format!(
        "thot-template:v1:{}:{}:{}:{}",
        p.lifecycle.template_image.release,
        p.lifecycle.template_image.architecture,
        p.lifecycle.template_image.sha512,
        p.lifecycle.template_vm.disk_gib
    );
    let manifest_path = root.join(format!("{}.manifest", p.lifecycle.template_name));
    if template_disk.exists() {
        let current = fs::read_to_string(&manifest_path).map_err(|_| {
            format!(
                "refusing to adopt unowned template disk `{}`",
                template_disk.display()
            )
        })?;
        if current != base_manifest {
            return Err(format!(
                "template `{}` already exists with different provenance; choose a new template_name or remove it after review",
                p.lifecycle.template_name
            ));
        }
    } else {
        let temporary = template_disk.with_extension(format!("pending-{}", uuid::Uuid::new_v4()));
        fs::copy(&image, &temporary).map_err(|e| e.to_string())?;
        run(&[
            "qemu-img",
            "resize",
            temporary.to_str().unwrap(),
            &format!("{}G", p.lifecycle.template_vm.disk_gib),
        ])?;
        fs::rename(&temporary, &template_disk).map_err(|e| e.to_string())?;
        atomic_write(&manifest_path, base_manifest.as_bytes())?;
    }
    let template_info = run(&[
        "qemu-img",
        "info",
        "--output=json",
        template_disk.to_str().unwrap(),
    ])?;
    let virtual_size = serde_json::from_str::<serde_json::Value>(&template_info)
        .map_err(|e| e.to_string())?["virtual-size"]
        .as_u64()
        .unwrap_or(0);
    if virtual_size < (p.lifecycle.template_vm.disk_gib as u64) * 1024 * 1024 * 1024 {
        run(&[
            "qemu-img",
            "resize",
            template_disk.to_str().unwrap(),
            &format!("{}G", p.lifecycle.template_vm.disk_gib),
        ])?;
    }
    let baseline_manifest = root.join(format!("{}.manifest", p.lifecycle.project_clone.name));
    let preparation_identity = serde_json::to_vec(&serde_json::json!({
        "project_id": project_id,
        "platform_id": p.id,
        "platform_preparation_revision": KVM_ALPINE_PREPARATION_REVISION,
        "guest_agent_version": p.lifecycle.agent.version,
        "guest_agent_protocol": ALPINE_PROTOCOL_VERSION,
        "required_kernel_arguments": KVM_ALPINE_REQUIRED_KERNEL_ARGUMENTS,
        "template": base_manifest,
        "vcpu": p.lifecycle.template_vm.vcpu,
        "memory_mib": p.lifecycle.template_vm.memory_mib,
        "packages": p.lifecycle.preparation.packages,
        "scripts": preparation_scripts.iter().map(|script| (&script.path, &script.sha256, script.timeout_seconds)).collect::<Vec<_>>(),
        "network": p.network.preparation
    }))
    .map_err(|error| error.to_string())?;
    let prep_key = format!("{:x}", Sha256::digest(preparation_identity));
    let desired_manifest = format!("thot-alpine-baseline:v1:{prep_key}");
    let mut baseline_ready = false;
    if baseline_disk.exists() {
        let current = fs::read_to_string(&baseline_manifest).map_err(|_| {
            format!(
                "refusing to adopt unowned baseline disk `{}`",
                baseline_disk.display()
            )
        })?;
        if current == desired_manifest || current == format!("thot-alpine-preparing:v1:{prep_key}")
        {
            baseline_ready = run(&[
                "guestfish",
                "--ro",
                "-a",
                baseline_disk.to_str().unwrap(),
                "-i",
                "cat",
                "/var/lib/thot-preparation-complete",
            ])
            .is_ok();
            if baseline_ready && current != desired_manifest {
                atomic_write(&baseline_manifest, desired_manifest.as_bytes())?;
            }
        }
        if !baseline_ready {
            if !current.starts_with("thot-alpine-baseline:v1:")
                && !current.starts_with("thot-alpine-preparing:v1:")
            {
                return Err(format!(
                    "refusing to overwrite baseline with unrecognized manifest `{}`",
                    baseline_manifest.display()
                ));
            }
            if disk_in_use(baseline_disk)? {
                return Err(format!(
                    "baseline `{}` is attached to a VM and cannot be replaced",
                    baseline_disk.display()
                ));
            }
            fs::remove_file(baseline_disk).map_err(|e| e.to_string())?;
            fs::remove_file(&baseline_manifest).map_err(|e| e.to_string())?;
        }
    }
    if !baseline_ready {
        atomic_write(
            &baseline_manifest,
            format!("thot-alpine-preparing:v1:{prep_key}").as_bytes(),
        )?;
        let _baseline_domain = OwnedDomainCleanup {
            name: p.lifecycle.project_clone.name.clone(),
            disk: baseline_disk.to_path_buf(),
        };
        run(&[
            "qemu-img",
            "create",
            "-f",
            "qcow2",
            "-F",
            "qcow2",
            "-b",
            template_disk.to_str().unwrap(),
            baseline_disk.to_str().unwrap(),
        ])?;
        let cloud = root.join("baseline-cloud-init");
        fs::create_dir_all(&cloud).map_err(|e| e.to_string())?;
        let mut preparation_script = String::from(
            "#!/bin/sh\nset -u\nmkdir -p /var/lib/thot-preparation\n: > /var/lib/thot-preparation/apk.stdout\n: > /var/lib/thot-preparation/apk.stderr\n",
        );
        if !p.lifecycle.preparation.packages.is_empty() {
            preparation_script.push_str("if ! apk add --no-progress");
            for package in &p.lifecycle.preparation.packages {
                preparation_script.push(' ');
                preparation_script.push_str(package);
            }
            preparation_script.push_str(" > /var/lib/thot-preparation/apk.stdout 2> /var/lib/thot-preparation/apk.stderr; then\n  head -c 1048576 /var/lib/thot-preparation/apk.stdout > /var/lib/thot-preparation/apk.stdout.cap && mv /var/lib/thot-preparation/apk.stdout.cap /var/lib/thot-preparation/apk.stdout\n  head -c 1048576 /var/lib/thot-preparation/apk.stderr > /var/lib/thot-preparation/apk.stderr.cap && mv /var/lib/thot-preparation/apk.stderr.cap /var/lib/thot-preparation/apk.stderr\n  echo package-install-failed > /var/lib/thot-preparation-failed\n  sync\n  poweroff\n  exit 1\nfi\n");
        }
        let mut script_files = String::new();
        for (index, script) in preparation_scripts.iter().enumerate() {
            let guest_script = format!("/var/lib/thot-preparation/script-{index:03}.sh");
            let stdout_path = format!("/var/lib/thot-preparation/script-{index:03}.stdout");
            let stderr_path = format!("/var/lib/thot-preparation/script-{index:03}.stderr");
            let status_path = format!("/var/lib/thot-preparation/script-{index:03}.exit");
            script_files.push_str(&format!(
                "\n  - path: {guest_script}\n    permissions: '0700'\n    encoding: b64\n    content: {}",
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &script.bytes)
            ));
            preparation_script.push_str(&format!(
                "if /bin/busybox timeout -s KILL {} /bin/sh {guest_script} > {stdout_path} 2> {stderr_path}; then\n  rc=0\nelse\n  rc=$?\nfi\nhead -c 1048576 {stdout_path} > {stdout_path}.cap && mv {stdout_path}.cap {stdout_path}\nhead -c 1048576 {stderr_path} > {stderr_path}.cap && mv {stderr_path}.cap {stderr_path}\nprintf '%s\\n' \"$rc\" > {status_path}\nif [ \"$rc\" -ne 0 ]; then\n  touch /var/lib/thot-preparation-failed\n  sync\n  poweroff\n  exit \"$rc\"\nfi\n",
                script.timeout_seconds
            ));
        }
        // Enforce platform boot policy after professor preparation scripts so
        // those scripts cannot accidentally remove the nested-KVM workaround.
        preparation_script.push_str(KVM_ALPINE_KERNEL_ARGUMENT_SETUP);
        preparation_script.push_str("head -c 1048576 /var/lib/thot-preparation/apk.stdout > /var/lib/thot-preparation/apk.stdout.cap && mv /var/lib/thot-preparation/apk.stdout.cap /var/lib/thot-preparation/apk.stdout\nhead -c 1048576 /var/lib/thot-preparation/apk.stderr > /var/lib/thot-preparation/apk.stderr.cap && mv /var/lib/thot-preparation/apk.stderr.cap /var/lib/thot-preparation/apk.stderr\napk info -v > /var/lib/thot-preparation/packages.txt\ntouch /var/lib/thot-preparation-complete\nsync\npoweroff\n");
        let encoded_script = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            preparation_script,
        );
        let userdata = format!(
            "#cloud-config\nwrite_files:\n  - path: /var/lib/thot-prepare.sh\n    permissions: '0700'\n    encoding: b64\n    content: {encoded_script}{script_files}\nruncmd:\n  - [/bin/sh, /var/lib/thot-prepare.sh]\n"
        );
        fs::write(cloud.join("user-data"), userdata).map_err(|e| e.to_string())?;
        fs::write(
            cloud.join("meta-data"),
            "instance-id: thot-alpine-poc-baseline\nlocal-hostname: thot-alpine-poc-baseline\n",
        )
        .map_err(|e| e.to_string())?;
        let seed = root.join("baseline-seed.iso");
        run(&[
            "cloud-localds",
            seed.to_str().unwrap(),
            cloud.join("user-data").to_str().unwrap(),
            cloud.join("meta-data").to_str().unwrap(),
        ])?;
        let seed_disk = format!("{},device=cdrom", seed.display());
        run(&[
            "virt-install",
            "--name",
            &p.lifecycle.project_clone.name,
            "--import",
            "--osinfo",
            "generic",
            "--memory",
            &p.lifecycle.template_vm.memory_mib.to_string(),
            "--vcpus",
            &p.lifecycle.template_vm.vcpu.to_string(),
            "--cpu",
            "host-passthrough",
            "--disk",
            baseline_disk.to_str().unwrap(),
            "--disk",
            &seed_disk,
            "--network",
            "network=default",
            "--graphics",
            "none",
            "--noautoconsole",
            "--transient",
            "--wait=0",
        ])?;
        wait_for_domain_shutdown(
            &p.lifecycle.project_clone.name,
            baseline_disk,
            p.lifecycle.preparation.timeout_seconds,
        )?;
        if run(&[
            "guestfish",
            "--ro",
            "-a",
            baseline_disk.to_str().unwrap(),
            "-i",
            "cat",
            "/var/lib/thot-preparation-complete",
        ])
        .is_err()
        {
            return Err("project preparation did not create its success marker; see guest cloud-init diagnostics".into());
        }
        atomic_write(&baseline_manifest, desired_manifest.as_bytes())?;
    }
    persist_preparation_record(
        run_repository,
        baseline_disk,
        &p.lifecycle.preparation.packages,
        preparation_scripts,
    )?;
    run_repository.append_event(
        "platform.baseline_ready",
        serde_json::json!({
            "platform_id": p.id,
            "provider": p.kind,
            "template_name": p.lifecycle.template_name,
            "template_manifest_sha256": format!("{:x}", Sha256::digest(base_manifest.as_bytes())),
            "baseline_name": p.lifecycle.project_clone.name,
            "baseline_manifest_sha256": format!("{:x}", Sha256::digest(desired_manifest.as_bytes())),
            "image_release": p.lifecycle.template_image.release,
            "guest_agent_version": p.lifecycle.agent.version
        }),
    )?;
    Ok(())
}

fn run(args: &[&str]) -> Result<String, String> {
    if !matches!(args, ["virsh", "list" | "domstate", ..]) {
        progress(format!(
            "Host operation: {} {}",
            args[0],
            args.get(1).unwrap_or(&"")
        ));
    }
    let output = host_command(args[0])
        .args(&args[1..])
        // Libvirt's human-readable status labels are localized. Preflight
        // parses `virsh net-info`, so force stable English output regardless
        // of the professor's host locale.
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "{} {:?} failed: {}",
            args[0],
            &args[1..],
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let temporary = path.with_extension(format!("pending-{}", uuid::Uuid::new_v4()));
    fs::write(&temporary, bytes).map_err(|error| error.to_string())?;
    fs::rename(temporary, path).map_err(|error| error.to_string())
}

fn preflight_host(guest_memory_mib: u32) -> Result<(), String> {
    for tool in [
        "timeout",
        "curl",
        "qemu-img",
        "virt-install",
        "virsh",
        "cloud-localds",
        "guestfish",
    ] {
        if !find_program(tool) {
            return Err(format!(
                "required host tool `{tool}` is missing; install the KVM/libvirt and libguestfs utilities"
            ));
        }
    }
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .map_err(|error| format!("KVM is unavailable at /dev/kvm: {error}"))?;
    let network = run(&["virsh", "net-info", "default"])
        .map_err(|_| "libvirt default network is missing; activate the default network before running preparation".to_string())?;
    if !network.lines().any(|line| {
        line.split_once(':').is_some_and(|(key, value)| {
            key.trim().eq_ignore_ascii_case("Active") && value.trim().eq_ignore_ascii_case("yes")
        })
    }) {
        return Err(
            "libvirt default network is inactive; run `sudo virsh net-start default` to start it and `sudo virsh net-autostart default` to keep it active after reboot".into(),
        );
    }
    let available_kib = fs::read_to_string("/proc/meminfo")
        .map_err(|error| error.to_string())?
        .lines()
        .find_map(|line| {
            line.strip_prefix("MemAvailable:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
        .ok_or("cannot determine available host memory")?;
    if available_kib < u64::from(guest_memory_mib + 512) * 1024 {
        return Err(format!(
            "insufficient host memory: need at least {} MiB available",
            guest_memory_mib + 512
        ));
    }
    Ok(())
}

fn check_disk_capacity(root: &std::path::Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(root.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stats) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let free = (stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64);
    if free < 3 * 1024 * 1024 * 1024 {
        return Err(format!(
            "less than 3 GiB free in sandbox storage `{}`",
            root.display()
        ));
    }
    Ok(())
}

fn find_program(name: &str) -> bool {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .map(|directory| directory.join(name))
        .any(|path| path.is_file())
}

fn ensure_image(path: &std::path::Path, url: &str, expected_sha512: &str) -> Result<(), String> {
    if path.exists() {
        let digest = sha512_file(path)?;
        if digest == expected_sha512 {
            return Ok(());
        }
        return Err(format!(
            "cached image `{}` has an invalid SHA-512 digest; move it aside and retry",
            path.display()
        ));
    }
    let temporary = path.with_extension(format!("download-{}", uuid::Uuid::new_v4()));
    let output = host_command("curl")
        .args([
            "--fail",
            "--location",
            "--retry",
            "3",
            "--connect-timeout",
            "15",
            "--max-time",
            "240",
            url,
            "--output",
        ])
        .arg(&temporary)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "Alpine image download failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    if sha512_file(&temporary)? != expected_sha512 {
        let _ = fs::remove_file(&temporary);
        return Err("downloaded Alpine image failed SHA-512 verification".into());
    }
    fs::rename(temporary, path).map_err(|error| error.to_string())
}

fn sha512_file(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut digest = Sha512::new();
    let mut buffer = [0; 128 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn disk_in_use(path: &std::path::Path) -> Result<bool, String> {
    let domains = run(&["virsh", "list", "--all", "--name"])?;
    for domain in domains.lines().filter(|domain| !domain.trim().is_empty()) {
        let output = host_command("virsh")
            .args(["domblklist", domain, "--details"])
            .output()
            .map_err(|error| format!("cannot inspect VM `{domain}` disk attachments: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "cannot inspect VM `{domain}` disk attachments: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        if String::from_utf8_lossy(&output.stdout).contains(path.to_string_lossy().as_ref()) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn wait_for_domain_shutdown(
    name: &str,
    disk: &std::path::Path,
    timeout_seconds: u32,
) -> Result<(), String> {
    let started = Instant::now();
    let mut last_report = Instant::now();
    loop {
        if last_report.elapsed().as_secs() >= 15 {
            progress(format!(
                "Preparing {name} ({}s of {timeout_seconds}s)",
                started.elapsed().as_secs()
            ));
            last_report = Instant::now();
        }
        let domains = run(&["virsh", "list", "--all", "--name"])?;
        if !domains.lines().any(|domain| domain.trim() == name) {
            return Ok(());
        }
        let state = match run(&["virsh", "domstate", name]) {
            Ok(state) => state,
            Err(error) => {
                let domains = run(&["virsh", "list", "--all", "--name"])?;
                if !domains.lines().any(|domain| domain.trim() == name) {
                    return Ok(());
                }
                return Err(error);
            }
        };
        if state.eq_ignore_ascii_case("shut off") {
            return Ok(());
        }
        if started.elapsed() >= Duration::from_secs(timeout_seconds as u64) {
            if disk_in_use(disk)? {
                let _ = run(&["virsh", "destroy", name]);
                let _ = run(&["virsh", "undefine", name]);
                if disk_in_use(disk)? {
                    return Err(format!(
                        "project preparation VM `{name}` still references `{}` after cleanup",
                        disk.display()
                    ));
                }
            }
            return Err(format!(
                "project preparation VM `{name}` did not shut down within {timeout_seconds}s"
            ));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

struct RunLock {
    _file: fs::File,
}
impl RunLock {
    fn acquire(path: PathBuf) -> Result<Self, String> {
        use std::os::fd::AsRawFd;
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| format!("cannot open run lock `{}`: {error}", path.display()))?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(format!(
                "another KVM Alpine run is active (lock `{}`)",
                path.display()
            ));
        }
        Ok(Self { _file: file })
    }
}

struct OwnedDomainCleanup {
    name: String,
    disk: PathBuf,
}
impl Drop for OwnedDomainCleanup {
    fn drop(&mut self) {
        if disk_in_use(&self.disk).unwrap_or(false) {
            let _ = host_command("virsh").args(["destroy", &self.name]).status();
            let _ = host_command("virsh")
                .args(["undefine", &self.name])
                .status();
        }
    }
}

fn project_input(project: &std::path::Path, source: &str) -> Result<PathBuf, String> {
    let relative = std::path::Path::new(source);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(format!(
            "project input path is not a safe relative path: {source}"
        ));
    }
    let canonical = project
        .join(relative)
        .canonicalize()
        .map_err(|e| format!("cannot resolve project input `{source}`: {e}"))?;
    if !canonical.starts_with(project) {
        return Err(format!("project input escapes project directory: {source}"));
    }
    Ok(canonical)
}

struct ResolvedPreparationScript {
    path: String,
    bytes: Vec<u8>,
    sha256: String,
    timeout_seconds: u32,
}

fn resolve_preparation_scripts(
    project: &std::path::Path,
    platform: &SandboxPlatform,
) -> Result<Vec<ResolvedPreparationScript>, String> {
    let mut total_bytes = 0usize;
    let mut resolved = Vec::new();
    for script in &platform.lifecycle.preparation.scripts {
        let bytes = match script.path.as_str() {
            "builtin/alpine-libvirt.sh" => {
                include_bytes!("../../../deploy/native/alpine-libvirt.sh").to_vec()
            }
            path => read_project_file_bounded(project, path, 1024 * 1024)?,
        };
        total_bytes = total_bytes.saturating_add(bytes.len());
        if bytes.len() > 1024 * 1024 || total_bytes > 8 * 1024 * 1024 {
            return Err("preparation scripts exceed the 1 MiB each / 8 MiB total limit".into());
        }
        let sha256 = format!("{:x}", Sha256::digest(&bytes));
        if script
            .sha256
            .as_ref()
            .is_some_and(|expected| expected != &sha256)
        {
            return Err(format!(
                "preparation script `{}` SHA-256 does not match its configured value",
                script.path
            ));
        }
        std::str::from_utf8(&bytes).map_err(|_| {
            format!(
                "preparation script `{}` must be UTF-8 shell text",
                script.path
            )
        })?;
        resolved.push(ResolvedPreparationScript {
            path: script.path.clone(),
            bytes,
            sha256,
            timeout_seconds: script
                .timeout_seconds
                .unwrap_or(platform.lifecycle.preparation.timeout_seconds),
        });
    }
    Ok(resolved)
}

#[derive(Clone)]
struct ResolvedTestModule {
    reference: TestModuleReference,
    manifest_bytes: Vec<u8>,
    package_bytes: Vec<u8>,
    prior_results_parameter: Option<String>,
    parameter_specs: std::collections::BTreeMap<String, thot_core::test_binding::ParameterSpec>,
    guest_path: String,
    target: String,
    launch_kind: ModuleLaunchKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OperationLaunchKind {
    Platform,
    Extern,
}

struct ResolvedOperation {
    reference: String,
    target: String,
    digest: String,
    parameter_specs: std::collections::BTreeMap<String, thot_core::test_binding::ParameterSpec>,
    capabilities: Vec<thot_core::sandbox_contracts::PlatformCapability>,
    launch_kind: OperationLaunchKind,
    bytes: Vec<u8>,
}

fn resolve_extern_operation(
    project: &std::path::Path,
    platform: &SandboxPlatform,
    reference: &str,
) -> Result<ResolvedOperation, String> {
    let project = project
        .canonicalize()
        .map_err(|error| format!("cannot resolve project directory: {error}"))?;
    let relative = reference
        .strip_prefix("extern/")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("invalid extern operation reference `{reference}`"))?;
    let path = std::path::Path::new(relative);
    if path.is_absolute()
        || relative.contains('\\')
        || relative.chars().any(char::is_control)
        || path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err(format!(
            "extern operation `{reference}` escapes the extern directory"
        ));
    }
    let descriptor = platform.extern_operations.get(relative);
    let parameter_specs = descriptor
        .map(|item| item.parameter_specs.clone())
        .unwrap_or_default();
    let extern_dir = project.join("extern");
    let extern_metadata = fs::symlink_metadata(&extern_dir)
        .map_err(|error| format!("cannot inspect project extern directory: {error}"))?;
    if extern_metadata.file_type().is_symlink() || !extern_metadata.is_dir() {
        return Err("project extern root must be a regular directory".into());
    }
    let extern_root = extern_dir
        .canonicalize()
        .map_err(|error| format!("cannot resolve project extern directory: {error}"))?;
    if !extern_root.starts_with(&project) {
        return Err("project extern directory escapes the project root".into());
    }
    let executable = project_input(&project, &format!("extern/{relative}"))?;
    if !executable.starts_with(&extern_root) {
        return Err(format!(
            "extern operation `{reference}` escapes the extern directory"
        ));
    }
    let bytes =
        read_project_file_bounded(&project, &format!("extern/{relative}"), 32 * 1024 * 1024)?;
    let metadata = fs::metadata(&executable).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    let executable_bit = {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable_bit = false;
    let shebang = bytes
        .split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default();
    let supported_script = shebang == b"#!/bin/sh" || shebang == b"#!/usr/bin/env sh";
    let x86_64_elf = bytes.starts_with(b"\x7fELF\x02\x01") && bytes.get(18..20) == Some(&[62, 0]);
    if !(supported_script || (executable_bit && x86_64_elf)) {
        return Err(format!(
            "extern operation `{reference}` must be an x86_64 executable or a /bin/sh script"
        ));
    }
    Ok(ResolvedOperation {
        reference: reference.into(),
        target: ALPINE_NATIVE_TARGET.into(),
        digest: format!("{:x}", Sha256::digest(&bytes)),
        parameter_specs,
        capabilities: Vec::new(),
        launch_kind: OperationLaunchKind::Extern,
        bytes,
    })
}

fn resolve_operation(
    project: &std::path::Path,
    platform: &SandboxPlatform,
    test: &SandboxTest,
    target: &str,
) -> Result<ResolvedOperation, String> {
    let reference = test
        .builtin
        .as_deref()
        .ok_or_else(|| format!("test `{}` has no operation reference", test.id))?;
    if reference.starts_with("extern/") {
        let operation = resolve_extern_operation(project, platform, reference)?;
        if operation.target != target {
            return Err(format!("test `{}` is not available on `{target}`", test.id));
        }
        return Ok(operation);
    }
    if target != ALPINE_NATIVE_TARGET {
        return Err(format!("unsupported native operation target `{target}`"));
    }
    let mut scoped_platform = platform.clone();
    let position = platform
        .tests
        .iter()
        .position(|candidate| candidate.id == test.id)
        .ok_or_else(|| format!("test `{}` is not part of its platform", test.id))?;
    scoped_platform.tests.truncate(position + 1);
    let modules = resolve_test_modules(project, &scoped_platform)?;
    let module = modules
        .get(&test.id)
        .ok_or_else(|| format!("test `{}` did not resolve to a platform operation", test.id))?;
    Ok(ResolvedOperation {
        reference: reference.into(),
        target: module.target.clone(),
        digest: module.reference.package_sha256.clone(),
        parameter_specs: module.parameter_specs.clone(),
        capabilities: module.reference.capabilities.clone(),
        launch_kind: OperationLaunchKind::Platform,
        bytes: module.package_bytes.clone(),
    })
}

fn persist_preparation_record(
    repository: &mut thot_engine::sandbox_repository::ProjectRunRepository,
    baseline_disk: &std::path::Path,
    requested_packages: &[String],
    scripts: &[ResolvedPreparationScript],
) -> Result<(), String> {
    let package_inventory =
        read_prepared_guest_file(baseline_disk, "/var/lib/thot-preparation/packages.txt")?;
    let inventory_artifact =
        repository.put_artifact(&package_inventory, "text/plain; charset=utf-8", true)?;
    let apk_stdout = repository.put_artifact(
        &read_prepared_guest_file(baseline_disk, "/var/lib/thot-preparation/apk.stdout")?,
        "text/plain; charset=utf-8",
        true,
    )?;
    let apk_stderr = repository.put_artifact(
        &read_prepared_guest_file(baseline_disk, "/var/lib/thot-preparation/apk.stderr")?,
        "text/plain; charset=utf-8",
        true,
    )?;
    let kernel_command_line = repository.put_artifact(
        &read_prepared_guest_file(
            baseline_disk,
            "/var/lib/thot-preparation/kernel-command-line.txt",
        )?,
        "text/plain; charset=utf-8",
        true,
    )?;
    let mut script_results = Vec::new();
    for (index, script) in scripts.iter().enumerate() {
        let prefix = format!("/var/lib/thot-preparation/script-{index:03}");
        let exit_code = String::from_utf8(read_prepared_guest_file(
            baseline_disk,
            &format!("{prefix}.exit"),
        )?)
        .map_err(|error| error.to_string())?
        .trim()
        .parse::<i32>()
        .map_err(|error| {
            format!(
                "invalid preparation exit status for `{}`: {error}",
                script.path
            )
        })?;
        if exit_code != 0 {
            return Err(format!(
                "preparation script `{}` failed with exit code {exit_code}",
                script.path
            ));
        }
        let stdout = repository.put_artifact(
            &read_prepared_guest_file(baseline_disk, &format!("{prefix}.stdout"))?,
            "text/plain; charset=utf-8",
            true,
        )?;
        let stderr = repository.put_artifact(
            &read_prepared_guest_file(baseline_disk, &format!("{prefix}.stderr"))?,
            "text/plain; charset=utf-8",
            true,
        )?;
        script_results.push(serde_json::json!({
            "path": script.path,
            "sha256": script.sha256,
            "timeout_seconds": script.timeout_seconds,
            "exit_code": exit_code,
            "stdout": stdout,
            "stderr": stderr
        }));
    }
    repository.append_event(
        "platform.preparation_completed",
        serde_json::json!({
            "package_manager": "apk",
            "requested_packages": requested_packages,
            "installed_package_inventory": inventory_artifact,
            "package_stdout": apk_stdout,
            "package_stderr": apk_stderr,
            "required_kernel_arguments": KVM_ALPINE_REQUIRED_KERNEL_ARGUMENTS,
            "kernel_command_line": kernel_command_line,
            "scripts": script_results
        }),
    )
}

fn read_prepared_guest_file(
    baseline_disk: &std::path::Path,
    guest_path: &str,
) -> Result<Vec<u8>, String> {
    let output = host_command("guestfish")
        .args(["--ro", "-a"])
        .arg(baseline_disk)
        .args(["-i", "cat", guest_path])
        .output()
        .map_err(|error| format!("cannot read preparation evidence `{guest_path}`: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "preparation evidence `{guest_path}` is unavailable: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    if output.stdout.len() > 1024 * 1024 {
        return Err(format!(
            "preparation evidence `{guest_path}` exceeds the 1 MiB capture limit"
        ));
    }
    Ok(output.stdout)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct InstalledOperation {
    module_id: String,
    manifest: String,
    package: String,
    target: String,
    capabilities: Vec<thot_core::sandbox_contracts::PlatformCapability>,
    prior_results_parameter: Option<String>,
    #[serde(default)]
    parameter_specs: std::collections::BTreeMap<String, thot_core::test_binding::ParameterSpec>,
}

fn validate_catalogue_entry(reference: &str, entry: &InstalledOperation) -> Result<(), String> {
    let safe_relative = |value: &str| {
        let path = std::path::Path::new(value);
        !path.as_os_str().is_empty()
            && !path.is_absolute()
            && path
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
    };
    if entry.module_id.is_empty()
        || entry.target.is_empty()
        || !safe_relative(&entry.manifest)
        || !safe_relative(&entry.package)
    {
        return Err(format!(
            "catalogue entry `{reference}` has invalid identity or paths"
        ));
    }
    let mut capabilities = std::collections::BTreeSet::new();
    for capability in &entry.capabilities {
        if capability.id.is_empty()
            || capability.version == 0
            || !capabilities.insert((capability.id.as_str(), capability.version))
        {
            return Err(format!(
                "catalogue entry `{reference}` has invalid or duplicate capabilities"
            ));
        }
    }
    if let Some(prior) = &entry.prior_results_parameter {
        let Some(spec) = entry.parameter_specs.get(prior) else {
            return Err(format!(
                "catalogue entry `{reference}` references an undeclared prior-results parameter"
            ));
        };
        if spec.cardinality != thot_core::test_binding::Cardinality::Many {
            return Err(format!(
                "catalogue entry `{reference}` prior-results parameter must be many-valued"
            ));
        }
    }
    Ok(())
}

struct InstalledCatalogue(std::collections::BTreeMap<String, InstalledOperation>);

impl<'de> serde::Deserialize<'de> for InstalledCatalogue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct CatalogueVisitor;
        impl<'de> serde::de::Visitor<'de> for CatalogueVisitor {
            type Value = InstalledCatalogue;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a catalogue with unique operation references")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut entries = std::collections::BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, InstalledOperation>()? {
                    if entries.insert(key.clone(), value).is_some() {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate operation reference `{key}`"
                        )));
                    }
                }
                Ok(InstalledCatalogue(entries))
            }
        }
        deserializer.deserialize_map(CatalogueVisitor)
    }
}

impl InstalledCatalogue {
    fn get(&self, operation: &str) -> Option<&InstalledOperation> {
        self.0.get(operation)
    }
}

fn load_installed_catalogue() -> Result<(PathBuf, InstalledCatalogue), String> {
    let root = std::env::var_os("THOT_NATIVE_MODULE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from("/usr/local/share/thot/modules").join(env!("CARGO_PKG_VERSION"))
        });
    let root = root.canonicalize().map_err(|error| {
        format!(
            "cannot open installed module catalogue {}: {error}",
            root.display()
        )
    })?;
    let bytes = read_project_file_bounded(&root, "catalogue.json", 1024 * 1024)?;
    let operations: InstalledCatalogue = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid installed catalogue: {error}"))?;
    Ok((root, operations))
}

fn native_result_selectors(input: Option<&serde_json::Value>) -> Result<Vec<&str>, String> {
    use serde_json::Value;
    let selectors: Vec<_> = match input {
        Some(Value::String(value)) => value.split(',').map(str::trim).collect(),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::trim)
                    .ok_or("test selector must be a string")
            })
            .collect::<Result<_, _>>()?,
        _ => return Err("native test requires earlier test selectors".into()),
    };
    if selectors.is_empty() || selectors.iter().any(|name| name.is_empty()) {
        return Err("native test selectors must be nonempty".into());
    }
    Ok(selectors)
}

fn select_native_prior_results(
    selector: Option<&serde_json::Value>,
    results: &[TestResult],
) -> Result<Vec<serde_json::Value>, String> {
    let selectors = native_result_selectors(selector)?;
    Ok(results
        .iter()
        .filter(|(name, _)| selectors.contains(&name.as_str()))
        .map(|(name, result)| {
            serde_json::json!({
                "test_id": name,
                "status": result["status"],
                "exit_code": result["exit_code"],
                "stdout": result["stdout"],
                "stderr": result["stderr"],
                "diagnostics": result["diagnostics"],
            })
        })
        .collect())
}

pub fn validate_builtins(project: &Path, config: &SandboxProject) -> Result<(), String> {
    for platform in &config.sandbox_platforms {
        for test in &platform.tests {
            if test.builtin.is_none() {
                continue;
            }
            let operation = resolve_operation(project, platform, test, ALPINE_NATIVE_TARGET)?;
            let specs = std::collections::BTreeMap::from([(
                operation.reference.clone(),
                operation.parameter_specs.clone(),
            )]);
            thot_engine::test_binding::compile_tests(
                std::slice::from_ref(test),
                &config.schema_version,
                &specs,
            )?;
        }
    }
    Ok(())
}

/// Return the normalized operation/parameter contract for `thot config show --effective`.
pub fn effective_test_plan(
    project: &Path,
    config: &SandboxProject,
) -> Result<serde_json::Value, String> {
    let mut platforms = Vec::new();
    for platform in &config.sandbox_platforms {
        let extern_operations = platform
            .tests
            .iter()
            .filter_map(|test| test.builtin.as_deref())
            .filter(|reference| reference.starts_with("extern/"))
            .map(|reference| {
                resolve_extern_operation(project, platform, reference)
                    .map(|resolved| (reference.to_owned(), resolved))
            })
            .collect::<Result<std::collections::BTreeMap<_, _>, _>>()?;
        let mut catalogued = platform.clone();
        catalogued.tests.retain(|test| {
            test.builtin
                .as_ref()
                .is_some_and(|op| !op.starts_with("extern/"))
        });
        let modules = if catalogued.tests.is_empty() {
            std::collections::BTreeMap::new()
        } else {
            resolve_test_modules(project, &catalogued)?
        };
        let tests = platform.tests.iter().map(|test| {
            let module = modules.get(&test.id);
            let extern_operation = test.builtin.as_ref().and_then(|reference| extern_operations.get(reference));
            let resolved_operation = extern_operation
                .map(|operation| serde_json::json!({
                    "target": operation.target,
                    "sha256": operation.digest,
                    "launch_kind": match operation.launch_kind {
                        OperationLaunchKind::Platform => "platform",
                        OperationLaunchKind::Extern => "extern",
                    },
                    "capabilities": operation.capabilities,
                    "size_bytes": operation.bytes.len()
                }))
                .or_else(|| module.map(|operation| serde_json::json!({
                    "target": operation.target,
                    "sha256": operation.reference.package_sha256,
                    "launch_kind": "platform",
                    "capabilities": operation.reference.capabilities,
                    "module_id": operation.reference.module_id,
                    "version": operation.reference.version,
                    "size_bytes": operation.package_bytes.len()
                })));
            let parameters = test.parameters.iter().map(|(key, value)| {
                let fallback = thot_core::test_binding::ParameterSpec {
                    kind: thot_core::test_binding::InputKind::Any,
                    cardinality: thot_core::test_binding::Cardinality::One,
                    required: false,
                    default: None,
                    max_bytes: None,
                };
                let parameter_spec = module.and_then(|m| m.parameter_specs.get(key))
                    .or_else(|| extern_operation.and_then(|op| op.parameter_specs.get(key)))
                    .unwrap_or(&fallback);
                let binding = thot_engine::test_binding::parse_binding(value, parameter_spec, &config.schema_version)?;
                let source = match binding {
                    thot_core::test_binding::Binding::Literal(value) => serde_json::json!({"kind":"literal","value":value}),
                    thot_core::test_binding::Binding::StudentQuery { expression } => serde_json::json!({"kind":"student_query","expression":expression}),
                };
                Ok((key.clone(), serde_json::json!({"binding":source,"spec":module.and_then(|m| m.parameter_specs.get(key)).or_else(|| extern_operation.and_then(|op| op.parameter_specs.get(key)))})))
            }).collect::<Result<serde_json::Map<_, _>, String>>()?;
            Ok(serde_json::json!({
                "id":test.id,
                "operation":test.builtin,
                "timeout_seconds":test.timeout_seconds,
                "requires":test.authoring_requirements,
                "resolved_operation":resolved_operation,
                "parameters":parameters,
                "operation_parameter_specs":module.map(|m| &m.parameter_specs)
                    .or_else(|| extern_operation.map(|operation| &operation.parameter_specs))
            }))
        }).collect::<Result<Vec<_>, String>>()?;
        platforms.push(serde_json::json!({"id":platform.id,"tests":tests}));
    }
    Ok(serde_json::json!({"schema_version":config.schema_version,"platforms":platforms}))
}

fn resolve_test_modules(
    project: &std::path::Path,
    platform: &SandboxPlatform,
) -> Result<std::collections::BTreeMap<String, ResolvedTestModule>, String> {
    let mut modules = std::collections::BTreeMap::new();
    let mut catalogue = None;
    for (position, test) in platform.tests.iter().enumerate() {
        if test
            .builtin
            .as_ref()
            .is_some_and(|reference| reference.starts_with("extern/"))
        {
            let operation = resolve_extern_operation(
                project,
                platform,
                test.builtin.as_deref().expect("extern reference checked"),
            )?;
            let launch_kind = if operation.bytes.starts_with(b"#!") {
                ModuleLaunchKind::ExternShell
            } else {
                ModuleLaunchKind::ExternElf
            };
            let mut capabilities = vec![thot_core::sandbox_contracts::PlatformCapability {
                id: "process.argv".into(),
                version: 1,
            }];
            capabilities.push(thot_core::sandbox_contracts::PlatformCapability {
                id: match launch_kind {
                    ModuleLaunchKind::ExternShell => "module.posix-shell",
                    ModuleLaunchKind::ExternElf => "module.linux-x86_64-elf",
                    ModuleLaunchKind::Native => unreachable!(),
                }
                .into(),
                version: 1,
            });
            let reference = thot_core::sandbox_contracts::TestModuleReference {
                module_id: "thot.extern".into(),
                version: "1".into(),
                package_sha256: operation.digest.clone(),
                manifest_version: thot_core::sandbox_contracts::TEST_MODULE_MANIFEST_VERSION,
                capabilities,
            };
            reference.validate().map_err(|error| error.to_string())?;
            let manifest_bytes = serde_json::to_vec(&serde_json::json!({
                "manifest_version": reference.manifest_version,
                "module_id": reference.module_id,
                "version": reference.version,
                "package_sha256": reference.package_sha256,
                "capabilities": reference.capabilities,
                "operation": operation.reference,
                "launch_kind": format!("{launch_kind:?}").to_lowercase(),
                "parameter_specs": operation.parameter_specs,
            }))
            .map_err(|error| error.to_string())?;
            let guest_path = format!("/work/.thot/modules/{}/module", operation.digest);
            modules.insert(
                test.id.clone(),
                ResolvedTestModule {
                    reference,
                    manifest_bytes,
                    package_bytes: operation.bytes,
                    prior_results_parameter: None,
                    parameter_specs: operation.parameter_specs,
                    guest_path,
                    target: operation.target,
                    launch_kind,
                },
            );
            continue;
        }
        let (
            root,
            manifest_path,
            package_path,
            native,
            prior_results_parameter,
            parameter_specs,
            expected_module_id,
            target,
            expected_capabilities,
        ) = if let Some(reference) = &test.builtin {
            let (root, entries) = match &catalogue {
                Some(loaded) => loaded,
                None => catalogue.insert(load_installed_catalogue()?),
            };
            let entry = entries
                .get(reference)
                .ok_or_else(|| format!("no installed Alpine module for {reference}"))?;
            validate_catalogue_entry(reference, entry)?;
            if entry.target != ALPINE_NATIVE_TARGET {
                return Err(format!(
                    "test `{}` operation `{reference}` is unavailable for target `{}`",
                    test.id, entry.target
                ));
            }
            if let Some(parameter) = &entry.prior_results_parameter {
                let selections = native_result_selectors(test.parameters.get(parameter))
                    .map_err(|error| format!("test {}: {error}", test.id))?;
                if selections.iter().any(|name| {
                    !platform.tests[..position]
                        .iter()
                        .any(|earlier| earlier.id == *name)
                }) {
                    return Err(format!("test {} must select only earlier tests", test.id));
                }
            }
            (
                root.as_path(),
                entry.manifest.as_str(),
                entry.package.as_str(),
                true,
                entry.prior_results_parameter.clone(),
                entry.parameter_specs.clone(),
                Some(entry.module_id.as_str()),
                entry.target.as_str(),
                Some(entry.capabilities.as_slice()),
            )
        } else if let Some(configured) = &test.module {
            (
                project,
                configured.manifest.as_str(),
                configured.package.as_str(),
                configured.runtime == "linux-x86_64-elf-v1",
                None,
                std::collections::BTreeMap::new(),
                None,
                ALPINE_NATIVE_TARGET,
                None,
            )
        } else {
            continue;
        };
        let manifest_bytes = read_project_file_bounded(root, manifest_path, 1024 * 1024)?;
        let manifest = parse_test_module_manifest(&manifest_bytes)
            .map_err(|error| format!("test `{}` module manifest is invalid: {error}", test.id))?;
        if manifest.module_id != expected_module_id.unwrap_or(&manifest.module_id) {
            return Err(format!(
                "test `{}` catalogue module ID does not match its manifest",
                test.id
            ));
        }
        if target != ALPINE_NATIVE_TARGET {
            return Err(format!(
                "test `{}` is unavailable for target `{target}`",
                test.id
            ));
        }
        if expected_capabilities.is_some_and(|expected| manifest.capabilities != expected) {
            return Err(format!(
                "test `{}` catalogue capabilities do not match its manifest",
                test.id
            ));
        }
        if !manifest.assets.is_empty() {
            return Err(format!("test `{}` module assets are unsupported", test.id));
        }
        let package_bytes = read_project_file_bounded(root, package_path, 32 * 1024 * 1024)?;
        let declares_native = manifest
            .capabilities
            .iter()
            .any(|c| c.id == "module.linux-x86_64-elf" && c.version == 1);
        let json_abi = manifest.capabilities.iter().any(|cap| {
            cap.id == thot_core::native_test::CAPABILITY
                && cap.version == thot_core::native_test::CAPABILITY_VERSION
        });
        if (test.builtin.is_some() && !json_abi)
            || (json_abi
                && (!native
                    || (test.builtin.is_none()
                        && !matches!(test.argv.as_slice(), [operation, parameters]
                    if !operation.is_empty() && serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(parameters).is_ok()))))
        {
            return Err(format!(
                "test `{}` requires a native ELF module with the current argument ABI",
                test.id
            ));
        }
        if native != declares_native
            || (native
                && (!package_bytes.starts_with(b"\x7fELF\x02\x01")
                    || package_bytes.get(18..20) != Some(&[62, 0])))
        {
            return Err(format!(
                "test {} requires an x86_64 ELF binary and matching manifest capability",
                test.id
            ));
        }
        if !native && !package_bytes.starts_with(b"#!/bin/sh\n") {
            return Err(format!(
                "test `{}` module must use the portable `#!/bin/sh` entrypoint for posix-shell-script-v1",
                test.id
            ));
        }
        manifest
            .verify_package_bytes(&package_bytes)
            .map_err(|error| {
                format!(
                    "test `{}` module package verification failed: {error}",
                    test.id
                )
            })?;
        let reference = manifest.reference().map_err(|error| error.to_string())?;
        let guest_path = format!(
            "/work/.thot/modules/{}/{}",
            reference.package_sha256, "module"
        );
        let module = ResolvedTestModule {
            reference,
            manifest_bytes,
            package_bytes,
            prior_results_parameter,
            parameter_specs,
            guest_path,
            target: target.into(),
            launch_kind: if native {
                ModuleLaunchKind::Native
            } else {
                ModuleLaunchKind::ExternShell
            },
        };
        if modules.insert(test.id.clone(), module).is_some() {
            return Err(format!(
                "test `{}` has duplicate module configuration",
                test.id
            ));
        }
    }
    Ok(modules)
}

fn execution_status_name(status: ExecutionStatus) -> &'static str {
    match status {
        ExecutionStatus::Completed => "completed",
        ExecutionStatus::TimedOut => "timed_out",
        ExecutionStatus::ResourceExceeded => "resource_exceeded",
        ExecutionStatus::PlatformError => "platform_error",
        ExecutionStatus::Cancelled => "cancelled",
        ExecutionStatus::Interrupted => "interrupted",
        ExecutionStatus::Unsupported => "unsupported",
    }
}

fn load_roster(
    project: &std::path::Path,
    config: &SandboxProject,
    student_domain_prefix: &str,
    deliveries: &[DeliveryInfo],
) -> Result<Vec<StudentRosterEntry>, String> {
    let students = read_students_file(project, &config.students_file)?;
    let assignments = read_roster_file(project, &config.assignments_file)?;
    let protocol = match config.delivery_agent.as_ref() {
        Some(DeliveryAgentConfig::Gdrive { .. }) => "gdrive",
        _ => "file",
    };
    validate_assignments_with_protocol(
        &students,
        &assignments,
        student_domain_prefix,
        deliveries,
        protocol,
    )
}

pub fn read_students_file(project: &Path, relative: &str) -> Result<serde_yaml::Value, String> {
    if !Path::new(relative)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
    {
        return read_roster_file(project, relative);
    }
    let bytes = read_roster_bytes(project, relative)?;
    let contents = std::str::from_utf8(&bytes)
        .map_err(|error| format!("invalid UTF-8 in `{relative}`: {error}"))?;
    let roster = thot_engine::parse_roster_csv(contents)
        .map_err(|error| format!("invalid `{relative}`: {error}"))?;
    if let Some((row, error)) = roster.malformed.first() {
        return Err(format!("invalid `{relative}` at row {row}: {error}"));
    }
    let students = roster
        .students
        .into_iter()
        .map(|student| {
            let row = student.source_row.unwrap_or_default();
            let id = student
                .external_id
                .ok_or_else(|| format!("missing student_id in `{relative}` at row {row}"))?;
            let mut value = serde_json::json!({
                "student_id": id,
                "name": student.name,
                "surname": student.surname,
                "email": student.email,
            });
            let object = value
                .as_object_mut()
                .ok_or("internal error: generated CSV student is not an object")?;
            for (key, property) in student.properties {
                object.insert(key, serde_json::Value::String(property));
            }
            Ok(value)
        })
        .collect::<Result<Vec<_>, String>>()?;
    serde_yaml::to_value(serde_json::json!({"students": students}))
        .map_err(|error| error.to_string())
}

pub fn read_roster_file(project: &Path, relative: &str) -> Result<serde_yaml::Value, String> {
    let bytes = read_roster_bytes(project, relative)?;
    serde_yaml::from_slice(&bytes).map_err(|error| format!("invalid `{relative}`: {error}"))
}

fn read_roster_bytes(project: &Path, relative: &str) -> Result<Vec<u8>, String> {
    let path = project_input(project, relative)?;
    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err(format!(
            "project metadata file `{relative}` exceeds the 1 MiB limit"
        ));
    }
    Ok(bytes)
}

#[derive(Debug)]
pub struct StudentRosterEntry {
    pub context: thot_engine::student_context::StudentContext,
    pub selections: Vec<SelectedDelivery>,
}

pub fn validate_assignments(
    students: &serde_yaml::Value,
    assignments: &serde_yaml::Value,
    student_domain_prefix: &str,
    deliveries: &[DeliveryInfo],
) -> Result<Vec<StudentRosterEntry>, String> {
    validate_assignments_with_protocol(
        students,
        assignments,
        student_domain_prefix,
        deliveries,
        "file",
    )
}

fn validate_assignments_with_protocol(
    students: &serde_yaml::Value,
    assignments: &serde_yaml::Value,
    student_domain_prefix: &str,
    deliveries: &[DeliveryInfo],
    delivery_protocol: &str,
) -> Result<Vec<StudentRosterEntry>, String> {
    let student_list = students
        .get("students")
        .and_then(serde_yaml::Value::as_sequence)
        .ok_or("students file must contain a students list")?;
    let assignment_list = assignments
        .get("assignments")
        .and_then(serde_yaml::Value::as_sequence)
        .ok_or("assignments file must contain an assignments list")?;
    let mut ids = std::collections::HashSet::new();
    let mut domain_names = std::collections::HashSet::new();
    for student in student_list {
        let id = student
            .get("student_id")
            .and_then(serde_yaml::Value::as_str)
            .ok_or("each student must have a student_id")?;
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            || !ids.insert(id.to_owned())
        {
            return Err(format!("student ID `{id}` is invalid or duplicated"));
        }
        let domain = format!(
            "{}-{}",
            student_domain_prefix,
            id.replace(|character: char| !character.is_ascii_alphanumeric(), "-")
        );
        if domain.len() > 55 || !domain_names.insert(domain) {
            return Err(format!(
                "student ID `{id}` creates an invalid or duplicate VM name"
            ));
        }
    }
    let mut assignment_map = std::collections::HashMap::new();
    for assignment in assignment_list {
        let members = match (assignment.get("student_id"), assignment.get("student_ids")) {
            (Some(id), None) => vec![id],
            (None, Some(group)) => group
                .as_sequence()
                .filter(|group| !group.is_empty())
                .ok_or("student_ids must be a nonempty list")?
                .iter()
                .collect(),
            _ => return Err("each assignment must specify student_id or student_ids".into()),
        };
        let entries = match assignment.get("deliverables") {
            Some(list)
                if assignment.get("deliverable").is_none()
                    && assignment.get("deliverable_id").is_none() =>
            {
                list.as_sequence()
                    .filter(|list| !list.is_empty())
                    .ok_or("deliverables must be a nonempty list")?
                    .iter()
                    .collect()
            }
            Some(_) => return Err("use either deliverables or a single delivery selector".into()),
            None if assignment.get("deliverable").is_some()
                || assignment.get("deliverable_id").is_some() =>
            {
                vec![assignment]
            }
            None => Vec::new(),
        };
        let mut seen = std::collections::HashSet::new();
        let mut assignment_value = RosterAssignment::default();
        for entry in entries {
            let selected = resolve_assignment_selector(entry, deliveries)?;
            add_selected_delivery(&mut assignment_value, &mut seen, selected, true)?;
        }
        if let Some(resources) = assignment.get("resources") {
            let resources = resources
                .as_mapping()
                .ok_or("resources must be a mapping from property names to selectors")?;
            for (key, value) in resources {
                let key = key
                    .as_str()
                    .ok_or("resource property names must be strings")?;
                if key.is_empty()
                    || !key
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                {
                    return Err(format!(
                        "resource property {key:?} is not a valid property name"
                    ));
                }
                let selectors = value
                    .as_sequence()
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(value));
                if selectors.is_empty() {
                    return Err(format!("resource property {key:?} cannot be an empty list"));
                }
                let mut selected_values = Vec::with_capacity(selectors.len());
                for selector in selectors {
                    let (name, locator) = parse_resource_locator(selector)?;
                    let selected = resolve_named_resource(&name, &locator, deliveries)?;
                    let locator = match selected.info.provider_id.as_deref() {
                        Some(provider_id) => format!("gdrive:{provider_id}"),
                        None => format!("file:{}", selected.info.name),
                    };
                    selected_values.push(serde_json::json!({
                        "name": selected.info.name,
                        "locator": locator,
                        "size_bytes": selected.info.size_bytes
                    }));
                    add_selected_delivery(&mut assignment_value, &mut seen, selected, false)?;
                }
                let property_value = if selectors.len() == 1 {
                    selected_values.into_iter().next().unwrap()
                } else {
                    serde_json::Value::Array(selected_values)
                };
                if assignment_value
                    .properties
                    .insert(key.to_owned(), property_value)
                    .is_some()
                {
                    return Err(format!("resource property {key:?} is duplicated"));
                }
            }
        }
        for member in members {
            let id = member
                .as_str()
                .ok_or("each group member must be a student ID")?;
            if !ids.contains(id)
                || assignment_map
                    .insert(id.to_owned(), assignment_value.clone())
                    .is_some()
            {
                return Err(format!("assignment for `{id}` is unknown or duplicated"));
            }
        }
    }
    student_list
        .iter()
        .map(|student| {
            let id = student
                .get("student_id")
                .and_then(serde_yaml::Value::as_str)
                .ok_or("student missing student_id")?;
            let assignment = assignment_map.remove(id).unwrap_or_default();
            let selections = assignment.selections;
            let roster = student_input_from_yaml(student, id)?;
            let mut assignment_properties = assignment.properties;
            let locators = assignment
                .legacy_selections
                .iter()
                .map(|selection| {
                    let value = if delivery_protocol == "gdrive" {
                        selection
                            .info
                            .provider_id
                            .as_deref()
                            .map(|provider_id| format!("gdrive:{provider_id}"))
                            .unwrap_or_else(|| format!("file:{}", selection.info.name))
                    } else {
                        format!("file:{}", selection.info.name)
                    };
                    serde_json::Value::String(value)
                })
                .collect::<Vec<_>>();
            match locators.as_slice() {
                [] => (),
                [single] => {
                    assignment_properties.insert("deliverable".into(), single.clone());
                }
                _ => {
                    assignment_properties
                        .insert("deliverables".into(), serde_json::Value::Array(locators));
                }
            }
            let context =
                thot_engine::student_context::join_student(&roster, &assignment_properties)
                    .map_err(|error| format!("student `{id}`: {error}"))?;
            Ok(StudentRosterEntry {
                context,
                selections,
            })
        })
        .collect()
}

fn student_input_from_yaml(
    value: &serde_yaml::Value,
    student_id: &str,
) -> Result<thot_core::StudentInput, String> {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(serde_yaml::Value::as_str)
            .map(ToOwned::to_owned)
    };
    let mut properties = std::collections::BTreeMap::new();
    if let Some(mapping) = value.as_mapping() {
        for (key, value) in mapping {
            let Some(key) = key.as_str() else { continue };
            if matches!(
                key,
                "student_id"
                    | "name"
                    | "surname"
                    | "email"
                    | "external_id"
                    | "group"
                    | "center"
                    | "birth_date"
                    | "properties"
            ) {
                continue;
            }
            if let Some(value) = value.as_str() {
                properties.insert(key.to_owned(), value.to_owned());
            }
        }
    }
    if let Some(mapping) = value
        .get("properties")
        .and_then(serde_yaml::Value::as_mapping)
    {
        for (key, value) in mapping {
            let key = key
                .as_str()
                .ok_or("student property keys must be strings")?;
            let value = value
                .as_str()
                .ok_or_else(|| format!("student property {key:?} must be a string in Sprint 1"))?;
            properties.insert(key.to_owned(), value.to_owned());
        }
    }
    Ok(thot_core::StudentInput {
        source_row: None,
        name: text("name").unwrap_or_default(),
        surname: text("surname"),
        email: text("email").unwrap_or_default(),
        external_id: Some(student_id.to_owned()),
        group_name: text("group"),
        center: text("center"),
        birth_date: text("birth_date"),
        properties,
    })
}

#[derive(Debug, Clone)]
pub struct SelectedDelivery {
    selector: DeliverySelector,
    info: DeliveryInfo,
}

#[derive(Debug, Clone, Default)]
struct RosterAssignment {
    selections: Vec<SelectedDelivery>,
    legacy_selections: Vec<SelectedDelivery>,
    properties: serde_json::Map<String, serde_json::Value>,
}

fn add_selected_delivery(
    assignment: &mut RosterAssignment,
    seen: &mut std::collections::HashSet<usize>,
    selected: SelectedDelivery,
    legacy: bool,
) -> Result<(), String> {
    let index = assignment
        .selections
        .iter()
        .position(|existing| existing.selector == selected.selector)
        .unwrap_or(usize::MAX);
    if index != usize::MAX {
        return Err(format!(
            "delivery {:?} occurs more than once in the assignment",
            selected.info.name
        ));
    }
    // Selector identity is unique after inventory resolution. `seen` also
    // guards duplicate references when selectors use different spellings.
    if let Some(existing_index) = assignment
        .selections
        .iter()
        .position(|existing| existing.info == selected.info)
    {
        if !seen.insert(existing_index) {
            return Err(format!(
                "delivery {:?} occurs more than once in the assignment",
                selected.info.name
            ));
        }
    } else {
        seen.insert(assignment.selections.len());
    }
    if legacy {
        assignment.legacy_selections.push(selected.clone());
    }
    assignment.selections.push(selected);
    Ok(())
}

fn resolve_assignment_selector(
    entry: &serde_yaml::Value,
    deliveries: &[DeliveryInfo],
) -> Result<SelectedDelivery, String> {
    let field = |key| {
        entry
            .get(key)
            .map(|value| {
                value
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| format!("{key} must be a nonempty string"))
            })
            .transpose()
    };
    let name = field("deliverable")?;
    let provider_id = field("deliverable_id")?;
    let description = match (name, provider_id) {
        (Some(name), Some(id)) => format!("deliverable `{name}` with ID `{id}`"),
        (Some(name), None) => format!("deliverable `{name}`"),
        (None, Some(id)) => format!("deliverable_id `{id}`"),
        (None, None) => return Err("each delivery selector needs a deliverable name or ID".into()),
    };
    let mut matches = deliveries.iter().filter(|info| {
        name.is_none_or(|name| info.name == name)
            && provider_id.is_none_or(|id| info.provider_id.as_deref() == Some(id))
    });
    let info = matches.next().ok_or_else(|| {
        let fix = if name.is_some() && provider_id.is_some() {
            ". If you changed the name, update or remove deliverable_id"
        } else {
            ""
        };
        format!("{description} was not found in the configured delivery source{fix}")
    })?;
    if matches.next().is_some() {
        return Err(format!(
            "{description} is ambiguous. Specify a unique deliverable_id."
        ));
    }
    Ok(selected_delivery(info))
}

fn parse_resource_locator(value: &serde_yaml::Value) -> Result<(Option<String>, String), String> {
    let (name, locator) = if let Some(locator) = value.as_str() {
        (None, locator.to_owned())
    } else {
        let name = value
            .get("name")
            .and_then(serde_yaml::Value::as_str)
            .map(str::to_owned);
        let locator = value
            .get("locator")
            .and_then(serde_yaml::Value::as_str)
            .map(str::to_owned)
            .or_else(|| name.as_ref().map(|name| format!("file:{name}")))
            .ok_or("resource selector needs a locator or name")?;
        (name, locator)
    };
    if locator.trim().is_empty() {
        return Err("resource locator cannot be empty".into());
    }
    Ok((name, locator))
}

fn resolve_named_resource(
    name: &Option<String>,
    locator: &str,
    deliveries: &[DeliveryInfo],
) -> Result<SelectedDelivery, String> {
    let (protocol, value) = locator
        .split_once(':')
        .map(|(protocol, value)| (protocol, value))
        .unwrap_or(("file", locator));
    if value.is_empty() || !matches!(protocol, "file" | "gdrive") {
        return Err(format!("unsupported resource locator {locator:?}"));
    }
    let mut matches = deliveries.iter().filter(|info| match protocol {
        "file" => {
            info.name == value
                && name.as_ref().is_none_or(|name| name == info.name.as_str())
                && info.provider_id.is_none()
        }
        "gdrive" => {
            info.provider_id.as_deref() == Some(value)
                && name.as_ref().is_none_or(|name| name == info.name.as_str())
        }
        _ => false,
    });
    let info = matches
        .next()
        .ok_or_else(|| format!("resource locator {locator:?} was not found in inventory"))?;
    if matches.next().is_some() {
        return Err(format!("resource locator {locator:?} is ambiguous"));
    }
    Ok(selected_delivery(info))
}

fn selected_delivery(info: &DeliveryInfo) -> SelectedDelivery {
    let selector = match &info.provider_id {
        Some(id) => DeliverySelector::ProviderId(id.clone()),
        None => DeliverySelector::Name(info.name.clone()),
    };
    SelectedDelivery {
        selector,
        info: info.clone(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum DeliverySelector {
    Name(String),
    ProviderId(String),
}

fn selected_locator(selected: &SelectedDelivery) -> String {
    match selected.info.provider_id.as_deref() {
        Some(provider_id) => format!("gdrive:{provider_id}"),
        None => format!("file:{}", selected.info.name),
    }
}

fn bound_resource_locators(task: &thot_core::test_binding::BoundTest) -> Vec<String> {
    fn collect(value: &serde_json::Value, output: &mut Vec<String>) {
        match value {
            serde_json::Value::Array(values) => {
                for value in values {
                    collect(value, output);
                }
            }
            _ => {
                if let Some(locator) = value
                    .get("locator")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| value.as_str())
                {
                    output.push(locator.to_owned());
                }
            }
        }
    }

    let mut locators = Vec::new();
    for (name, value) in &task.parameters {
        if task.specs.get(name).is_some_and(|spec| {
            matches!(
                spec.kind,
                thot_core::test_binding::InputKind::File
                    | thot_core::test_binding::InputKind::Directory
            )
        }) {
            collect(&value.value, &mut locators);
        }
    }
    locators
}

fn read_project_file(project: &std::path::Path, relative: &str) -> Result<Vec<u8>, String> {
    let path = project_input(project, relative)?;
    let metadata =
        fs::symlink_metadata(project.join(relative)).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "project metadata `{relative}` must be a regular file"
        ));
    }
    fs::read(path).map_err(|error| format!("cannot read project metadata `{relative}`: {error}"))
}

fn read_project_file_bounded(
    project: &std::path::Path,
    relative: &str,
    maximum: u64,
) -> Result<Vec<u8>, String> {
    let path = project_input(project, relative)?;
    let metadata = fs::symlink_metadata(project.join(relative))
        .map_err(|error| format!("cannot inspect project input `{relative}`: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "project input `{relative}` must be a regular non-symlink file"
        ));
    }
    if metadata.len() > maximum {
        return Err(format!(
            "project input `{relative}` exceeds its {maximum} byte limit"
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = options
        .open(path)
        .map_err(|error| format!("cannot safely open project input `{relative}`: {error}"))?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(maximum.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > maximum {
        return Err(format!(
            "project input `{relative}` grew beyond its {maximum} byte limit"
        ));
    }
    Ok(bytes)
}

fn roster_result_paths(result_dir: &std::path::Path) -> Result<Vec<String>, String> {
    let mut paths = fs::read_dir(result_dir)
        .map_err(|error| error.to_string())?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            (entry.file_name() != "run.json"
                && entry.file_type().ok().is_some_and(|kind| kind.is_file())
                && path.extension().and_then(|extension| extension.to_str()) == Some("json"))
            .then(|| path.file_name()?.to_str().map(str::to_owned))
            .flatten()
        })
        .collect::<Vec<_>>();
    paths.sort();
    if paths.is_empty() {
        return Err("evaluation completed without any student result records".into());
    }
    Ok(paths)
}

fn yaml_quote(value: &str) -> String {
    serde_yaml::to_string(value).unwrap().trim().to_string()
}

fn new_session_token() -> Result<String, String> {
    use std::io::Read;
    let mut bytes = [0u8; 32];
    fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|e| format!("cannot create session secret: {e}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn change_owner(path: &std::path::Path, uid: u32, gid: u32) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    if unsafe { libc::chown(path.as_ptr(), uid, gid) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

fn clean_stale_delivery_temps(temp_root: &std::path::Path) -> Result<usize, String> {
    let entries = fs::read_dir(temp_root).map_err(|error| error.to_string())?;
    let mut removed = 0;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(id) = name.strip_prefix("thot-delivery-") else {
            continue;
        };
        if uuid::Uuid::parse_str(id).is_err() {
            continue;
        }
        let metadata = fs::symlink_metadata(entry.path()).map_err(|error| error.to_string())?;
        if !metadata.file_type().is_dir() {
            continue;
        }
        let owner = match fs::read_to_string(entry.path().join(".thot-owner")) {
            Ok(owner) => owner,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => continue,
        };
        let Ok(pid) = owner.trim().parse::<i32>() else {
            continue;
        };
        if pid <= 0 || process_is_alive(pid) {
            continue;
        }
        fs::remove_dir_all(entry.path()).map_err(|error| {
            format!(
                "cannot remove abandoned delivery directory {}: {error}",
                entry.path().display()
            )
        })?;
        removed += 1;
    }
    Ok(removed)
}

fn process_is_alive(pid: i32) -> bool {
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

struct TemporaryDirectory(PathBuf);

impl TemporaryDirectory {
    fn create() -> Result<Self, String> {
        let path = TEMP_DIR
            .with(|v| v.borrow().clone())
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("thot-delivery-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).map_err(|error| error.to_string())?;
        fs::write(path.join(".thot-owner"), std::process::id().to_string())
            .map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
                .map_err(|error| error.to_string())?;
        }
        Ok(Self(path))
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct StudentCleanup {
    domain: String,
    disk: PathBuf,
    seed: Option<PathBuf>,
    work: Option<PathBuf>,
}
impl Drop for StudentCleanup {
    fn drop(&mut self) {
        match disk_in_use(&self.disk) {
            Ok(false) => {}
            Ok(true) => {
                let _ = host_command("virsh")
                    .args(["destroy", &self.domain])
                    .status();
                let _ = host_command("virsh")
                    .args(["undefine", &self.domain, "--nvram"])
                    .status();
                match disk_in_use(&self.disk) {
                    Ok(false) => {}
                    Ok(true) => {
                        eprintln!(
                            "cleanup warning: leaving VM disk and work files because domain `{}` still references `{}`",
                            self.domain,
                            self.disk.display()
                        );
                        return;
                    }
                    Err(error) => {
                        eprintln!(
                            "cleanup warning: leaving VM disk and work files because attachment state for `{}` could not be checked: {error}",
                            self.disk.display()
                        );
                        return;
                    }
                }
            }
            Err(error) => {
                eprintln!(
                    "cleanup warning: leaving VM disk and work files because attachment state for `{}` could not be checked: {error}",
                    self.disk.display()
                );
                return;
            }
        }
        let _ = fs::remove_file(&self.disk);
        if let Some(path) = &self.seed {
            let _ = fs::remove_file(path);
        }
        if let Some(path) = &self.work {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn vsock_listener(port: u16) -> Result<std::fs::File, String> {
    use std::os::fd::FromRawFd;
    let fd = unsafe { libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let addr = libc::sockaddr_vm {
        svm_family: libc::AF_VSOCK as libc::sa_family_t,
        svm_reserved1: 0,
        svm_port: port as u32,
        svm_cid: libc::VMADDR_CID_ANY,
        svm_zero: [0; 4],
    };
    let ok = unsafe {
        libc::bind(
            fd,
            &addr as *const _ as *const libc::sockaddr,
            std::mem::size_of_val(&addr) as libc::socklen_t,
        )
    } == 0
        && unsafe { libc::listen(fd, 1) } == 0;
    if !ok {
        let e = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(format!("cannot listen on VSOCK: {e}"));
    }
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

fn socket_deadline(socket: &fs::File, seconds: u32) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let t = libc::timeval {
        tv_sec: seconds.into(),
        tv_usec: 0,
    };
    for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
        if unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                (&t as *const libc::timeval).cast(),
                std::mem::size_of_val(&t) as _,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}
fn accept_vsock(
    listener: &std::fs::File,
    timeout_seconds: u32,
) -> Result<(std::fs::File, u32), String> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let deadline = Instant::now() + Duration::from_secs(u64::from(timeout_seconds));
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!(
                "guest agent did not connect over VSOCK within {timeout_seconds} seconds"
            ));
        }
        let mut poll_fd = libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = remaining.as_millis().min(i32::MAX as u128).max(1) as i32;
        let ready = unsafe { libc::poll(&mut poll_fd, 1, millis) };
        if ready == 0 {
            return Err(format!(
                "guest agent did not connect over VSOCK within {timeout_seconds} seconds"
            ));
        }
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("cannot wait for guest VSOCK connection: {error}"));
        }
        let mut addr: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of_val(&addr) as libc::socklen_t;
        let fd = unsafe {
            libc::accept4(
                listener.as_raw_fd(),
                &mut addr as *mut _ as *mut libc::sockaddr,
                &mut len,
                libc::SOCK_CLOEXEC,
            )
        };
        if fd >= 0 {
            return Ok((unsafe { std::fs::File::from_raw_fd(fd) }, addr.svm_cid));
        }
        let error = std::io::Error::last_os_error();
        if matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        ) {
            continue;
        }
        return Err(format!("cannot accept guest VSOCK connection: {error}"));
    }
}

struct StagingBudget {
    deadline: Instant,
    bytes: u64,
    files: usize,
    max_bytes: u64,
    max_files: usize,
}

impl StagingBudget {
    fn new(max_bytes: u64, max_files: usize, seconds: u32) -> Self {
        Self {
            deadline: Instant::now() + Duration::from_secs(u64::from(seconds)),
            bytes: 0,
            files: 0,
            max_bytes,
            max_files,
        }
    }
}

fn stage_input(
    stream: &mut std::fs::File,
    source: &std::path::Path,
    destination: &str,
    budget: &mut StagingBudget,
) -> Result<(), String> {
    let metadata = fs::symlink_metadata(source).map_err(|e| e.to_string())?;
    if metadata.file_type().is_symlink() {
        return Err(format!("refusing to stage symlink `{}`", source.display()));
    }
    if metadata.is_file() {
        budget.bytes = budget.bytes.saturating_add(metadata.len());
        budget.files += 1;
        if budget.bytes > budget.max_bytes || budget.files > budget.max_files {
            return Err(format!(
                "staged project inputs exceed the configured {} byte or {} file limit",
                budget.max_bytes, budget.max_files
            ));
        }
        return stage_path(stream, source, destination, budget.deadline);
    }
    if !metadata.is_dir() {
        return Err(format!("unsupported project input `{}`", source.display()));
    }
    let mut entries = fs::read_dir(source)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let child_destination = format!(
            "{}/{}",
            destination.trim_end_matches('/'),
            entry.file_name().to_string_lossy()
        );
        stage_input(stream, &entry.path(), &child_destination, budget)?;
    }
    Ok(())
}

fn negotiate_modules(
    stream: &mut fs::File,
    run_id: &str,
    unit_id: &str,
    platform: &SandboxPlatform,
    modules: &std::collections::BTreeMap<String, ResolvedTestModule>,
    deadline: Instant,
) -> Result<std::collections::BTreeSet<String>, String> {
    let (offer, blobs) =
        build_module_offer(run_id, unit_id, platform, modules, ALPINE_NATIVE_TARGET)?;
    let digest = offer.digest().map_err(|error| error.to_string())?;
    write_frame(stream, &AgentRequest::OfferModules(offer)).map_err(|error| error.to_string())?;
    let missing = match read_frame(stream).map_err(|error| error.to_string())? {
        AgentResponse::ModuleNeed {
            plan_sha256,
            missing,
        } if plan_sha256 == digest => missing,
        AgentResponse::ProtocolError(error) => {
            return Err(format!(
                "agent rejected native module offer: {}",
                error.error_message
            ));
        }
        _ => return Err("unexpected agent module offer response".into()),
    };
    let mut requested = std::collections::BTreeSet::new();
    for requested_digest in missing {
        let module = blobs
            .get(&requested_digest)
            .filter(|_| requested.insert(requested_digest.clone()))
            .ok_or("agent requested an unoffered or duplicate module digest")?;
        stage_stream(
            stream,
            module.package_bytes.as_slice(),
            &module.guest_path,
            module.package_bytes.len() as u64,
            &requested_digest,
            deadline,
        )?;
    }
    write_frame(
        stream,
        &AgentRequest::SealModules {
            plan_sha256: digest.clone(),
        },
    )
    .map_err(|error| error.to_string())?;
    match read_frame(stream).map_err(|error| error.to_string())? {
        AgentResponse::ModulesReady { plan_sha256 } if plan_sha256 == digest => {
            Ok(blobs.into_keys().collect())
        }
        AgentResponse::ProtocolError(error) => Err(format!(
            "agent rejected native module seal: {}",
            error.error_message
        )),
        _ => Err("agent did not seal the native module plan".into()),
    }
}

fn build_module_offer<'a>(
    run_id: &str,
    unit_id: &str,
    platform: &SandboxPlatform,
    modules: &'a std::collections::BTreeMap<String, ResolvedTestModule>,
    target: &str,
) -> Result<
    (
        ModuleOffer,
        std::collections::BTreeMap<String, &'a ResolvedTestModule>,
    ),
    String,
> {
    if target != ALPINE_NATIVE_TARGET {
        return Err(format!("unsupported native module target `{target}`"));
    }
    let mut blobs = std::collections::BTreeMap::new();
    let mut metadata_by_digest: std::collections::BTreeMap<String, &ResolvedTestModule> =
        std::collections::BTreeMap::new();
    let mut test_ids = std::collections::BTreeSet::new();
    let mut operations = Vec::new();
    let mut total_bytes = 0u64;
    for test in &platform.tests {
        let Some(module) = modules.get(&test.id) else {
            continue;
        };
        if !test_ids.insert(test.id.as_str()) {
            return Err(format!("duplicate test ID `{}` in module offer", test.id));
        }
        if module.target != target {
            return Err(format!(
                "test `{}` module target `{}` does not match `{target}`",
                test.id, module.target
            ));
        }
        if module.package_bytes.len() as u64 > thot_core::sandbox_protocol::MAX_NATIVE_MODULE_BYTES
        {
            return Err(format!(
                "test `{}` module exceeds the transfer size limit",
                test.id
            ));
        }
        module
            .reference
            .validate()
            .map_err(|error| format!("test `{}` has invalid module metadata: {error}", test.id))?;
        if module.launch_kind == ModuleLaunchKind::Native {
            let manifest = parse_test_module_manifest(&module.manifest_bytes)
                .map_err(|error| format!("test `{}` has an invalid manifest: {error}", test.id))?;
            let pinned = manifest.reference().map_err(|error| {
                format!(
                    "test `{}` has an invalid manifest reference: {error}",
                    test.id
                )
            })?;
            if pinned != module.reference {
                return Err(format!(
                    "test `{}` module reference conflicts with its manifest",
                    test.id
                ));
            }
            manifest
                .verify_package_bytes(&module.package_bytes)
                .map_err(|error| {
                    format!(
                        "test `{}` module bytes do not match the manifest: {error}",
                        test.id
                    )
                })?;
        }
        let Some(operation) = test.builtin.as_ref().or_else(|| {
            module
                .reference
                .capabilities
                .iter()
                .any(|cap| cap.id == thot_core::native_test::CAPABILITY)
                .then(|| test.argv.first())
                .flatten()
        }) else {
            if module.guest_path.ends_with("/module") {
                return Err(format!(
                    "test {} declares a legacy ELF ABI in a native plan",
                    test.id
                ));
            }
            continue;
        };
        if module.launch_kind == ModuleLaunchKind::Native
            && (!module.reference.capabilities.iter().any(|cap| {
                cap.id == thot_core::native_test::CAPABILITY
                    && cap.version == thot_core::native_test::CAPABILITY_VERSION
            }) || !module
                .reference
                .capabilities
                .iter()
                .any(|cap| cap.id == "module.linux-x86_64-elf" && cap.version == 1))
        {
            return Err(format!(
                "test `{}` lacks the native argument ELF capabilities",
                test.id
            ));
        }
        let expected_launch_capability = match module.launch_kind {
            ModuleLaunchKind::Native => thot_core::native_test::CAPABILITY,
            ModuleLaunchKind::ExternElf => "module.linux-x86_64-elf",
            ModuleLaunchKind::ExternShell => "module.posix-shell",
        };
        if !module.reference.capabilities.iter().any(|cap| {
            cap.id == expected_launch_capability
                && cap.version
                    == if module.launch_kind == ModuleLaunchKind::Native {
                        thot_core::native_test::CAPABILITY_VERSION
                    } else {
                        1
                    }
        }) {
            return Err(format!(
                "test `{}` launch capability is not declared",
                test.id
            ));
        }
        let digest = &module.reference.package_sha256;
        let actual_digest = format!("{:x}", Sha256::digest(&module.package_bytes));
        if actual_digest != *digest {
            return Err(format!(
                "test `{}` module digest changed after resolution",
                test.id
            ));
        }
        let manifest_digest = format!("{:x}", Sha256::digest(&module.manifest_bytes));
        if let Some(previous) = metadata_by_digest.get(digest) {
            let previous_manifest = format!("{:x}", Sha256::digest(&previous.manifest_bytes));
            if previous.reference.module_id != module.reference.module_id
                || previous.reference.version != module.reference.version
                || (module.launch_kind == ModuleLaunchKind::Native
                    && previous_manifest != manifest_digest)
                || previous.reference.capabilities != module.reference.capabilities
                || previous.package_bytes != module.package_bytes
            {
                return Err(format!("conflicting metadata for module digest `{digest}`"));
            }
        } else {
            total_bytes = total_bytes.saturating_add(module.package_bytes.len() as u64);
            if total_bytes > thot_core::sandbox_protocol::MAX_NATIVE_PLAN_BYTES {
                return Err("native module offer exceeds the plan transfer size limit".into());
            }
            metadata_by_digest.insert(digest.clone(), module);
        }
        blobs.insert(digest.clone(), module);
        operations.push(OfferedOperation {
            test_id: test.id.clone(),
            operation: operation.clone(),
            module_id: module.reference.module_id.clone(),
            version: module.reference.version.clone(),
            manifest_sha256: manifest_digest,
            executable_sha256: digest.clone(),
            length: module.package_bytes.len() as u64,
            capabilities: module.reference.capabilities.clone(),
            launch_kind: match module.launch_kind {
                ModuleLaunchKind::Native => thot_core::sandbox_protocol::ModuleLaunchKind::Native,
                ModuleLaunchKind::ExternElf => {
                    thot_core::sandbox_protocol::ModuleLaunchKind::ExternElf
                }
                ModuleLaunchKind::ExternShell => {
                    thot_core::sandbox_protocol::ModuleLaunchKind::ExternShell
                }
            },
            parameter_specs: module.parameter_specs.clone(),
        });
    }
    let offer = ModuleOffer {
        run_id: run_id.into(),
        unit_id: unit_id.into(),
        target: ALPINE_NATIVE_TARGET.into(),
        process_abi: thot_core::native_test::VERSION,
        operations,
    };
    Ok((offer, blobs))
}

fn stage_path(
    stream: &mut std::fs::File,
    source: &std::path::Path,
    destination: &str,
    deadline: Instant,
) -> Result<(), String> {
    use std::io::Read;
    const CHUNK_BYTES: usize = 64 * 1024;
    let metadata = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "input `{}` is not a regular non-symlink file",
            source.display()
        ));
    }
    let file_size = metadata.len();
    progress(format!("Staging {destination} ({file_size} bytes)"));
    let mut input = open_staging_source(source)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; CHUNK_BYTES];
    loop {
        if Instant::now() >= deadline {
            return Err(format!(
                "input transfer deadline exceeded while staging {destination}"
            ));
        }
        let count = input.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    let digest = format!("{:x}", hasher.finalize());
    stage_stream(
        stream,
        open_staging_source(source)?,
        destination,
        file_size,
        &digest,
        deadline,
    )
}

fn stage_stream(
    stream: &mut std::fs::File,
    mut input: impl Read,
    destination: &str,
    file_size: u64,
    digest: &str,
    deadline: Instant,
) -> Result<(), String> {
    let mut buffer = vec![0u8; 64 * 1024];
    let transfer_id = uuid::Uuid::new_v4().to_string();
    let mut last_update = Instant::now();
    let mut chunk_index = 0u64;
    let mut sent = 0u64;
    loop {
        if Instant::now() >= deadline {
            return Err(format!(
                "input transfer deadline exceeded while staging {destination}"
            ));
        }
        let count = input.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 && (file_size != 0 || chunk_index > 0) {
            break;
        }
        sent = sent.saturating_add(count as u64);
        let final_chunk = sent == file_size;
        let request = StageFileChunkRequest {
            task_id: transfer_id.clone(),
            file_path: destination.to_string(),
            total_size: file_size,
            expected_sha256: digest.to_owned(),
            chunk_index,
            final_chunk,
            bytes: buffer[..count].to_vec(),
        };
        let task_id = request.task_id.clone();
        write_frame(stream, &AgentRequest::StageFileChunk(request)).map_err(|e| e.to_string())?;
        let response: AgentResponse = read_frame(stream).map_err(|e| e.to_string())?;
        match response {
            AgentResponse::StageFileChunkResult(r)
                if r.task_id == task_id
                    && r.complete == final_chunk
                    && (!final_chunk || r.sha256.as_deref() == Some(digest)) => {}
            _ => return Err("unexpected staging response".into()),
        }
        if last_update.elapsed() >= Duration::from_secs(10) || final_chunk {
            progress(format!(
                "{destination}: guest acknowledged {sent} of {file_size} bytes"
            ));
            last_update = Instant::now();
        }
        chunk_index += 1;
        if final_chunk {
            break;
        }
    }
    if sent != file_size {
        return Err(format!(
            "staged input `{destination}` changed size during transfer"
        ));
    }
    Ok(())
}

fn open_staging_source(source: &std::path::Path) -> Result<fs::File, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    options.open(source).map_err(|error| {
        format!(
            "cannot safely open staged input {}: {error}",
            source.display()
        )
    })
}

fn observation_history(results: &[TestResult]) -> Vec<thot_engine::sandbox::ObservationRecord> {
    results
        .iter()
        .map(
            |(test_id, observation)| thot_engine::sandbox::ObservationRecord {
                test_id: test_id.clone(),
                repetition: 1,
                execution_status: match observation["status"].as_str() {
                    Some("completed") => Some(ExecutionStatus::Completed),
                    Some("timed_out") => Some(ExecutionStatus::TimedOut),
                    Some("resource_exceeded") => Some(ExecutionStatus::ResourceExceeded),
                    Some("platform_error") => Some(ExecutionStatus::PlatformError),
                    Some("cancelled") => Some(ExecutionStatus::Cancelled),
                    Some("interrupted") => Some(ExecutionStatus::Interrupted),
                    Some("unsupported") => Some(ExecutionStatus::Unsupported),
                    _ => None,
                },
                observation: observation.clone(),
            },
        )
        .collect()
}

fn persisted_observations(
    run_dir: &std::path::Path,
    results: &[TestResult],
) -> Result<Vec<TestResult>, String> {
    results
        .iter()
        .map(|(test_id, result)| {
            let observation = if let Some(reference) = result.get("observation_ref") {
                let reference: thot_engine::sandbox_repository::ObservationReference =
                    serde_json::from_value(reference.clone()).map_err(|error| error.to_string())?;
                thot_engine::test_result_store::read_observation(run_dir, &reference)
                    .map_err(|error| error.to_string())?
            } else {
                result.clone()
            };
            Ok((test_id.clone(), observation))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_module(package_bytes: Vec<u8>, version: &str) -> ResolvedTestModule {
        let package_sha256 = format!("{:x}", Sha256::digest(&package_bytes));
        let capabilities = vec![
            thot_core::sandbox_contracts::PlatformCapability {
                id: "module.linux-x86_64-elf".into(),
                version: 1,
            },
            thot_core::sandbox_contracts::PlatformCapability {
                id: thot_core::native_test::CAPABILITY.into(),
                version: thot_core::native_test::CAPABILITY_VERSION,
            },
        ];
        let manifest_bytes = serde_json::to_vec(&TestModuleManifest {
            manifest_version: TEST_MODULE_MANIFEST_VERSION,
            module_id: "thot.test.family".into(),
            version: version.into(),
            package_sha256: package_sha256.clone(),
            capabilities: capabilities.clone(),
            assets: vec![],
        })
        .unwrap();
        ResolvedTestModule {
            reference: TestModuleReference {
                module_id: "thot.test.family".into(),
                version: version.into(),
                package_sha256,
                manifest_version: TEST_MODULE_MANIFEST_VERSION,
                capabilities,
            },
            manifest_bytes,
            package_bytes,
            prior_results_parameter: None,
            parameter_specs: Default::default(),
            guest_path: "/work/.thot/modules/test/module".into(),
            target: ALPINE_NATIVE_TARGET.into(),
            launch_kind: ModuleLaunchKind::Native,
        }
    }

    #[test]
    fn installed_catalogue_rejects_duplicate_operation_keys() {
        let entry = r#"{"module_id":"thot.demo","manifest":"module.json","package":"module","target":"x86_64-unknown-linux-musl","capabilities":[],"prior_results_parameter":null,"parameter_specs":{}}"#;
        let catalogue = format!(r#"{{"demo/run":{entry},"demo/run":{entry}}}"#);
        assert!(serde_json::from_str::<InstalledCatalogue>(&catalogue).is_err());
    }

    #[test]
    fn libvirt_offer_pins_four_operations_but_one_family_blob() {
        let example =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-alpine");
        let (config, _) = settings::load(&example).unwrap();
        let platform = &config.sandbox_platforms[0];
        let module = test_module(b"shared family module".to_vec(), "1.0.0");
        let modules = platform
            .tests
            .iter()
            .map(|test| {
                (
                    test.id.clone(),
                    test_module(module.package_bytes.clone(), "1.0.0"),
                )
            })
            .collect();
        let (offer, blobs) =
            build_module_offer("run", "unit", platform, &modules, ALPINE_NATIVE_TARGET).unwrap();
        assert_eq!(offer.operations.len(), 4);
        assert_eq!(blobs.len(), 1);
        let mut conflicting = modules.clone();
        conflicting
            .get_mut("libvirt-start-vm")
            .unwrap()
            .reference
            .version = "2.0.0".into();
        assert!(
            build_module_offer("run", "unit", platform, &conflicting, ALPINE_NATIVE_TARGET)
                .is_err()
        );
        assert!(
            build_module_offer(
                "run",
                "unit",
                platform,
                &modules,
                "aarch64-unknown-linux-musl"
            )
            .is_err()
        );
        let mut duplicate_platform = platform.clone();
        duplicate_platform
            .tests
            .push(duplicate_platform.tests[0].clone());
        assert!(
            build_module_offer(
                "run",
                "unit",
                &duplicate_platform,
                &modules,
                ALPINE_NATIVE_TARGET
            )
            .is_err()
        );
    }

    #[test]
    fn extern_digest_tracks_bytes_and_paths_cannot_escape_extern_root() {
        let project = TemporaryDirectory::create().unwrap();
        let extern_dir = project.0.join("extern");
        fs::create_dir_all(&extern_dir).unwrap();
        let file = extern_dir.join("inspect.sh");
        fs::write(&file, b"#!/bin/sh\necho one\n").unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-alpine");
        let (config, _) = settings::load(&fixture).unwrap();
        let platform = &config.sandbox_platforms[0];
        let first = resolve_extern_operation(&project.0, platform, "extern/inspect.sh").unwrap();
        fs::write(&file, b"#!/bin/sh\necho two\n").unwrap();
        let second = resolve_extern_operation(&project.0, platform, "extern/inspect.sh").unwrap();
        assert_ne!(first.digest, second.digest);
        assert!(resolve_extern_operation(&project.0, platform, "extern/../escape").is_err());
        #[cfg(unix)]
        {
            let outside = project.0.join("outside.sh");
            fs::write(&outside, b"#!/bin/sh\necho outside\n").unwrap();
            std::os::unix::fs::symlink(&outside, extern_dir.join("linked.sh")).unwrap();
            assert!(resolve_extern_operation(&project.0, platform, "extern/linked.sh").is_err());
        }
    }

    #[test]
    fn nested_kvm_kernel_workaround_is_platform_owned_and_upgrade_persistent() {
        assert_eq!(KVM_ALPINE_REQUIRED_KERNEL_ARGUMENTS, &["no-kvmapf"]);
        assert!(KVM_ALPINE_PREPARATION_REVISION > 1);
        assert!(KVM_ALPINE_KERNEL_ARGUMENT_SETUP.contains("/etc/update-extlinux.conf"));
        assert!(KVM_ALPINE_KERNEL_ARGUMENT_SETUP.contains("update-extlinux"));
        assert!(KVM_ALPINE_KERNEL_ARGUMENT_SETUP.contains("/boot/extlinux.conf"));
        assert!(KVM_ALPINE_KERNEL_ARGUMENT_SETUP.contains("kernel-command-line.txt"));
    }

    #[test]
    fn native_ova_example_resolves_shipped_preparation() {
        let project =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-alpine");
        let (config, _) = settings::load(&project).unwrap();
        let scripts = resolve_preparation_scripts(&project, &config.sandbox_platforms[0]).unwrap();
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].path, "builtin/alpine-libvirt.sh");
        assert!(scripts[0].bytes.starts_with(b"#!/bin/sh\n"));
    }

    #[test]
    fn csv_roster_optional_properties_reach_the_alpine_student_object() {
        let project = TemporaryDirectory::create().unwrap();
        fs::write(
            project.0.join("students.csv"),
            "name,email,student_id,website_url,roster_code\nAda,ada@example.org,00123,https://example.org,00042\n",
        )
        .unwrap();
        let roster = read_students_file(&project.0, "students.csv").unwrap();
        let student = &roster["students"][0];
        assert_eq!(student["student_id"], "00123");
        assert_eq!(student["website_url"], "https://example.org");
        assert_eq!(student["roster_code"], "00042");
    }

    #[test]
    fn yaml_roster_properties_join_with_assignment_locators_and_origins() {
        let value: serde_yaml::Value = serde_yaml::from_str(
            "student_id: '00123'\nname: Ada Example\nemail: ada@example.org\nwebsite_url: https://example.org\nproperties:\n  cohort_code: '0007'\n",
        )
        .unwrap();
        let roster = student_input_from_yaml(&value, "00123").unwrap();
        let assignments = serde_json::Map::from_iter([(
            "deliverable".into(),
            serde_json::Value::String("file:submission.ova".into()),
        )]);
        let context = thot_engine::student_context::join_student(&roster, &assignments).unwrap();

        assert_eq!(context.properties["student_id"], "00123");
        assert_eq!(context.properties["website_url"], "https://example.org");
        assert_eq!(context.properties["cohort_code"], "0007");
        assert_eq!(context.properties["deliverable"], "file:submission.ova");
        assert!(matches!(
            context.origins["website_url"],
            thot_engine::student_context::PropertyOrigin::Roster { .. }
        ));
        assert!(matches!(
            context.origins["deliverable"],
            thot_engine::student_context::PropertyOrigin::Assignment { .. }
        ));
    }

    #[test]
    fn named_multi_file_resources_resolve_stable_locators_into_student_context() {
        let students = serde_yaml::from_str(
            "students:\n  - {student_id: s1, name: Ada, email: ada@example.org}\n  - {student_id: s2, name: Bea, email: bea@example.org}\n",
        )
        .unwrap();
        let assignments = serde_yaml::from_str(
            "assignments:\n  - student_ids: [s1, s2]\n    resources:\n      pdf:\n        - {name: report.pdf, locator: 'file:report.pdf'}\n        - {name: report.pdf, locator: 'gdrive:drive-copy'}\n      ova: {name: lab.ova, locator: 'file:lab.ova'}\n",
        )
        .unwrap();
        let inventory = [
            (None, "report.pdf"),
            (Some("drive-copy"), "report.pdf"),
            (None, "lab.ova"),
        ]
        .map(|(provider_id, name)| {
            serde_json::from_value(serde_json::json!({
                "provider_id": provider_id, "name": name, "size_bytes": 42
            }))
            .unwrap()
        });

        let roster = validate_assignments(&students, &assignments, "test", &inventory).unwrap();
        assert_eq!(roster[0].selections.len(), 3);
        assert_eq!(roster[1].selections.len(), 3);
        assert_eq!(
            roster[0].context.properties["pdf"][0]["locator"],
            "file:report.pdf"
        );
        assert_eq!(
            roster[0].context.properties["pdf"][1]["locator"],
            "gdrive:drive-copy"
        );
        assert_eq!(roster[0].context.properties["ova"]["name"], "lab.ova");
    }

    #[test]
    fn ova_example_declares_a_named_file_parameter() {
        let project =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-alpine");
        let (project, _) = settings::load(&project).unwrap();
        let [import, ..] = project.sandbox_platforms[0].tests.as_slice() else {
            panic!("OVA example must declare an import test");
        };
        assert_eq!(import.builtin.as_deref(), Some("libvirt/import_ova"));
        assert_eq!(import.parameters["ova"], "$.student.lab_vm");
    }

    #[test]
    fn all_unassigned_run_persists_zero_grades_without_a_guest_agent() {
        let template =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-alpine");
        fn copy_tree(source: &Path, target: &Path) {
            fs::create_dir_all(target).unwrap();
            for entry in fs::read_dir(source).unwrap() {
                let entry = entry.unwrap();
                let destination = target.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    copy_tree(&entry.path(), &destination);
                } else {
                    fs::copy(entry.path(), destination).unwrap();
                }
            }
        }
        let scratch = TemporaryDirectory::create().unwrap();
        copy_tree(&template, &scratch.0);
        fs::write(scratch.0.join("assignments.yaml"), "assignments: []").unwrap();
        fs::write(
            scratch.0.join("students.yaml"),
            "students: [{student_id: first}, {student_id: second}]",
        )
        .unwrap();

        let id = uuid::Uuid::new_v4();
        run_with_id(&scratch.0, &scratch.0.join("absent-agent"), id, None).unwrap();
        let run_dir = scratch.0.join("results").join(id.to_string());
        for student in ["first", "second"] {
            let report: serde_json::Value =
                serde_json::from_slice(&fs::read(run_dir.join(format!("{student}.json"))).unwrap())
                    .unwrap();
            assert_eq!(report["grade"], 0);
            assert_eq!(report["scale"], 10);
            assert_eq!(report["assessment_status"], "complete");
            assert_eq!(report["cleanup_status"], "not_required");
            assert_eq!(report["delivery_status"], "not_delivered");
            let tests = report["tests"].as_array().unwrap();
            assert_eq!(tests.len(), 4);
            for test in tests {
                assert_eq!(test["result"]["status"], "skipped");
                assert_eq!(test["result"]["stdout"], "");
                assert_eq!(test["result"]["stderr"], "");
                assert!(test["result"]["exit_code"].is_null());
            }
        }
    }

    #[test]
    fn mixed_roster_keeps_unassigned_students_and_resolves_group_deliveries() {
        let students = serde_yaml::from_str("students: [{student_id: missing}, {student_id: both}, {student_id: teammate}, {student_id: ova}, {student_id: pdf}]").unwrap();
        let assignments = serde_yaml::from_str(
            r#"
assignments:
  - student_ids: [both, teammate]
    deliverables: [{deliverable: vm.ova}, {deliverable: report.pdf}]
  - {student_id: ova, deliverable: vm.ova}
  - {student_id: pdf, deliverable_id: drive-pdf}
"#,
        )
        .unwrap();
        let inventory = ["vm.ova", "report.pdf"].map(|name| {
            serde_json::from_value(serde_json::json!({
                "name": name, "size_bytes": 1,
                "provider_id": (name == "report.pdf").then_some("drive-pdf")
            }))
            .unwrap()
        });
        let roster = validate_assignments(&students, &assignments, "test", &inventory).unwrap();
        assert_eq!(roster[0].context.student_id, "missing");
        assert_eq!(roster[3].context.properties["deliverable"], "file:vm.ova");
        assert_eq!(
            roster[1].context.properties["deliverables"],
            serde_json::json!(["file:vm.ova", "file:report.pdf"])
        );
        for (entry, count) in roster.iter().zip([0, 2, 2, 1, 1]) {
            assert_eq!(entry.selections.len(), count);
        }
        assert!(
            validate_assignments(&students, &assignments, "test", &inventory[..1])
                .unwrap_err()
                .contains("report.pdf")
        );
        let unavailable =
            serde_yaml::from_str("assignments: [{student_id: pdf, deliverable_id: drive-pdf}]")
                .unwrap();
        assert!(
            validate_assignments(&students, &unavailable, "test", &inventory[..1])
                .unwrap_err()
                .contains("drive-pdf")
        );
    }

    #[test]
    fn assignment_accepts_a_filename_and_matching_drive_id() {
        let students = serde_yaml::from_str("students: [{student_id: student1}]").unwrap();
        let deliveries = [
            ("first", "report.pdf"),
            ("second", "report.pdf"),
            ("third", "other.pdf"),
        ]
        .map(|(id, name)| {
            serde_json::from_value(serde_json::json!({
                "name": name, "size_bytes": 42, "provider_id": id,
            }))
            .unwrap()
        });
        let assign = |selector: &str| {
            let assignments = serde_yaml::from_str(&format!(
                "assignments: [{{student_id: student1, {selector}}}]"
            ))
            .unwrap();
            validate_assignments(&students, &assignments, "test", &deliveries)
        };
        let selected = assign("deliverable: report.pdf, deliverable_id: second").unwrap();
        assert_eq!(
            selected[0].selections[0].info.provider_id.as_deref(),
            Some("second")
        );
        assert!(
            assign("deliverable: report.pdf")
                .unwrap_err()
                .contains("ambiguous")
        );
        assert!(
            assign("deliverable: report.pdf, deliverable_id: third")
                .unwrap_err()
                .contains("update or remove")
        );
        assert!(assign("deliverable_id: second").is_ok());
    }

    #[test]
    fn bundled_project_uses_the_shared_v2_schema_and_passes_validation() {
        let project_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/kvm-alpine-poc")
            .canonicalize()
            .unwrap();
        let bytes = fs::read(project_root.join("configuration.thot.yaml")).unwrap();
        let project: SandboxProject = serde_yaml::from_slice(&bytes).unwrap();
        project.validate().unwrap();
        let platform = &project.sandbox_platforms[0];
        let preparation = resolve_preparation_scripts(&project_root, platform).unwrap();
        assert_eq!(preparation.len(), 1);
        assert_eq!(preparation[0].path, "extern/preparation/verify-bash.sh");
        let modules = resolve_test_modules(&project_root, platform).unwrap();
        let module = modules.get("portable-module-sum").unwrap();
        assert_eq!(module.reference.module_id, "thot.smoke.sum-check");
        assert_eq!(module.reference.package_sha256.len(), 64);
    }

    #[test]
    fn project_inputs_reject_parent_paths_and_outside_symlinks() {
        let root = std::env::temp_dir().join(format!("thot-sandbox-path-{}", uuid::Uuid::new_v4()));
        let outside =
            std::env::temp_dir().join(format!("thot-sandbox-outside-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        fs::write(&outside, b"outside").unwrap();
        assert!(project_input(&root, "../escape").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
            assert!(project_input(&root, "escape").is_err());
        }
        let _ = fs::remove_file(outside);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn stale_delivery_cleanup_removes_only_dead_owned_directories() {
        let root = std::env::temp_dir().join(format!("thot-temp-cleanup-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let stale = root.join(format!("thot-delivery-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&stale).unwrap();
        fs::write(stale.join(".thot-owner"), i32::MAX.to_string()).unwrap();
        fs::write(stale.join("submission"), b"temporary").unwrap();
        let active = root.join(format!("thot-delivery-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&active).unwrap();
        fs::write(active.join(".thot-owner"), std::process::id().to_string()).unwrap();
        let unmarked = root.join(format!("thot-delivery-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&unmarked).unwrap();

        assert_eq!(clean_stale_delivery_temps(&root).unwrap(), 1);
        assert!(!stale.exists());
        assert!(active.exists());
        assert!(unmarked.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
