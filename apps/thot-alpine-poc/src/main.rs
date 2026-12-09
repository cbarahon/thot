pub mod platform;
pub mod settings;
use platform::{GuestPlatform, ResolvedPreparationScript};
use sha2::{Digest, Sha256, Sha512};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use thot_core::{sandbox_contracts::*, sandbox_project::*, sandbox_protocol::*};
pub mod share;
use thot_delivery::{DeliveryInfo, build_agent, default_student_input_root};

fn check_cancel_requested(project: &Path, run_id: &str) -> Result<(), String> {
    let path = project
        .join("results/.jobs")
        .join(run_id)
        .join("cancel.request");
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            Err("evaluation cancelled by request".into())
        }
        Ok(_) => Err("cancellation marker is not a regular file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("cannot check run cancellation request: {error}")),
    }
}

// KVM's asynchronous page-fault path can leave nested guest vCPUs stuck in
// kvm_async_pf_task_wait_schedule on some hosts. This is a platform-owned
// boot policy for the Alpine guest that runs nested KVM, not the OVA guest.
#[cfg(test)]
const KVM_ALPINE_PREPARATION_REVISION: u32 = 3;
#[cfg(test)]
const KVM_ALPINE_REQUIRED_KERNEL_ARGUMENTS: &[&str] = &["no-kvmapf"];
#[cfg(test)]
const KVM_ALPINE_KERNEL_ARGUMENT_SETUP: &str =
    include_str!("../../../deploy/native/alpine-kernel-policy.sh");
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

fn student_supplementary_groups(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::KvmDebian => "libvirt, kvm",
        _ => "thot-student",
    }
}

fn progress(message: impl std::fmt::Display) {
    eprintln!(
        "{}  {}",
        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        message
    );
}

fn new_result_run_id(project: &Path) -> Result<String, String> {
    let project = project.canonicalize().map_err(|error| error.to_string())?;
    let base = format!("run_{}", chrono::Utc::now().format("%Y-%m-%d-%H-%M-%S"));
    let results = project.join("results");
    let mut candidate = base.clone();
    let mut suffix = 0u32;
    while results.join(&candidate).exists() {
        suffix += 1;
        candidate = format!("{base}-{suffix:02}");
    }
    Ok(candidate)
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
    let result_run_id = new_result_run_id(project_path)?;
    run_with_result_id(project_path, agent_path, id, &result_run_id, delivery)
}

pub fn run_with_result_id(
    project_path: &std::path::Path,
    agent_path: &std::path::Path,
    job_id: uuid::Uuid,
    result_run_id: &str,
    delivery: Option<&str>,
) -> Result<(), String> {
    let mut repository = None;
    let result = execute_project(
        project_path,
        agent_path,
        job_id,
        result_run_id,
        delivery,
        &mut repository,
    );
    if let Err(error) = &result
        && let Some(mut repo) = repository
    {
        repo.mark_failed(error)?;
    }
    result
}

fn execute_project(
    project_path: &std::path::Path,
    agent_path: &std::path::Path,
    job_id: uuid::Uuid,
    evaluation_id: &str,
    delivery: Option<&str>,
    repository: &mut Option<thot_engine::sandbox_repository::ProjectRunRepository>,
) -> Result<(), String> {
    let project = project_path.canonicalize().map_err(|e| e.to_string())?;
    progress("Loading project and checking submission inventory");
    let (mut config, runtime) = settings::load(&project)?;
    let provider = config.sandbox_platforms[0]
        .provider_kind()
        .map_err(|error| error.to_string())?;
    let guest_platform = GuestPlatform::for_kind(provider)?;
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
    let delivery_matchers = p
        .tests
        .iter()
        .map(SandboxTest::delivery_matcher)
        .collect::<Result<Vec<_>, _>>()?;
    let test_modules = resolve_test_modules(&project, p, &config.schema_version)?;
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
    if !runtime.virtiofs_enabled
        && p.tests
            .iter()
            .any(|test| test.builtin.as_deref() == Some("import/csv"))
    {
        return Err("import/csv requires the virtiofs input exchange".into());
    }
    for (test_id, module) in &test_modules {
        if module.output_specs.is_empty() {
            continue;
        }
        if !runtime.virtiofs_enabled {
            return Err(format!(
                "test {test_id} declares output artifacts; enable the qualified virtiofs transport"
            ));
        }
        let declared_bytes = module
            .output_specs
            .iter()
            .fold(0u64, |total, spec| total.saturating_add(spec.max_bytes));
        if module.output_specs.len() > runtime.virtiofs_output_inodes as usize
            || declared_bytes > runtime.virtiofs_output_bytes
        {
            return Err(format!(
                "test {test_id} output declarations exceed the configured virtiofs byte/inode quota"
            ));
        }
    }
    let needs_vm = roster.iter().any(|entry| {
        p.tests.iter().enumerate().any(|(index, test)| {
            let module = test_modules.get(&test.id);
            if !test_requires_delivery(test, module)
                || uses_student_selector(test, module, &config.schema_version)
            {
                return true;
            }
            entry.selections.iter().any(|selected| {
                delivery_matchers[index]
                    .as_ref()
                    .is_none_or(|regex| regex.is_match(&selected.info.name))
            })
        })
    });
    let protocol = if runtime.virtiofs_enabled {
        ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION
    } else if p.tests.iter().any(|test| test.builtin.is_some()) {
        ALPINE_PROTOCOL_VERSION
    } else {
        ALPINE_LEGACY_PROTOCOL_VERSION
    };
    let agent = if needs_vm {
        for input in &p.inputs {
            if let Some(path) = &input.path {
                let _ = project_input(&project, path)?;
            }
        }
        progress("Checking KVM host tools, memory and libvirt network");
        preflight_host(p.lifecycle.template_vm.memory_mib)?;
        if runtime.virtiofs_enabled {
            share::probe_exchange(
                runtime.virtiofs_output_bytes,
                runtime.virtiofs_output_inodes,
            )?;
        }
        let agent = agent_path
            .canonicalize()
            .map_err(|error| format!("guest agent binary unavailable: {error}"))?;
        progress("Checking the installed guest agent");
        let agent_version = host_command(&agent)
            .arg("--version")
            .output()
            .map_err(|error| format!("cannot execute the Alpine guest agent: {error}"))?;
        let installed = String::from_utf8_lossy(&agent_version.stdout);
        let mut fields = installed.split_whitespace();
        let installed_version = fields.next().unwrap_or_default();
        let installed_protocol = fields
            .next()
            .and_then(|field| field.strip_prefix("protocol="))
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or_default();
        let version_matches = p.lifecycle.agent.version == "installed"
            || installed_version == p.lifecycle.agent.version;
        if !agent_version.status.success() || !version_matches || installed_protocol < protocol {
            return Err(format!(
                "guest agent version/protocol mismatch; project requires {} with protocol {protocol}, installed binary reports {}",
                p.lifecycle.agent.version,
                installed.trim()
            ));
        }
        Some(agent)
    } else {
        None
    };
    let control_job_id = job_id.to_string();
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
            evaluation_id,
            &config.project_id,
            &snapshot_files,
        )?,
    );
    run_repository.append_event(
        "platform.provider_selected",
        serde_json::json!({"platform_id": p.id, "provider": provider}),
    )?;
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
        let temp_dir = runtime.temp_dir.clone().unwrap_or_else(|| root.join("tmp"));
        fs::create_dir_all(&temp_dir)
            .map_err(|e| format!("cannot create {}: {e}", temp_dir.display()))?;
        TEMP_DIR.with(|v| *v.borrow_mut() = Some(temp_dir.clone()));
        let lock = RunLock::acquire(root.join(format!(".thot-{}.lock", guest_platform.slug)))?;
        if runtime.virtiofs_enabled || unsafe { libc::geteuid() } == 0 {
            let domains = run(&["virsh", "list", "--all", "--name"])?
                .lines()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect::<std::collections::HashSet<_>>();
            let recovered = share::recover_exchanges(&root.join(".thot-exchanges"), &domains)?;
            if recovered > 0 {
                progress(format!(
                    "Recovered {recovered} abandoned virtiofs exchange(s)"
                ));
            }
        }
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
            &guest_platform,
            &config.project_id,
            &preparation_scripts,
            run_repository,
            runtime.virtiofs_enabled,
        )?;
        Some(lock)
    } else {
        None
    };
    let mut domain_names = std::collections::HashSet::new();
    let mut delivery_digests = std::collections::HashMap::new();
    let total = roster.len();
    let input_pool = if needs_vm {
        let temp_root = TEMP_DIR
            .with(|value| value.borrow().clone())
            .unwrap_or_else(|| root.join("tmp"));
        Some(
            thot_delivery::ArtifactPool::new(
                temp_root.join(format!("thot-input-pool-{evaluation_id}")),
                config.delivery_limits.clone(),
            )
            .map_err(|error| error.to_string())?,
        )
    } else {
        None
    };
    let mut remaining_input_consumers = std::collections::HashMap::new();
    for entry in &roster {
        let needed = delivery_matchers
            .iter()
            .flat_map(|matcher| {
                matching_deliveries(&entry.selections, |name| {
                    matcher.as_ref().is_none_or(|regex| regex.is_match(name))
                })
            })
            .collect::<std::collections::HashSet<_>>();
        for position in needed {
            *remaining_input_consumers
                .entry(entry.selections[position].selector.clone())
                .or_insert(0usize) += 1;
        }
    }
    let mut run_input_leases =
        std::collections::HashMap::<DeliverySelector, thot_delivery::InputLease>::new();
    let unassigned = roster
        .iter()
        .filter(|entry| entry.selections.is_empty())
        .count();
    let mut students_with_failed_tests = 0;
    for (index, entry) in roster.into_iter().enumerate() {
        check_cancel_requested(&project, &control_job_id)?;
        let id = entry.context.student_id.clone();
        let selections = entry.selections;
        let test_deliveries = p
            .tests
            .iter()
            .enumerate()
            .map(|(index, test)| {
                plan_student_test(
                    test,
                    test_modules.get(&test.id),
                    &entry.context,
                    &selections,
                    delivery_matchers[index].as_ref(),
                    runtime.virtiofs_enabled,
                    &config.schema_version,
                )
            })
            .collect::<Vec<_>>();
        let needed: std::collections::HashSet<_> = test_deliveries
            .iter()
            .filter_map(|result| result.as_ref().ok())
            .flat_map(|plan| &plan.positions)
            .copied()
            .collect();
        let has_assignments = !selections.is_empty();
        let has_runnable_test = p.tests.iter().enumerate().any(|(index, test)| {
            !test_requires_delivery(test, test_modules.get(&test.id))
                || uses_student_selector(test, test_modules.get(&test.id), &config.schema_version)
                || test_deliveries[index]
                    .as_ref()
                    .map_or(true, |plan| !plan.positions.is_empty())
        });
        if !has_runnable_test {
            let results = p
                .tests
                .iter()
                .map(|test| (test.id.clone(), false, not_delivered(test)))
                .collect();
            persist_student_result(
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
            )?;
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
        if selections.len() > 1
            && p.inputs.iter().any(|input| {
                let destination = input.copy_to.replace("{student_id}", &id);
                let normalized = Path::new(&destination).components().collect::<PathBuf>();
                let reserved = Path::new("/work/.thot/deliveries");
                normalized.starts_with(reserved) || reserved.starts_with(&normalized)
            })
        {
            return Err(format!(
                "{id}: configured input destination overlaps /work/.thot/deliveries"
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
        let mut exchange = if runtime.virtiofs_enabled {
            let default_scheme = if matches!(
                config.delivery_agent.as_ref(),
                Some(DeliveryAgentConfig::Gdrive { .. })
            ) {
                thot_delivery::LocatorScheme::ProviderName
            } else {
                thot_delivery::LocatorScheme::File
            };
            let mut positions = needed.iter().copied().collect::<Vec<_>>();
            positions.sort_unstable();
            let mut exchange_inputs = Vec::with_capacity(positions.len());
            for position in positions {
                let selected = &selections[position];
                let raw_locator = match &selected.selector {
                    DeliverySelector::Name(name) => name.clone(),
                    DeliverySelector::ProviderId(provider_id) => format!("gdrive:{provider_id}"),
                };
                let locator = thot_delivery::resolve_locator(
                    &raw_locator,
                    if selected.info.mime_type.as_deref() == Some("inode/directory") {
                        thot_core::test_binding::InputKind::Directory
                    } else {
                        thot_core::test_binding::InputKind::File
                    },
                    thot_delivery::SourceConfig {
                        default_scheme,
                        allow_gdrive: true,
                    },
                )
                .map_err(|error| error.to_string())?;
                let lease = if let Some(lease) = run_input_leases.get(&selected.selector) {
                    lease.clone()
                } else {
                    let lease = input_pool
                        .as_ref()
                        .ok_or("input pool unavailable for virtiofs exchange")?
                        .acquire(&mut *delivery_agent, &locator, &selected.info)
                        .map_err(|error| format!("{id}: {error}"))?;
                    run_input_leases.insert(selected.selector.clone(), lease.clone());
                    lease
                };
                exchange_inputs.push(share::ExchangeInput {
                    slot: format!("slot-{position:04}"),
                    name: selected.info.name.clone(),
                    legacy_paths: if position == 0 {
                        p.inputs
                            .iter()
                            .filter(|input| input.role == "student-deliverable")
                            .map(|input| input.copy_to.replace("{student_id}", &id))
                            .collect()
                    } else {
                        vec![format!("/work/.thot/deliveries/{}", position + 1)]
                    },
                    lease,
                });
            }
            for (position, test) in p.tests.iter().enumerate() {
                if test.builtin.as_deref() != Some("import/csv") {
                    continue;
                }
                let (file, name) = instructor_csv(&project, test)?;
                let directory = file
                    .parent()
                    .and_then(Path::to_str)
                    .ok_or("invalid CSV directory")?;
                let mut source = thot_delivery::LocalFilesystemAgent::new(&project, directory)
                    .map_err(|e| e.to_string())?;
                let item = thot_delivery::DeliveryAgent::list(&mut source)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|item| item.name == name)
                    .ok_or("CSV missing from instructor inventory")?;
                if item.size_bytes > 16 * 1024 * 1024 {
                    return Err("instructor CSV exceeds size limit".into());
                }
                let locator = thot_delivery::resolve_locator(
                    &name,
                    thot_core::test_binding::InputKind::File,
                    thot_delivery::SourceConfig {
                        default_scheme: thot_delivery::LocatorScheme::File,
                        allow_gdrive: false,
                    },
                )
                .map_err(|e| e.to_string())?;
                let lease = input_pool
                    .as_ref()
                    .ok_or("input pool unavailable")?
                    .acquire(&mut source, &locator, &item)
                    .map_err(|e| e.to_string())?;
                exchange_inputs.push(share::ExchangeInput {
                    slot: format!("instructor-{position:04}"),
                    name,
                    legacy_paths: vec![],
                    lease,
                });
            }
            Some(share::prepare_exchange(
                &root.join(".thot-exchanges"),
                &evaluation_id,
                &format!("{evaluation_id}-{id}"),
                &domain,
                &exchange_inputs,
                &share::ExchangeLimits {
                    output_bytes: runtime.virtiofs_output_bytes,
                    output_inodes: runtime.virtiofs_output_inodes,
                },
            )?)
        } else {
            None
        };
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
            exchange: exchange.take(),
        };
        let run_id = evaluation_id.to_owned();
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
        let student_groups = student_supplementary_groups(guest_platform.kind);
        let mut user = format!(
            "#cloud-config\nusers:\n  - default\n  - name: thot-student\n    uid: 1001\n    primary_group: thot-student\n    groups: [{student_groups}]\n    shell: {}\n    lock_passwd: true\n    sudo: []\nwrite_files:\n  - path: /usr/local/bin/thot-alpine-agent\n    permissions: '0755'\n    encoding: b64\n    content: ",
            guest_platform.guest_shell
        );
        user.push_str(&base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            agent_bytes,
        ));
        user.push_str("\n  - path: /etc/thot-agent-token\n    permissions: '0400'\n    content: ");
        user.push_str(&yaml_quote(&token));
        if p.network.student_tests == "allow" {
            user.push_str("\n  - path: /etc/thot-student-network\n    permissions: '0444'\n    content: allow");
        }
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
        let mut install_args = vec![
            "virt-install".to_owned(),
            "--name".into(),
            domain.clone(),
            "--import".into(),
            "--osinfo".into(),
            "generic".into(),
            "--memory".into(),
            p.lifecycle.template_vm.memory_mib.to_string(),
            "--vcpus".into(),
            p.lifecycle.template_vm.vcpu.to_string(),
            "--cpu".into(),
            "host-passthrough".into(),
            "--disk".into(),
            disk.to_string_lossy().into_owned(),
            "--disk".into(),
            seed_disk,
            "--network".into(),
            if p.network.student_tests == "allow" {
                "network=default"
            } else {
                "none"
            }
            .into(),
            "--vsock".into(),
            "cid.auto=yes".into(),
            "--graphics".into(),
            "none".into(),
            "--noautoconsole".into(),
        ];
        if let Some(exchange) = &cleanup.exchange {
            exchange.attach_exchange(&mut install_args)?;
        }
        run_owned(&install_args)?;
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
                if answer.protocol_version == protocol
                    && answer.supported_versions.contains(&protocol)
                    && answer.nonce == handshake.nonce =>
            {
                if protocol >= ALPINE_PROTOCOL_VERSION
                    && answer.native_target.as_deref() != Some(ALPINE_NATIVE_TARGET)
                {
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
        if protocol == ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION
            && !guest_capabilities.iter().any(|capability| {
                capability.id == "files.virtiofs-mount" && capability.version == 1
            })
        {
            return Err("guest agent lacks the required virtiofs mount capability".into());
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
        if protocol >= ALPINE_VIRTIOFS_PROTOCOL_VERSION {
            let exchange = cleanup
                .exchange
                .as_ref()
                .ok_or("virtiofs protocol selected without an exchange")?;
            let descriptor = exchange.descriptor();
            write_frame(
                &mut stream,
                &AgentRequest::PrepareExchange(descriptor.clone()),
            )
            .map_err(|error| error.to_string())?;
            match read_frame::<_, AgentResponse>(&mut stream).map_err(|error| error.to_string())? {
                AgentResponse::ExchangeReady(ready)
                    if ready.run_id == run_id
                        && ready.student_unit_id == unit_id
                        && ready.input_manifest_sha256 == descriptor.input_manifest_sha256
                        && ready.input_read_only
                        && ready.output_writable => {}
                AgentResponse::ProtocolError(error) => {
                    return Err(format!(
                        "guest virtiofs mount failed: {}",
                        error.error_message
                    ));
                }
                _ => {
                    return Err(
                        "guest virtiofs readiness response did not match the session".into(),
                    );
                }
            }
        }
        let offered = if protocol >= ALPINE_PROTOCOL_VERSION {
            let deadline =
                Instant::now() + Duration::from_secs(runtime.transfer_timeout_seconds.into());
            negotiate_modules(&mut stream, &run_id, &unit_id, p, &test_modules, deadline)?
        } else {
            Default::default()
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
        let mut delivery_paths = vec![String::new(); selections.len()];
        let mut legacy_delivery_paths = vec![String::new(); selections.len()];
        for (position, selected) in selections.iter().enumerate() {
            check_cancel_requested(&project, &control_job_id)?;
            if !needed.contains(&position) {
                continue;
            }
            let default_scheme = if matches!(
                config.delivery_agent.as_ref(),
                Some(DeliveryAgentConfig::Gdrive { .. })
            ) {
                thot_delivery::LocatorScheme::ProviderName
            } else {
                thot_delivery::LocatorScheme::File
            };
            let raw_locator = match &selected.selector {
                DeliverySelector::Name(name) => name.clone(),
                DeliverySelector::ProviderId(provider_id) => format!("gdrive:{provider_id}"),
            };
            let locator = thot_delivery::resolve_locator(
                &raw_locator,
                if selected.info.mime_type.as_deref() == Some("inode/directory") {
                    thot_core::test_binding::InputKind::Directory
                } else {
                    thot_core::test_binding::InputKind::File
                },
                thot_delivery::SourceConfig {
                    default_scheme,
                    allow_gdrive: true,
                },
            )
            .map_err(|error| error.to_string())?;
            let acquired = if let Some(lease) = run_input_leases.get(&selected.selector) {
                lease.clone()
            } else {
                let lease = input_pool
                    .as_ref()
                    .ok_or("input pool unavailable for an assigned delivery")?
                    .acquire(&mut *delivery_agent, &locator, &selected.info)
                    .map_err(|error| format!("{id}: {error}"))?;
                run_input_leases.insert(selected.selector.clone(), lease.clone());
                lease
            };
            check_cancel_requested(&project, &control_job_id)?;
            let result = (|| {
                if acquired.info() != &selected.info {
                    return Err(format!(
                        "{id}: delivery {:?} changed after inventory",
                        selected.info.name
                    ));
                }
                let expected_digest = delivery_digests
                    .entry(selected.selector.clone())
                    .or_insert_with(|| acquired.sha256().to_owned());
                if *expected_digest != acquired.sha256() {
                    return Err(format!(
                        "{id}: shared delivery {:?} changed since its first acquisition",
                        selected.info.name
                    ));
                }
                let guest_paths = if runtime.virtiofs_enabled {
                    vec![share::guest_input_path(
                        &format!("slot-{position:04}"),
                        &selected.info.name,
                        fs::symlink_metadata(acquired.path())
                            .map_err(|error| error.to_string())?
                            .is_dir(),
                    )?]
                } else if position == 0 {
                    p.inputs
                        .iter()
                        .filter(|input| input.role == "student-deliverable")
                        .map(|input| input.copy_to.replace("{student_id}", &id))
                        .collect::<Vec<_>>()
                } else {
                    vec![format!("/work/.thot/deliveries/{}", position + 1)]
                };
                let compatibility_paths = if position == 0 {
                    p.inputs
                        .iter()
                        .filter(|input| input.role == "student-deliverable")
                        .map(|input| input.copy_to.replace("{student_id}", &id))
                        .collect::<Vec<_>>()
                } else {
                    vec![format!("/work/.thot/deliveries/{}", position + 1)]
                };
                delivery_budget.deadline =
                    Instant::now() + Duration::from_secs(runtime.transfer_timeout_seconds.into());
                for path in &guest_paths {
                    if !runtime.virtiofs_enabled {
                        stage_input(&mut stream, acquired.path(), path, &mut delivery_budget)?;
                    }
                }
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
                    provider_id: acquired.info().provider_id.clone(),
                    revision: acquired.info().revision.clone(),
                    name: acquired.info().name.clone(),
                    mime_type: acquired.info().mime_type.clone(),
                    source_checksum: acquired.info().source_checksum.clone(),
                    source_checksum_algorithm: acquired.info().source_checksum_algorithm.clone(),
                    size_bytes: acquired.info().size_bytes,
                    created_at: acquired.info().created_at.clone(),
                    modified_at: acquired.info().modified_at.clone(),
                    acquired_at: chrono::Utc::now().to_rfc3339(),
                    sha256: acquired.sha256().to_owned(),
                };
                Ok((provenance, guest_paths, compatibility_paths))
            })();
            let (provenance, guest_paths, compatibility_paths) = result?;
            delivery_paths[position].clone_from(&guest_paths[0]);
            legacy_delivery_paths[position]
                .clone_from(compatibility_paths.first().unwrap_or(&guest_paths[0]));
            let mut record = serde_json::to_value(provenance).map_err(|error| error.to_string())?;
            record["input_manifest"] = serde_json::json!({
                "version": acquired.manifest().version,
                "sha256": acquired.manifest().sha256,
                "size_bytes": acquired.manifest().size_bytes,
                "file_count": acquired.manifest().file_count
            });
            record["guest_paths"] = serde_json::json!(guest_paths);
            provenances.push(record);
            progress(format!(
                "{id}: verified staged delivery {:?} ({} bytes, sha256 {})",
                acquired.info().name,
                acquired.info().size_bytes,
                acquired.sha256()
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
            stage_input(
                &mut stream,
                &project_input(&project, &source)?,
                &input.copy_to.replace("{student_id}", &id),
                &mut staging_budget,
            )?;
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
        for (test, planned_delivery) in p.tests.iter().zip(test_deliveries) {
            check_cancel_requested(&project, &control_job_id)?;
            progress(format!("{id}: checking {}", test.id));
            let StudentTestPlan {
                positions: matching_positions,
                bound,
            } = match planned_delivery {
                Ok(plan) => plan,
                Err(reason) => {
                    progress(format!("{id}: {} needs review: {reason}", test.id));
                    infrastructure_pending = true;
                    test_results.push((test.id.clone(), false, binding_error_result(&reason)));
                    continue;
                }
            };
            if matching_positions.is_empty()
                && test_requires_delivery(test, test_modules.get(&test.id))
                && !uses_student_selector(test, test_modules.get(&test.id), &config.schema_version)
            {
                progress(format!("{id}: {} not delivered", test.id));
                test_results.push((test.id.clone(), false, not_delivered(test)));
                continue;
            }
            if !test.authoring_requirements.is_empty() {
                use thot_engine::sandbox_requirements::{LaunchDecision, decide_launch};
                let decision = decide_launch(
                    &test.authoring_requirements,
                    &observation_records(&test_results),
                );
                let (assessment, reason) = match decision {
                    LaunchDecision::Run => ("", String::new()),
                    LaunchDecision::Skip { test_id, reason } => {
                        ("skipped", format!("{test_id}: {reason}"))
                    }
                    LaunchDecision::Pending { test_id, cause } => {
                        ("pending", format!("{test_id}: {cause}"))
                    }
                };
                if !assessment.is_empty() {
                    test_results.push((
                        test.id.clone(),
                        false,
                        serde_json::json!({
                            "status":"skipped","assessment":assessment,"reason":reason
                        }),
                    ));
                    continue;
                }
            }
            let blocked = test.requires.iter().any(|dependency| {
                !test_results
                    .iter()
                    .any(|(id, ok, _)| id == dependency && *ok)
            });
            if blocked {
                let pending_dependency =
                    dependency_has_pending_result(&test.requires, &test_results);
                let (execution_status, assessment, reason) = if pending_dependency {
                    (
                        "skipped",
                        "pending",
                        "required test has infrastructure-pending evidence",
                    )
                } else {
                    ("skipped", "skipped", "required test did not pass")
                };
                let skipped = serde_json::json!({"status":execution_status,"assessment":assessment,"reason":reason});
                test_results.push((test.id.clone(), false, skipped));
                continue;
            }
            let module_launch = test_modules.get(&test.id).map(|module| ModuleLaunch {
                module_id: module.reference.module_id.clone(),
                version: module.reference.version.clone(),
                package_sha256: module.reference.package_sha256.clone(),
                package_path: module.guest_path.clone().into(),
                capabilities: module.reference.capabilities.clone(),
            });
            let argv_paths = if runtime.virtiofs_enabled {
                &legacy_delivery_paths
            } else {
                &delivery_paths
            };
            let mut argv = delivery_arguments(&test.argv, &matching_positions, argv_paths);
            let resolved = test_modules.get(&test.id);
            let mut parameter_projection =
                Vec::<thot_engine::test_binding::BoundParameterProjection>::new();
            if let Some(operation) = &test.builtin {
                let mut parameters = test.parameters.clone();
                if let Some(parameter) = resolved.and_then(|m| m.delivery_parameter.as_ref())
                    && !uses_explicit_delivery(test, resolved, &config.schema_version)
                {
                    let [position] = matching_positions.as_slice() else {
                        test_results.push((
                            test.id.clone(),
                            false,
                            serde_json::json!({
                                "status":"completed","assessment":"failed","exit_code":1,
                                "diagnostics":"built-in test requires exactly one matching delivery"
                            }),
                        ));
                        continue;
                    };
                    // Disk inspection uses the original image suffix to select its format.
                    let path = if runtime.virtiofs_enabled && !operation.starts_with("libguestfs/")
                    {
                        &legacy_delivery_paths[*position]
                    } else {
                        &delivery_paths[*position]
                    };
                    parameters.insert(parameter.clone(), path.clone().into());
                }
                if let Some(module) = resolved
                    && let Some(template) = &module.binding_template
                    && let Some(bound) = bound
                {
                    use thot_engine::test_binding::{BindingResolution, resolve_result_inputs};
                    let bound = match resolve_result_inputs(
                        template,
                        bound,
                        &observation_records(&test_results),
                    ) {
                        Ok(BindingResolution::Ready(bound)) => bound,
                        Ok(BindingResolution::Skip {
                            parameter,
                            source_test,
                        }) => {
                            test_results.push((test.id.clone(), false, serde_json::json!({
                                "status": "skipped", "assessment": "skipped",
                                "reason": format!("parameter `{parameter}`: source test `{source_test}` matched no values"),
                                "binding_parameter": parameter, "source_test": source_test,
                            })));
                            continue;
                        }
                        Err(error) => {
                            infrastructure_pending = true;
                            let mut result = binding_error_result(&error.to_string());
                            result["binding_parameter"] = error.parameter.into();
                            if let Some(source) = error.source_test {
                                result["source_test"] = source.into();
                            }
                            test_results.push((test.id.clone(), false, result));
                            continue;
                        }
                    };
                    parameter_projection =
                        thot_engine::test_binding::binding_projection(template, &bound);
                    parameters.retain(|name, _| !template.specs.contains_key(name));
                    for (name, value) in bound.parameters {
                        let spec = &template.specs[&name];
                        let value = if matches!(
                            spec.kind,
                            thot_core::test_binding::InputKind::File
                                | thot_core::test_binding::InputKind::Directory
                        ) && operation != "import/csv"
                        {
                            resolve_bound_file_value(
                                &value.value,
                                &selections,
                                &legacy_delivery_paths,
                            )?
                        } else {
                            value.value
                        };
                        parameters.insert(name, value);
                    }
                }
                if operation == "import/csv" {
                    let (_, name) = instructor_csv(&project, test)?;
                    let position = p
                        .tests
                        .iter()
                        .position(|candidate| candidate.id == test.id)
                        .expect("planned test");
                    parameters.insert(
                        "filepath".into(),
                        share::guest_input_path(
                            &format!("instructor-{position:04}"),
                            &name,
                            false,
                        )?
                        .into(),
                    );
                }
                argv = vec![
                    operation.clone(),
                    serde_json::to_string(&parameters).map_err(|e| e.to_string())?,
                ];
            }
            let task_id = uuid::Uuid::new_v4().to_string();
            if module_launch.as_ref().is_some_and(|module| {
                module
                    .capabilities
                    .iter()
                    .any(|cap| cap.id == thot_core::native_test::CAPABILITY && cap.version >= 1)
            }) {
                let [operation, parameters] = argv.as_slice() else {
                    return Err(format!(
                        "{}: native module requires operation and JSON parameters",
                        test.id
                    ));
                };
                let parameters: serde_json::Map<String, serde_json::Value> =
                    serde_json::from_str(parameters).map_err(|error| {
                        format!("{}: invalid native parameters: {error}", test.id)
                    })?;
                let prior_results = if let Some(parameter) =
                    resolved.and_then(|m| m.prior_results_parameter.as_ref())
                {
                    match select_native_prior_results(parameters.get(parameter), &test_results) {
                        Ok(results) => results,
                        Err(reason) => {
                            infrastructure_pending = true;
                            test_results.push((
                                test.id.clone(),
                                false,
                                binding_error_result(&format!("parameter `{parameter}`: {reason}")),
                            ));
                            continue;
                        }
                    }
                } else {
                    Vec::new()
                };
                let output_specs = resolved
                    .map(|module| module.output_specs.clone())
                    .unwrap_or_default();
                if !output_specs.is_empty() && protocol != ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION {
                    return Err(format!(
                        "test {} declares output artifacts but virtiofs protocol v4 is not enabled",
                        test.id
                    ));
                }
                let request = thot_core::native_test::TestRequest {
                    schema_version: if output_specs.is_empty() {
                        thot_core::native_test::VERSION
                    } else {
                        thot_core::native_test::OUTPUT_ABI_VERSION
                    },
                    key: thot_core::native_test::AttemptKey {
                        run_id: run_id.clone(),
                        unit_id: unit_id.clone(),
                        platform_id: p.id.clone(),
                        test_id: test.id.clone(),
                        repetition: 1,
                        attempt: 1,
                    },
                    operation: operation.clone(),
                    parameters,
                    prior_results,
                    output_dir: (!output_specs.is_empty())
                        .then(|| format!("/run/thot/outputs/attempts/{task_id}")),
                    output_specs,
                };
                request.validate().map_err(str::to_owned)?;
                argv = vec![serde_json::to_string(&request).map_err(|error| error.to_string())?];
            }
            let request = ExecuteTaskRequest {
                task_id,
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
                        check_cancel_requested(&project, &control_job_id)?;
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
            let (output_artifacts, output_error) = if let Some(module) = resolved
                && !module.output_specs.is_empty()
            {
                match (result.output_manifest.as_ref(), cleanup.exchange.as_ref()) {
                    (Some(manifest), Some(exchange)) => match share::collect_outputs(
                        exchange,
                        &request.task_id,
                        manifest,
                        &module.output_specs,
                        run_repository,
                    ) {
                        Ok(artifacts) => (
                            artifacts
                                .into_iter()
                                .zip(&manifest.files)
                                .map(|(artifact, file)| {
                                    serde_json::json!({
                                        "path": file.path,
                                        "role": file.role,
                                        "artifact": artifact
                                    })
                                })
                                .collect::<Vec<_>>(),
                            None,
                        ),
                        Err(error) => (Vec::new(), Some(error)),
                    },
                    _ => (
                        Vec::new(),
                        Some("agent omitted required output manifest or exchange".into()),
                    ),
                }
            } else {
                (Vec::new(), None)
            };
            if output_error.is_some() {
                infrastructure_pending = true;
            }
            let passed = thot_engine::sandbox::evaluate_sandbox_test(
                result.exit_code,
                result.timed_out,
                test.expect_exit_code,
                test.expected_stdout.as_deref(),
                &result.stdout,
            );
            infrastructure_pending |= matches!(
                result.status,
                ExecutionStatus::ResourceExceeded
                    | ExecutionStatus::PlatformError
                    | ExecutionStatus::Cancelled
                    | ExecutionStatus::Interrupted
                    | ExecutionStatus::Unsupported
            );
            let assessment = if output_error.is_some()
                || (infrastructure_pending
                    && result.status != ExecutionStatus::Completed
                    && result.status != ExecutionStatus::TimedOut)
            {
                "pending"
            } else if passed {
                "passed"
            } else {
                "failed"
            };
            progress(format!(
                "{id}: {} {assessment} (exit {:?}, {} ms)",
                test.id, result.exit_code, result.elapsed_ms
            ));
            if !passed {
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
            let effective_passed = passed && output_error.is_none();
            let mut v = serde_json::json!({"status":execution_status_name(result.status),"assessment":assessment,"exit_code":result.exit_code,"stdout":result.stdout,"stderr":result.stderr,"stdout_artifact":stdout_artifact,"stderr_artifact":stderr_artifact,"artifacts":output_artifacts,"output_error":output_error,"duration_ms":result.elapsed_ms,"truncated":result.truncated,"diagnostics":result.diagnostics,"module":test_modules.get(&test.id).map(|module|serde_json::json!({"module_id":module.reference.module_id,"version":module.reference.version,"package_sha256":module.reference.package_sha256}))});
            if !parameter_projection.is_empty() {
                v["instructor_evidence"] = serde_json::json!({
                    "parameter_projection": parameter_projection,
                    "input_provenance": projection_input_provenance(
                        &parameter_projection,
                        &selections,
                        &provenances,
                    )
                });
            }
            run_repository.append_event(
                "test.attempt_committed",
                serde_json::json!({
                    "task_id": request.task_id,
                    "run_id": run_id,
                    "student_unit_id": unit_id,
                    "test_id": test.id,
                    "assessment": assessment,
                    "artifacts": output_artifacts,
                    "output_manifest_sha256": result.output_manifest.as_ref().map(|manifest| &manifest.sha256)
                }),
            )?;
            if protocol == ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION {
                write_frame(
                    &mut stream,
                    &AgentRequest::Acknowledge(AcknowledgeRequest {
                        task_id: request.task_id.clone(),
                        run_id: run_id.clone(),
                        student_unit_id: unit_id.clone(),
                        output_manifest_sha256: result
                            .output_manifest
                            .as_ref()
                            .map(|manifest| manifest.sha256.clone()),
                    }),
                )
                .map_err(|error| error.to_string())?;
                match read_frame::<_, AgentResponse>(&mut stream)
                    .map_err(|error| error.to_string())?
                {
                    AgentResponse::AcknowledgeResult(answer)
                        if answer.task_id == request.task_id
                            && answer.exit_code == Some(0)
                            && answer.output_manifest_sha256
                                == result
                                    .output_manifest
                                    .as_ref()
                                    .map(|manifest| manifest.sha256.clone()) => {}
                    AgentResponse::ProtocolError(error) => return Err(error.error_message),
                    _ => return Err("guest did not acknowledge the committed test attempt".into()),
                }
            }
            test_results.push((test.id.clone(), effective_passed, v));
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
        if test_results
            .iter()
            .any(|(_, _, result)| result["assessment"] == "failed")
        {
            students_with_failed_tests += 1;
        }
        persist_student_result(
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
        )?;
        if !cleanup_clean {
            return Err(format!(
                "cleanup failed for `{id}`; run was left incomplete and no later delivery was started"
            ));
        }
        if let Some(pool) = &input_pool {
            for position in needed {
                let selector = &selections[position].selector;
                if let Some(remaining) = remaining_input_consumers.get_mut(selector) {
                    *remaining = remaining.saturating_sub(1);
                    if *remaining == 0
                        && let Some(lease) = run_input_leases.remove(selector)
                    {
                        pool.release(lease).map_err(|error| error.to_string())?;
                    }
                }
            }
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

fn resolve_bound_file_value(
    value: &serde_json::Value,
    selections: &[SelectedDelivery],
    guest_paths: &[String],
) -> Result<serde_json::Value, String> {
    if let Some(values) = value.as_array() {
        return values
            .iter()
            .map(|value| resolve_bound_file_value(value, selections, guest_paths))
            .collect::<Result<Vec<_>, _>>()
            .map(serde_json::Value::Array);
    }
    let locator = value
        .as_str()
        .or_else(|| value.get("locator").and_then(serde_json::Value::as_str))
        .ok_or("bound file input has no locator")?;
    let position = if let Some(provider_id) = locator.strip_prefix("gdrive:") {
        selections
            .iter()
            .position(|selected| selected.info.provider_id.as_deref() == Some(provider_id))
    } else {
        let name = locator.strip_prefix("file:").unwrap_or(locator);
        selections
            .iter()
            .position(|selected| selected.info.name == name)
    }
    .ok_or_else(|| {
        format!("bound file locator {locator:?} is not in this student's assignments")
    })?;
    let path = guest_paths
        .get(position)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| {
            format!("bound file locator {locator:?} was not materialized for this test")
        })?;
    Ok(serde_json::Value::String(path.clone()))
}

fn projection_input_provenance(
    projections: &[thot_engine::test_binding::BoundParameterProjection],
    selections: &[SelectedDelivery],
    provenances: &[serde_json::Value],
) -> Vec<serde_json::Value> {
    fn locators(value: &serde_json::Value, found: &mut Vec<String>) {
        if let Some(values) = value.as_array() {
            for value in values {
                locators(value, found);
            }
        } else if let Some(locator) = value
            .as_str()
            .or_else(|| value.get("locator").and_then(serde_json::Value::as_str))
        {
            found.push(locator.to_owned());
        }
    }

    let mut result = Vec::new();
    for projection in projections {
        let mut selected_locators = Vec::new();
        locators(&projection.value, &mut selected_locators);
        for locator in selected_locators {
            let position = if let Some(provider_id) = locator.strip_prefix("gdrive:") {
                selections
                    .iter()
                    .position(|selected| selected.info.provider_id.as_deref() == Some(provider_id))
            } else {
                let name = locator.strip_prefix("file:").unwrap_or(&locator);
                selections
                    .iter()
                    .position(|selected| selected.info.name == name)
            };
            let Some(selected) = position.and_then(|position| selections.get(position)) else {
                continue;
            };
            let provenance = provenances.iter().find(|provenance| {
                provenance["name"] == selected.info.name
                    && provenance["provider_id"].as_str() == selected.info.provider_id.as_deref()
            });
            let Some(provenance) = provenance else {
                continue;
            };
            result.push(serde_json::json!({
                "parameter": projection.parameter,
                "selector": locator,
                "provider_id": provenance["provider_id"],
                "revision": provenance["revision"],
                "sha256": provenance["sha256"],
                "size_bytes": provenance["size_bytes"]
            }));
        }
    }
    result
}

fn uses_student_selector(
    test: &SandboxTest,
    module: Option<&ResolvedTestModule>,
    schema: &str,
) -> bool {
    schema == "thot.dev/v4"
        && module.is_some_and(|module| {
            test.parameters.iter().any(|(name, value)| {
                module
                    .parameter_specs
                    .get(name)
                    .is_some_and(|spec| spec.kind != thot_core::test_binding::InputKind::Query)
                    && value.as_str().is_some_and(|value| {
                        value == "$.student"
                            || value.starts_with("$.student.")
                            || value.starts_with("$.student[")
                    })
            })
        })
}

fn uses_explicit_delivery(
    test: &SandboxTest,
    module: Option<&ResolvedTestModule>,
    schema: &str,
) -> bool {
    schema == "thot.dev/v4"
        && module
            .and_then(|m| m.delivery_parameter.as_ref())
            .is_some_and(|name| test.parameters.contains_key(name))
}

fn test_requires_delivery(test: &SandboxTest, module: Option<&ResolvedTestModule>) -> bool {
    if test.builtin.as_deref() == Some("import/csv") {
        return false;
    }
    test.deliverable_filter.is_some()
        || module.is_some_and(|module| {
            module.delivery_parameter.is_some()
                || module.parameter_specs.values().any(|spec| {
                    spec.required
                        && matches!(
                            spec.kind,
                            thot_core::test_binding::InputKind::File
                                | thot_core::test_binding::InputKind::Directory
                        )
                })
        })
}

#[derive(Debug)]
struct StudentTestPlan {
    positions: Vec<usize>,
    bound: Option<thot_core::test_binding::BoundTest>,
}

/// Resolve and stage the inputs that are available before running any test.
fn plan_student_test(
    test: &SandboxTest,
    module: Option<&ResolvedTestModule>,
    context: &thot_engine::student_context::StudentContext,
    selections: &[SelectedDelivery],
    matcher: Option<&regex::Regex>,
    use_shared_inputs: bool,
    schema_version: &str,
) -> Result<StudentTestPlan, String> {
    let bound = module
        .and_then(|module| module.binding_template.as_ref())
        .filter(|_| schema_version == "thot.dev/v4")
        .map(|template| {
            thot_engine::test_binding::bind_available_inputs(
                template,
                &context.properties,
                &context.origins,
            )
        })
        .transpose()
        .map_err(|error| error.to_string())?;
    let mut positions = std::collections::BTreeSet::new();
    let has_file_binding = test.builtin.as_deref() != Some("import/csv")
        && module.is_some_and(|module| {
            module.parameter_specs.iter().any(|(name, spec)| {
                (module.delivery_parameter.as_deref() != Some(name.as_str())
                    || uses_explicit_delivery(test, Some(module), schema_version))
                    && matches!(
                        spec.kind,
                        thot_core::test_binding::InputKind::File
                            | thot_core::test_binding::InputKind::Directory
                    )
            })
        });
    if !uses_explicit_delivery(test, module, schema_version)
        && (!use_shared_inputs
            || matcher.is_some()
            || module.is_some_and(|m| m.delivery_parameter.is_some()))
    {
        positions.extend(matching_deliveries(selections, |name| {
            matcher.is_none_or(|pattern| pattern.is_match(name))
        }));
    }
    if (use_shared_inputs || uses_explicit_delivery(test, module, schema_version))
        && schema_version == "thot.dev/v4"
        && has_file_binding
        && let (Some(module), Some(bound)) = (module, &bound)
    {
        for (name, value) in &bound.parameters {
            if !module.parameter_specs.get(name).is_some_and(|spec| {
                matches!(
                    spec.kind,
                    thot_core::test_binding::InputKind::File
                        | thot_core::test_binding::InputKind::Directory
                )
            }) {
                continue;
            }
            if !collect_resource_positions(&value.value, selections, &mut positions) {
                return Err(format!(
                    "student `{}`, test `{}`, parameter `{name}`: selected file is unavailable",
                    context.student_id, test.id
                ));
            }
        }
    }
    Ok(StudentTestPlan {
        positions: positions.into_iter().collect(),
        bound,
    })
}

fn binding_error_result(reason: &str) -> serde_json::Value {
    serde_json::json!({"status": "skipped", "assessment": "pending", "reason": reason,
        "stdout": "", "stderr": "", "exit_code": null})
}

fn collect_resource_positions(
    value: &serde_json::Value,
    selections: &[SelectedDelivery],
    positions: &mut std::collections::BTreeSet<usize>,
) -> bool {
    if let Some(values) = value.as_array() {
        return values
            .iter()
            .all(|value| collect_resource_positions(value, selections, positions));
    }
    let Some(locator) = value
        .as_str()
        .or_else(|| value.get("locator").and_then(serde_json::Value::as_str))
    else {
        return false;
    };
    let found = if let Some(provider_id) = locator.strip_prefix("gdrive:") {
        selections
            .iter()
            .position(|selected| selected.info.provider_id.as_deref() == Some(provider_id))
    } else {
        let name = locator.strip_prefix("file:").unwrap_or(locator);
        selections
            .iter()
            .position(|selected| selected.info.name == name)
    };
    if let Some(position) = found {
        positions.insert(position);
        true
    } else {
        false
    }
}

type TestResult = (String, bool, serde_json::Value);

fn observation_records(
    results: &[TestResult],
) -> Vec<thot_engine::sandbox_requirements::ObservationRecord> {
    results
        .iter()
        .map(|(id, _, result)| {
            let mut observation = result.clone();
            observation["pending"] = (result["assessment"] == "pending").into();
            thot_engine::sandbox_requirements::ObservationRecord {
                test_id: id.clone(),
                repetition: 1,
                execution_status: match result["status"].as_str() {
                    Some("completed") => Some(ExecutionStatus::Completed),
                    Some("timed_out") => Some(ExecutionStatus::TimedOut),
                    Some("resource_exceeded") => Some(ExecutionStatus::ResourceExceeded),
                    Some("platform_error") => Some(ExecutionStatus::PlatformError),
                    Some("cancelled") => Some(ExecutionStatus::Cancelled),
                    Some("interrupted") => Some(ExecutionStatus::Interrupted),
                    Some("unsupported") => Some(ExecutionStatus::Unsupported),
                    _ => None,
                },
                observation,
            }
        })
        .collect()
}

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
        "status": "skipped", "assessment": "not_delivered", "reason": reason,
        "stdout": "", "stderr": "", "exit_code": null
    })
}

fn persist_professor_facing_test_results(
    run_dir: &Path,
    student_dir: &Path,
    tests: &serde_json::Value,
) -> Result<(), String> {
    for test in tests.as_array().into_iter().flatten() {
        let Some(test_id) = test["test_id"].as_str() else {
            continue;
        };
        let test_dir = student_dir.join(thot_engine::test_result_store::safe_component(test_id));
        fs::create_dir_all(&test_dir).map_err(|error| error.to_string())?;
        let result = &test["result"];
        for (stream, filename) in [
            ("stdout_artifact", "stdout.txt"),
            ("stderr_artifact", "stderr.txt"),
        ] {
            if result[stream].is_object() {
                link_run_artifact(run_dir, &result[stream], &test_dir.join(filename))?;
            } else if let Some(text) = result[stream.trim_end_matches("_artifact")].as_str() {
                fs::write(test_dir.join(filename), text).map_err(|error| error.to_string())?;
            }
        }
        fs::write(
            test_dir.join("result.json"),
            serde_json::to_vec_pretty(result).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;

        for output in result["artifacts"].as_array().into_iter().flatten() {
            let Some(name) = output["path"]
                .as_str()
                .and_then(|path| Path::new(path).file_name())
            else {
                continue;
            };
            let Some(name) = name.to_str() else {
                continue;
            };
            let name = thot_engine::test_result_store::safe_component(name);
            let mut destination = test_dir.join(&name);
            if destination.exists() {
                let role = output["role"].as_str().unwrap_or("artifact");
                destination = test_dir.join(format!(
                    "{}-{name}",
                    thot_engine::test_result_store::safe_component(role)
                ));
            }
            link_run_artifact(run_dir, &output["artifact"], &destination)?;
        }
    }
    Ok(())
}

fn link_run_artifact(
    run_dir: &Path,
    reference: &serde_json::Value,
    destination: &Path,
) -> Result<(), String> {
    let relative = reference["relative_path"]
        .as_str()
        .ok_or("artifact reference has no relative_path")?;
    let relative = Path::new(relative);
    if relative.as_os_str().is_empty()
        || relative.is_absolute()
        || relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err("artifact reference path is not a safe relative path".into());
    }
    let source = run_dir.join(relative);
    let metadata = fs::symlink_metadata(&source).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("artifact reference does not identify a regular file".into());
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    match fs::hard_link(&source, destination) {
        Ok(()) => Ok(()),
        Err(_) => fs::copy(source, destination)
            .map(|_| ())
            .map_err(|error| error.to_string()),
    }
}

fn persist_student_result(
    run_repository: &mut thot_engine::sandbox_repository::ProjectRunRepository,
    p: &SandboxPlatform,
    result: StudentResult<'_>,
) -> Result<(), String> {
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
    let student_dir = run_repository
        .run_dir()
        .join(thot_engine::test_result_store::safe_component(id));
    fs::create_dir_all(&student_dir).map_err(|error| error.to_string())?;
    let result_path = student_dir.join("expedient.json");
    let records = observation_records(&test_results);
    let mut checks = std::collections::HashMap::new();
    let mut test_passed = test_results
        .iter()
        .map(|(test_id, passed, _)| (test_id.clone(), *passed))
        .collect::<std::collections::HashMap<_, _>>();
    let mut predicate_assessments = std::collections::HashMap::new();
    let mut check_states = std::collections::HashMap::new();
    let mut check_reports = serde_json::Map::new();
    for (name, check) in &p.evaluation.checks {
        use thot_engine::sandbox::SandboxTestAssessment;
        let key = format!("#check:{name}");
        let (assessment, diagnostic) =
            thot_engine::sandbox::evaluate_sandbox_check(check, &records, None);
        checks.insert(name.clone(), vec![key.clone()]);
        test_passed.insert(key.clone(), assessment == SandboxTestAssessment::Passed);
        predicate_assessments.insert(key, assessment);
        check_states.insert(name.clone(), assessment);
        check_reports.insert(name.clone(), serde_json::json!({
            "assessment": match assessment { SandboxTestAssessment::Passed => "passed", SandboxTestAssessment::Failed => "failed", SandboxTestAssessment::Pending => "pending", SandboxTestAssessment::NotDelivered => "not_delivered", SandboxTestAssessment::Skipped => "skipped" },
            "review": if check.review.as_deref() == Some("instructor") { "pending" } else { "not_required" },
            "evidence_tests": check.tests,
            "diagnostic": diagnostic
        }));
    }
    let (grade, grade_scale, earned, item_results, grade_pending) = if let Some(rubric) =
        &p.evaluation.rubric
    {
        let criteria = rubric
            .criteria
            .iter()
            .map(|criterion| (criterion.check.clone(), criterion.points))
            .collect::<Vec<_>>();
        let evaluated =
            thot_engine::sandbox::evaluate_sandbox_rubric(&checks, &test_passed, &criteria)?;
        let calculated_grade = evaluated
            .iter()
            .map(|criterion| criterion.earned_points)
            .sum::<u32>();
        let grade = (!thot_engine::sandbox::sandbox_rubric_has_pending_check(
            &rubric.criteria,
            &check_states,
        ))
        .then_some(calculated_grade);
        let earned = evaluated
            .iter()
            .map(|criterion| {
                let pending = check_states
                    .get(&criterion.check)
                    .is_some_and(|assessment| {
                        *assessment == thot_engine::sandbox::SandboxTestAssessment::Pending
                    });
                serde_json::json!({
                    "check": criterion.check,
                    "status": if pending { "pending" } else { "complete" },
                    "points": if pending { None } else { Some(criterion.earned_points) },
                    "maximum": criterion.maximum_points
                })
            })
            .collect::<Vec<_>>();
        (grade, rubric.scale, earned, Vec::new(), grade.is_none())
    } else {
        use thot_engine::sandbox::{SandboxItemStatus, SandboxTestAssessment};
        let mut assessments = test_results
            .iter()
            .map(|(test_id, _, result)| {
                let assessment = match result["assessment"].as_str().unwrap_or("pending") {
                    "passed" => SandboxTestAssessment::Passed,
                    "failed" => SandboxTestAssessment::Failed,
                    "skipped" => SandboxTestAssessment::Skipped,
                    "not_delivered" => SandboxTestAssessment::NotDelivered,
                    _ => SandboxTestAssessment::Pending,
                };
                (test_id.clone(), assessment)
            })
            .collect::<std::collections::HashMap<_, _>>();
        assessments.extend(predicate_assessments);
        let evaluated = thot_engine::sandbox::evaluate_sandbox_items(
            &checks,
            &assessments,
            &p.evaluation.items,
        )?;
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
        .map(|(test_id, _, result)| serde_json::json!({"test_id":test_id,"result":result}))
        .collect();
    let report = serde_json::json!({"schema_version":if p.evaluation.rubric.is_some(){"thot.result/v2"}else{"thot.result/v3"},"student_id":id,"run_id":run_id,"platform":p.kind,"provider":p.kind,"deliverable":primary_provenance,"deliverables":provenances,"tests":test_json,"checks":check_reports,"criteria":earned,"evaluation_items":item_results,"grade":grade,"scale":grade_scale,"assessment_status":if cleanup_clean && !grade_pending{"complete"}else{"pending"},"cleanup_status":cleanup_status,"infrastructure_pending":infrastructure_pending,"delivery_status":if has_assignments{"assigned"}else{"not_delivered"}});
    persist_professor_facing_test_results(
        run_repository.run_dir(),
        &student_dir,
        &report["tests"],
    )?;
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
    Ok(())
}

fn prepare_baseline(
    root: &Path,
    baseline_disk: &Path,
    p: &SandboxPlatform,
    guest_platform: &GuestPlatform,
    project_id: &str,
    preparation_scripts: &[ResolvedPreparationScript],
    run_repository: &mut thot_engine::sandbox_repository::ProjectRunRepository,
    virtiofs_enabled: bool,
) -> Result<(), String> {
    let image = guest_platform.image_cache_path(root, &p.lifecycle.template_image.release);
    progress(format!(
        "Verifying {} image and preparing the project VM",
        guest_platform.distribution
    ));
    ensure_image(
        &image,
        &p.lifecycle.template_image.image_url,
        &p.lifecycle.template_image.sha512,
    )?;
    let template_disk = root.join(format!("{}.qcow2", p.lifecycle.template_name));
    let base_manifest = if guest_platform.kind == ProviderKind::KvmAlpine {
        format!(
            "thot-template:v1:{}:{}:{}:{}",
            p.lifecycle.template_image.release,
            p.lifecycle.template_image.architecture,
            p.lifecycle.template_image.sha512,
            p.lifecycle.template_vm.disk_gib
        )
    } else {
        format!(
            "thot-template:v2:{}:{}:{}:{}:{}:{}",
            guest_platform.slug,
            p.lifecycle.template_image.distribution,
            p.lifecycle.template_image.release,
            p.lifecycle.template_image.architecture,
            p.lifecycle.template_image.sha512,
            p.lifecycle.template_vm.disk_gib
        )
    };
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
        "provider": guest_platform.kind,
        "distribution": p.lifecycle.template_image.distribution,
        "image_digest": p.lifecycle.template_image.sha512,
        "project_id": project_id,
        "platform_id": p.id,
        "platform_preparation_revision": guest_platform.preparation_revision,
        "required_kernel_arguments": guest_platform.kernel_arguments,
        "virtiofs_policy_revision": if virtiofs_enabled { 1 } else { 0 },
        "guest_agent_protocol": ALPINE_STUDENT_INPUTS_PROTOCOL_VERSION,
        "template": base_manifest,
        "vcpu": p.lifecycle.template_vm.vcpu,
        "memory_mib": p.lifecycle.template_vm.memory_mib,
        "packages": p.lifecycle.preparation.packages,
        "scripts": preparation_scripts.iter().map(|script| (&script.path, &script.sha256, script.timeout_seconds)).collect::<Vec<_>>(),
        "network": p.network.preparation
    }))
    .map_err(|error| error.to_string())?;
    let prep_key = format!("{:x}", Sha256::digest(preparation_identity));
    let manifest_prefix = if guest_platform.kind == ProviderKind::KvmAlpine {
        "thot-alpine-baseline:v1"
    } else {
        "thot-debian-baseline:v1"
    };
    let preparing_prefix = if guest_platform.kind == ProviderKind::KvmAlpine {
        "thot-alpine-preparing:v1"
    } else {
        "thot-debian-preparing:v1"
    };
    let desired_manifest = format!("{manifest_prefix}:{prep_key}");
    let mut baseline_ready = false;
    if baseline_disk.exists() {
        let current = fs::read_to_string(&baseline_manifest).map_err(|_| {
            format!(
                "refusing to adopt unowned baseline disk `{}`",
                baseline_disk.display()
            )
        })?;
        if current == desired_manifest || current == format!("{preparing_prefix}:{prep_key}") {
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
            if !current.starts_with(&format!("{manifest_prefix}:"))
                && !current.starts_with(&format!("{preparing_prefix}:"))
            {
                return Err(format!(
                    "baseline `{}` belongs to another provider or has an unrecognized manifest; choose a different project_clone.name",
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
            format!("{preparing_prefix}:{prep_key}").as_bytes(),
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
        let mut script_files = String::new();
        for (index, script) in preparation_scripts.iter().enumerate() {
            let guest_script = format!("/var/lib/thot-preparation/script-{index:03}.sh");
            script_files.push_str(&format!(
                "\n  - path: {guest_script}\n    permissions: '0700'\n    encoding: b64\n    content: {}",
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &script.bytes)
            ));
        }
        let preparation_script = guest_platform
            .render_preparation(&p.lifecycle.preparation.packages, preparation_scripts)?;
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
            &format!(
                "instance-id: thot-{}-baseline\nlocal-hostname: thot-{}-baseline\n",
                guest_platform.slug, guest_platform.slug
            ),
        )
        .map_err(|e| e.to_string())?;
        let seed = root.join("baseline-seed.iso");
        if guest_platform.kind == ProviderKind::KvmDebian {
            let network_config = cloud.join("network-config");
            fs::write(
                &network_config,
                "version: 2\nethernets:\n  thot-uplink:\n    match:\n      name: 'en*'\n    dhcp4: true\n    dhcp6: false\n    optional: true\n",
            )
            .map_err(|error| error.to_string())?;
            run(&[
                "cloud-localds",
                "-N",
                network_config.to_str().unwrap(),
                seed.to_str().unwrap(),
                cloud.join("user-data").to_str().unwrap(),
                cloud.join("meta-data").to_str().unwrap(),
            ])?;
        } else {
            run(&[
                "cloud-localds",
                seed.to_str().unwrap(),
                cloud.join("user-data").to_str().unwrap(),
                cloud.join("meta-data").to_str().unwrap(),
            ])?;
        }
        let seed_disk = format!("{},device=cdrom", seed.display());
        let network_device = if guest_platform.kind == ProviderKind::KvmDebian {
            "network=default,model=virtio"
        } else {
            "network=default"
        };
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
            network_device,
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
        guest_platform,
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
    let owned = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    run_owned(&owned)
}

fn run_owned(args: &[String]) -> Result<String, String> {
    if !(args.first().is_some_and(|arg| arg == "virsh")
        && args
            .get(1)
            .is_some_and(|arg| arg == "list" || arg == "domstate"))
    {
        progress(format!(
            "Host operation: {} {}",
            args[0],
            args.get(1).map(String::as_str).unwrap_or("")
        ));
    }
    let output = host_command(&args[0])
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

fn instructor_csv(project: &Path, test: &SandboxTest) -> Result<(PathBuf, String), String> {
    let path = test
        .parameters
        .get("filepath")
        .and_then(serde_json::Value::as_str)
        .ok_or("import/csv filepath must be an instructor-relative literal")?;
    let root = project_input(project, "extern")?;
    if root != project.join("extern") {
        return Err("instructor root must not be a symlink".into());
    }
    let file = project_input(&root, path)?;
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("invalid CSV filename")?
        .to_owned();
    Ok((file, name))
}

fn project_input(project: &std::path::Path, source: &str) -> Result<PathBuf, String> {
    let project_root = project
        .canonicalize()
        .map_err(|error| format!("cannot resolve project directory: {error}"))?;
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
    let canonical = project_root
        .join(relative)
        .canonicalize()
        .map_err(|e| format!("cannot resolve project input `{source}`: {e}"))?;
    if !canonical.starts_with(&project_root) {
        return Err(format!("project input escapes project directory: {source}"));
    }
    Ok(canonical)
}

fn resolve_preparation_scripts(
    project: &std::path::Path,
    platform: &SandboxPlatform,
) -> Result<Vec<ResolvedPreparationScript>, String> {
    let mut total_bytes = 0usize;
    let mut resolved = Vec::new();
    for script in &platform.lifecycle.preparation.scripts {
        let bytes = match script.path.as_str() {
            "builtin/alpine-libvirt.sh"
                if platform.provider_kind().ok() == Some(ProviderKind::KvmAlpine) =>
            {
                include_bytes!("../../../deploy/native/alpine-libvirt.sh").to_vec()
            }
            "builtin/debian-libvirt.sh"
                if platform.provider_kind().ok() == Some(ProviderKind::KvmDebian) =>
            {
                include_bytes!("../../../deploy/native/debian-libvirt.sh").to_vec()
            }
            path if path.starts_with("builtin/") => {
                return Err(format!(
                    "preparation script `{path}` does not match provider `{}`",
                    platform.kind
                ));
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

struct ResolvedTestModule {
    reference: TestModuleReference,
    manifest_bytes: Vec<u8>,
    package_bytes: Vec<u8>,
    delivery_parameter: Option<String>,
    prior_results_parameter: Option<String>,
    parameter_specs: std::collections::BTreeMap<String, thot_core::test_binding::ParameterSpec>,
    binding_template: Option<thot_engine::test_binding::TestTemplate>,
    output_specs: Vec<thot_core::native_test::OutputSpec>,
    guest_path: String,
}

fn persist_preparation_record(
    repository: &mut thot_engine::sandbox_repository::ProjectRunRepository,
    baseline_disk: &std::path::Path,
    guest_platform: &GuestPlatform,
    requested_packages: &[String],
    scripts: &[ResolvedPreparationScript],
) -> Result<(), String> {
    let package_inventory =
        read_prepared_guest_file(baseline_disk, "/var/lib/thot-preparation/packages.txt")?;
    let inventory_artifact =
        repository.put_artifact(&package_inventory, "text/plain; charset=utf-8", true)?;
    let package_stdout = repository.put_artifact(
        &read_prepared_guest_file(baseline_disk, guest_platform.package_stdout)?,
        "text/plain; charset=utf-8",
        true,
    )?;
    let package_stderr = repository.put_artifact(
        &read_prepared_guest_file(baseline_disk, guest_platform.package_stderr)?,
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
            "package_manager": guest_platform.package_manager,
            "requested_packages": requested_packages,
            "installed_package_inventory": inventory_artifact,
            "package_stdout": package_stdout,
            "package_stderr": package_stderr,
            "required_kernel_arguments": guest_platform.kernel_arguments,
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
    manifest: String,
    package: String,
    delivery_parameter: Option<String>,
    prior_results_parameter: Option<String>,
    #[serde(default)]
    parameter_specs: std::collections::BTreeMap<String, thot_core::test_binding::ParameterSpec>,
    #[serde(default)]
    output_specs: Vec<thot_core::native_test::OutputSpec>,
}

type InstalledCatalogue = std::collections::BTreeMap<String, InstalledOperation>;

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
    let operations = serde_json::from_slice(&bytes)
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
    if selectors
        .iter()
        .any(|selector| !results.iter().any(|(name, _, _)| name == selector))
    {
        return Err("native test selectors must refer to earlier tests on this platform".into());
    }
    Ok(selectors
        .iter()
        .flat_map(|selector| results.iter().filter(move |(name, _, _)| name == selector))
        .map(|(name, _, result)| {
            serde_json::json!({
                "test_id": name,
                "status": result["assessment"],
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
        resolve_test_modules(project, platform, &config.schema_version)?;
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
        let modules = resolve_test_modules(project, platform, &config.schema_version)?;
        let tests = platform.tests.iter().map(|test| {
            let module = modules.get(&test.id);
            let parameters = test.parameters.iter().map(|(key, value)| {
                let fallback = thot_core::test_binding::ParameterSpec {
                    kind: thot_core::test_binding::InputKind::Any,
                    cardinality: thot_core::test_binding::Cardinality::One,
                    required: false,
                    default: None,
                    max_bytes: None,
                };
                let parameter_spec = module.and_then(|m| m.parameter_specs.get(key)).unwrap_or(&fallback);
                let binding = thot_engine::test_binding::parse_binding(value, parameter_spec, &config.schema_version)?;
                let source = match binding {
                    thot_core::test_binding::Binding::Literal(value) => serde_json::json!({"kind":"literal","value":value}),
                    thot_core::test_binding::Binding::StudentQuery { expression } => serde_json::json!({"kind":"student_query","expression":expression}),
                    thot_core::test_binding::Binding::PriorResult(source) => serde_json::json!({"kind":"prior_result","from_result":source}),
                };
                Ok((key.clone(), serde_json::json!({"binding":source,"spec":module.and_then(|m| m.parameter_specs.get(key))})))
            }).collect::<Result<serde_json::Map<_, _>, String>>()?;
            Ok(serde_json::json!({
                "id":test.id,
                "operation":test.builtin,
                "requires": test.authoring_requirements,
                "parameters":parameters,
                "operation_parameter_specs":module.map(|m| &m.parameter_specs)
            }))
        }).collect::<Result<Vec<_>, String>>()?;
        platforms.push(serde_json::json!({"id":platform.id,"tests":tests}));
    }
    Ok(serde_json::json!({"schema_version":config.schema_version,"platforms":platforms}))
}

fn resolve_test_modules(
    project: &std::path::Path,
    platform: &SandboxPlatform,
    schema: &str,
) -> Result<std::collections::BTreeMap<String, ResolvedTestModule>, String> {
    let mut modules = std::collections::BTreeMap::new();
    let mut catalogue = None;
    for (position, test) in platform.tests.iter().enumerate() {
        if let Some(path) = test
            .builtin
            .as_deref()
            .and_then(|op| op.strip_prefix("extern/"))
        {
            let root = project_input(project, "extern")?;
            if root
                != project
                    .canonicalize()
                    .map_err(|e| e.to_string())?
                    .join("extern")
            {
                return Err("extern root must be a project directory".into());
            }
            let package_bytes = read_project_file_bounded(&root, path, 32 * 1024 * 1024)?;
            let target = if package_bytes.starts_with(b"#!/bin/sh\n") {
                "module.posix-shell"
            } else if package_bytes.starts_with(b"\x7fELF\x02\x01")
                && package_bytes.get(18..20) == Some(&[62, 0])
            {
                "module.linux-x86_64-elf"
            } else {
                return Err(format!("unsupported Alpine extern target for {path}"));
            };
            let spec = platform.extern_operations.get(path);
            let output_specs = spec.map(|s| s.output_specs.clone()).unwrap_or_default();
            let mut capabilities = vec![
                serde_json::json!({"id":target,"version":1}),
                serde_json::json!({"id":thot_core::native_test::CAPABILITY,"version":1}),
            ];
            if !output_specs.is_empty() {
                thot_core::native_test::validate_output_specs(&output_specs)?;
                capabilities
                    .push(serde_json::json!({"id":thot_core::native_test::CAPABILITY,"version":2}));
            }
            let digest = format!("{:x}", Sha256::digest(&package_bytes));
            let manifest_bytes = serde_json::to_vec(&serde_json::json!({
                "manifest_version":1,"module_id":format!("extern.{}", &digest[..32]),
                "version":"1.0.0","package_sha256":digest,"capabilities":capabilities
            }))
            .map_err(|e| e.to_string())?;
            let reference = parse_test_module_manifest(&manifest_bytes)
                .map_err(|e| e.to_string())?
                .reference()
                .map_err(|e| e.to_string())?;
            modules.insert(
                test.id.clone(),
                ResolvedTestModule {
                    reference,
                    manifest_bytes,
                    package_bytes,
                    delivery_parameter: None,
                    prior_results_parameter: None,
                    parameter_specs: spec.map(|s| s.parameter_specs.clone()).unwrap_or_default(),
                    binding_template: None,
                    output_specs,
                    guest_path: format!("/work/.thot/modules/{digest}/module"),
                },
            );
            continue;
        }
        if test.builtin.as_deref() == Some("import/csv") {
            instructor_csv(project, test)?;
        }
        let (
            root,
            manifest_path,
            package_path,
            native,
            delivery_parameter,
            prior_results_parameter,
            parameter_specs,
            output_specs,
        ) = if let Some(reference) = &test.builtin {
            let (root, entries) = match &catalogue {
                Some(loaded) => loaded,
                None => catalogue.insert(load_installed_catalogue()?),
            };
            let entry = entries
                .get(reference)
                .ok_or_else(|| format!("no installed Alpine module for {reference}"))?;
            if let Some(parameter) = &entry.prior_results_parameter {
                use thot_core::test_binding::Binding;
                let input = test.parameters.get(parameter);
                let binding = if schema == "thot.dev/v4" {
                    input
                        .zip(entry.parameter_specs.get(parameter))
                        .map(|(value, spec)| {
                            thot_engine::test_binding::parse_binding(value, spec, schema)
                        })
                        .transpose()
                        .map_err(|error| {
                            format!("test {} parameter {parameter}: {error}", test.id)
                        })?
                } else {
                    None
                };
                let literal = match &binding {
                    Some(Binding::Literal(value)) => Some(value),
                    Some(Binding::PriorResult(_) | Binding::StudentQuery { .. }) => None,
                    None => input,
                };
                if literal.is_some() || binding.is_none() {
                    let selections = native_result_selectors(literal)
                        .map_err(|error| format!("test {}: {error}", test.id))?;
                    if selections.iter().any(|name| {
                        !platform.tests[..position]
                            .iter()
                            .any(|earlier| earlier.id == *name)
                    }) {
                        return Err(format!("test {} must select only earlier tests", test.id));
                    }
                }
            }
            (
                root.as_path(),
                entry.manifest.as_str(),
                entry.package.as_str(),
                true,
                catalogue_delivery_parameter(entry, test, schema),
                entry.prior_results_parameter.clone(),
                entry.parameter_specs.clone(),
                entry.output_specs.clone(),
            )
        } else if let Some(configured) = &test.module {
            (
                project,
                configured.manifest.as_str(),
                configured.package.as_str(),
                configured.runtime == "linux-x86_64-elf-v1",
                None,
                None,
                std::collections::BTreeMap::new(),
                Vec::new(),
            )
        } else {
            continue;
        };
        let manifest_bytes = read_project_file_bounded(root, manifest_path, 1024 * 1024)?;
        let manifest = parse_test_module_manifest(&manifest_bytes)
            .map_err(|error| format!("test `{}` module manifest is invalid: {error}", test.id))?;
        if !manifest.assets.is_empty() {
            return Err(format!("test `{}` module assets are unsupported", test.id));
        }
        let package_bytes = read_project_file_bounded(root, package_path, 32 * 1024 * 1024)?;
        let declares_native = manifest
            .capabilities
            .iter()
            .any(|c| c.id == "module.linux-x86_64-elf" && c.version == 1);
        let json_abi = manifest
            .capabilities
            .iter()
            .any(|cap| cap.id == thot_core::native_test::CAPABILITY && cap.version >= 1);
        if (test.builtin.is_some() && !json_abi)
            || (json_abi
                && (!native
                    || (test.builtin.is_none()
                        && !matches!(test.argv.as_slice(), [operation, parameters]
                    if !operation.is_empty() && serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(parameters).is_ok()))))
        {
            return Err(format!(
                "test `{}` requires a native ELF module with a JSON request",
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
        if !output_specs.is_empty()
            && !reference.capabilities.iter().any(|capability| {
                capability.id == thot_core::native_test::CAPABILITY
                    && capability.version == thot_core::native_test::OUTPUT_ABI_VERSION as u16
            })
        {
            return Err(format!(
                "test {} declares output files but its module manifest lacks native JSON ABI v2",
                test.id
            ));
        }
        let guest_path = format!(
            "/work/.thot/modules/{}/{}",
            reference.package_sha256,
            if native { "module" } else { "entrypoint.sh" }
        );
        let module = ResolvedTestModule {
            reference,
            manifest_bytes,
            package_bytes,
            delivery_parameter,
            prior_results_parameter,
            parameter_specs,
            binding_template: None,
            output_specs,
            guest_path,
        };
        if modules.insert(test.id.clone(), module).is_some() {
            return Err(format!(
                "test `{}` has duplicate module configuration",
                test.id
            ));
        }
    }
    compile_module_bindings(&platform.tests, schema, &mut modules)?;
    Ok(modules)
}

// A catalogue can advertise one legacy automatic delivery parameter. A
// separately declared file selector supplies the input when that parameter is absent.
fn catalogue_delivery_parameter(
    entry: &InstalledOperation,
    test: &SandboxTest,
    schema: &str,
) -> Option<String> {
    use thot_core::test_binding::InputKind;
    let primary = entry.delivery_parameter.as_ref()?;
    if test.parameters.contains_key(primary) {
        return (schema == "thot.dev/v4").then(|| primary.clone());
    }
    if entry
        .parameter_specs
        .get(primary)
        .is_none_or(|spec| spec.required)
    {
        return Some(primary.clone());
    }
    let alternate = test.parameters.keys().any(|name| {
        entry
            .parameter_specs
            .get(name)
            .is_some_and(|spec| matches!(spec.kind, InputKind::File | InputKind::Directory))
    });
    (!alternate).then(|| primary.clone())
}

fn compile_module_bindings(
    tests: &[SandboxTest],
    schema: &str,
    modules: &mut std::collections::BTreeMap<String, ResolvedTestModule>,
) -> Result<(), String> {
    let contracts: std::collections::BTreeMap<_, _> = tests
        .iter()
        .filter_map(|test| {
            let operation = test.builtin.as_ref()?;
            let module = modules.get(&test.id)?;
            if operation.starts_with("extern/") && module.parameter_specs.is_empty() {
                return None;
            }
            let mut specs = module.parameter_specs.clone();
            if let Some(parameter) = &module.delivery_parameter
                && !test.parameters.contains_key(parameter)
            {
                specs.remove(parameter);
            }
            Some((test.id.as_str(), specs))
        })
        .collect();
    let templates = thot_engine::test_binding::compile_platform_tests(tests, schema, |test, _| {
        Ok(contracts.get(test.id.as_str()))
    })?;
    if schema == "thot.dev/v4" {
        for template in templates {
            let module = modules.get_mut(&template.id).expect("compiled module");
            module.binding_template = Some(template);
        }
    }
    Ok(())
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
    let (protocol, value) = locator.split_once(':').unwrap_or(("file", locator));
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

fn matching_deliveries(
    selections: &[SelectedDelivery],
    matches: impl Fn(&str) -> bool,
) -> Vec<usize> {
    selections
        .iter()
        .enumerate()
        .filter_map(|(position, selection)| matches(&selection.info.name).then_some(position))
        .collect()
}

fn delivery_arguments(argv: &[String], positions: &[usize], paths: &[String]) -> Vec<String> {
    let mut arguments = Vec::new();
    for arg in argv {
        if arg == "{deliverables}" {
            arguments.extend(positions.iter().map(|&position| paths[position].clone()));
        } else {
            arguments.push(arg.clone());
        }
    }
    arguments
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
    let mut paths = Vec::new();
    for entry in fs::read_dir(result_dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let metadata = entry.file_type().map_err(|error| error.to_string())?;
        if metadata.is_symlink() || !metadata.is_dir() {
            continue;
        }
        let report = entry.path().join("expedient.json");
        if fs::symlink_metadata(&report)
            .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
        {
            paths.push(
                report
                    .strip_prefix(result_dir)
                    .map_err(|error| error.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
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

#[cfg(test)]
struct TemporaryDirectory(PathBuf);

#[cfg(test)]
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

#[cfg(test)]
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
    exchange: Option<share::UnitExchange>,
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
        if let Some(exchange) = self.exchange.take() {
            let domains = match run(&["virsh", "list", "--all", "--name"]) {
                Ok(output) => output
                    .lines()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect::<std::collections::HashSet<_>>(),
                Err(error) => {
                    eprintln!("cleanup warning: cannot verify virtiofs domain ownership: {error}");
                    return;
                }
            };
            if let Err(error) = share::close_exchange(exchange, &domains) {
                eprintln!("cleanup warning: virtiofs exchange retained: {error}");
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
    use std::collections::BTreeMap;
    let mut blobs = BTreeMap::new();
    let mut operations = Vec::new();
    for test in &platform.tests {
        let Some(module) = modules.get(&test.id) else {
            continue;
        };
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
        let digest = &module.reference.package_sha256;
        blobs.insert(digest.clone(), module);
        operations.push(OfferedOperation {
            test_id: test.id.clone(),
            operation: operation.clone(),
            module_id: module.reference.module_id.clone(),
            version: module.reference.version.clone(),
            manifest_sha256: format!("{:x}", Sha256::digest(&module.manifest_bytes)),
            executable_sha256: digest.clone(),
            length: module.package_bytes.len() as u64,
            capabilities: module.reference.capabilities.clone(),
            output_specs: module.output_specs.clone(),
        });
    }
    let offer = ModuleOffer {
        run_id: run_id.into(),
        unit_id: unit_id.into(),
        target: ALPINE_NATIVE_TARGET.into(),
        process_abi: thot_core::native_test::PROCESS_ABI,
        operations,
    };
    if offer.operations.is_empty() {
        return Ok(Default::default());
    }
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

fn dependency_has_pending_result(
    dependencies: &[String],
    results: &[(String, bool, serde_json::Value)],
) -> bool {
    dependencies.iter().any(|dependency| {
        results
            .iter()
            .any(|(id, _, result)| id == dependency && result["assessment"] == "pending")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn debian_guest_account_gets_only_the_groups_needed_for_libvirt_and_kvm() {
        assert_eq!(
            student_supplementary_groups(ProviderKind::KvmDebian),
            "libvirt, kvm"
        );
        assert_eq!(
            student_supplementary_groups(ProviderKind::KvmAlpine),
            "thot-student"
        );
    }

    #[test]
    fn native_ova_example_resolves_shipped_preparation() {
        let project =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-debian");
        let (config, _) = settings::load(&project).unwrap();
        let scripts = resolve_preparation_scripts(&project, &config.sandbox_platforms[0]).unwrap();
        assert_eq!(scripts.len(), 2);
        assert_eq!(scripts[0].path, "builtin/debian-libvirt.sh");
        assert!(scripts[0].bytes.starts_with(b"#!/bin/sh\n"));
        assert_eq!(
            scripts[1].path,
            "extern/preparation/prepare-disk-inspection.sh"
        );
        assert!(scripts[1].bytes.starts_with(b"#!/bin/sh\n"));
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
    fn ova_and_pdf_tests_receive_only_their_matching_paths() {
        let project =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-debian");
        let (project, _) = settings::load(&project).unwrap();
        let students = serde_yaml::from_str("students: [{student_id: student1}]").unwrap();
        let assignments = serde_yaml::from_str(
            "assignments: [{student_id: student1, deliverables: [{deliverable_id: pdf}, {deliverable_id: ova}]}]",
        ).unwrap();
        let inventory =
            [("pdf", "Student Report.pdf"), ("ova", "Student VM.OVA")].map(|(id, name)| {
                serde_json::from_value(serde_json::json!({
                    "provider_id": id, "name": name, "size_bytes": 42
                }))
                .unwrap()
            });
        let roster = validate_assignments(&students, &assignments, "test", &inventory).unwrap();
        let selections = &roster[0].selections;
        let import = project.sandbox_platforms[0]
            .tests
            .iter()
            .find(|test| test.builtin.as_deref() == Some("libvirt/import_ova"))
            .expect("OVA example must declare an import test");
        let paths = [
            "/work/submission.ova".into(),
            "/work/.thot/deliveries/2".into(),
        ];
        let mut ova_test = import.clone();
        ova_test.deliverable_filter = Some(r"(?i).*\.ova".into());
        let ova = ova_test.delivery_matcher().unwrap().unwrap();
        assert_eq!(import.builtin.as_deref(), Some("libvirt/import_ova"));
        assert_eq!(
            matching_deliveries(selections, |name| ova.is_match(name)),
            vec![1]
        );
        let mut pdf_test = import.clone();
        pdf_test.deliverable_filter = Some(r"(?i).*\.pdf".into());
        let pdf = pdf_test.delivery_matcher().unwrap().unwrap();
        assert_eq!(
            matching_deliveries(selections, |name| pdf.is_match(name)),
            vec![0]
        );
        assert_eq!(
            delivery_arguments(&["review".into(), "{deliverables}".into()], &[0], &paths),
            ["review", "/work/submission.ova"]
        );
        assert!(matching_deliveries(selections, |name| name.ends_with(".txt")).is_empty());
        pdf_test.deliverable_filter = Some("[".into());
        assert!(pdf_test.delivery_matcher().is_err());
    }

    #[test]
    fn explicit_ova_selector_selects_assigned_drive_file_and_allows_missing_value() {
        let project =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-debian");
        let (project, _) = settings::load(&project).unwrap();
        let test = project.sandbox_platforms[0]
            .tests
            .iter()
            .find(|test| test.id == "import")
            .expect("OVA example must declare an import test");
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../../packaging/native-tests/libvirt.json"))
                .unwrap();
        let specs =
            serde_json::from_value(manifest["parameter_specs"]["libvirt/import_ova"].clone())
                .unwrap();
        let mut module = ResolvedTestModule {
            reference: TestModuleReference {
                module_id: "test".into(),
                version: "1".into(),
                package_sha256: "0".repeat(64),
                manifest_version: 1,
                capabilities: vec![],
            },
            manifest_bytes: vec![],
            package_bytes: vec![],
            delivery_parameter: Some("ova".into()),
            prior_results_parameter: None,
            parameter_specs: specs,
            binding_template: None,
            output_specs: vec![],
            guest_path: String::new(),
        };
        let compile = |test: &SandboxTest, specs: &std::collections::BTreeMap<_, _>| {
            thot_engine::test_binding::compile_platform_tests(
                std::slice::from_ref(test),
                "thot.dev/v4",
                |_, _| Ok(Some(specs)),
            )
            .unwrap()
            .pop()
        };
        module.binding_template = compile(test, &module.parameter_specs);
        let students =
            serde_yaml::from_str("students: [{student_id: s1}, {student_id: s2}]").unwrap();
        let assignments = serde_yaml::from_str("assignments: [{student_id: s1, resources: {ova: {name: vm.ova, locator: 'gdrive:ova-id'}, pdf: {name: doc.pdf, locator: 'gdrive:pdf-id'}}}]").unwrap();
        let inventory = [("ova-id", "vm.ova"), ("pdf-id", "doc.pdf")].map(|(id, name)| {
            serde_json::from_value(
                serde_json::json!({"provider_id": id, "name": name, "size_bytes": 42}),
            )
            .unwrap()
        });
        let roster = validate_assignments(&students, &assignments, "gdrive", &inventory).unwrap();
        for shared in [false, true] {
            let first = plan_student_test(
                test,
                Some(&module),
                &roster[0].context,
                &roster[0].selections,
                None,
                shared,
                "thot.dev/v4",
            )
            .unwrap();
            assert_eq!(first.positions.len(), 1);
            assert_eq!(roster[0].selections[first.positions[0]].info.name, "vm.ova");
            let missing = plan_student_test(
                test,
                Some(&module),
                &roster[1].context,
                &roster[1].selections,
                None,
                shared,
                "thot.dev/v4",
            )
            .unwrap();
            assert!(missing.positions.is_empty());
            assert!(uses_explicit_delivery(test, Some(&module), "thot.dev/v4"));
        }
        // A student with two assigned OVAs needs review; their other test and
        // the next student's test can still be planned independently.
        let mut ambiguous = roster[0].context.clone();
        ambiguous.properties.insert(
            "ova".into(),
            serde_json::json!([
                {"name":"vm.ova", "locator":"gdrive:ova-id"},
                {"name":"other.ova", "locator":"gdrive:other-id"}
            ]),
        );
        let reason = plan_student_test(
            test,
            Some(&module),
            &ambiguous,
            &roster[0].selections,
            None,
            true,
            "thot.dev/v4",
        )
        .unwrap_err();
        assert!(reason.contains("found a list of 2"), "{reason}");
        let result = binding_error_result(&reason);
        assert_eq!(result["assessment"], "pending");
        assert!(result["exit_code"].is_null());
        let mut independent = test.clone();
        independent
            .parameters
            .insert("ova".into(), "$.student.missing".into());
        module.binding_template = compile(&independent, &module.parameter_specs);
        assert!(
            plan_student_test(
                &independent,
                Some(&module),
                &ambiguous,
                &roster[0].selections,
                None,
                true,
                "thot.dev/v4"
            )
            .unwrap()
            .positions
            .is_empty()
        );
        module.binding_template = compile(test, &module.parameter_specs);
        assert_eq!(
            plan_student_test(
                test,
                Some(&module),
                &roster[0].context,
                &roster[0].selections,
                None,
                true,
                "thot.dev/v4"
            )
            .unwrap()
            .positions
            .len(),
            1
        );
        let records = observation_records(&[(test.id.clone(), false, result)]);
        assert!(matches!(
            thot_engine::sandbox_requirements::decide_launch(
                &[thot_core::sandbox_project::Requirement::Test(
                    test.id.clone()
                )],
                &records
            ),
            thot_engine::sandbox_requirements::LaunchDecision::Pending { .. }
        ));
    }

    #[test]
    fn inventory_selectors_supply_targeted_parameters_and_stage_only_the_ova() {
        use thot_engine::test_binding::{BindingResolution, compile_tests, resolve_result_inputs};

        let catalogue: serde_json::Value =
            serde_json::from_str(include_str!("../../../packaging/native-tests/disk.json"))
                .unwrap();
        let specs = serde_json::from_value(catalogue["parameter_specs"].clone()).unwrap();
        let project_path = TemporaryDirectory::create().unwrap();
        let plan = include_str!("../../../docs/planning/20261206_complete_multiboot_usecase.md");
        let start = plan.find("      - id: inventory\n").unwrap();
        let end = start + plan[start..].find("      - id: import\n").unwrap();
        let project = format!(
            r#"
schema_version: thot.dev/v4
project_id: targeted-binding-fixture
name: Targeted binding fixture
sandbox_platforms:
  - id: alpine
    tests:
{}
    evaluation:
      inventory_check: {{tests: [inventory]}}
      rubric:
        calculation: weighted_sum
        scale: 10
        criteria: [{{check: inventory_check, points: 10}}]
"#,
            &plan[start..end]
        );
        fs::write(project_path.0.join("configuration.thot.yaml"), project).unwrap();
        let (project, _) = settings::load(&project_path.0).unwrap();
        let tests = &project.sandbox_platforms[0].tests;
        let templates = compile_tests(tests, &project.schema_version, &specs).unwrap();
        let students = serde_yaml::from_str("students: [{student_id: synthetic}]").unwrap();
        let assignments = serde_yaml::from_str(
            "assignments: [{student_id: synthetic, resources: {ova: {name: sample.ova}, pdf: {name: notes.pdf}}}]",
        ).unwrap();
        let inventory = ["sample.ova", "notes.pdf"].map(|name| {
            serde_json::from_value(serde_json::json!({"name": name, "size_bytes": 100})).unwrap()
        });
        let roster = validate_assignments(&students, &assignments, "binding", &inventory).unwrap();
        let roster = &roster[0];
        let stdout = std::env::var_os("THOT_TEST_TARGETED_INVENTORY")
            .map(|path| fs::read_to_string(path).unwrap())
            .unwrap_or_else(|| {
                r#"partitions:
- {disk_id: disk1, partition_number: 1, os_hint: arch}
- {disk_id: disk1, partition_number: 2, os_hint: windows, role_hint: installed_system}
- {disk_id: disk1, partition_number: 3, filesystem_type: ntfs}
- {disk_id: disk1, partition_number: 4, os_hint: windows, role_hint: recovery}
- {disk_id: disk1, partition_number: 5, os_hint: alpine}
"#
                .into()
            });
        let prior = observation_records(&[(
            "inventory".into(),
            true,
            serde_json::json!({
                "status":"completed", "stdout":stdout, "exit_code":0
            }),
        )]);
        for (index, number) in [(1, 1), (2, 2), (3, 5)] {
            let test = &tests[index];
            let operation = test.builtin.as_ref().unwrap();
            let entry = InstalledOperation {
                manifest: String::new(),
                package: String::new(),
                delivery_parameter: Some("disk_path".into()),
                prior_results_parameter: None,
                parameter_specs: specs[operation].clone(),
                output_specs: Vec::new(),
            };
            let mut standalone = test.clone();
            standalone.parameters.remove("ova");
            assert_eq!(
                catalogue_delivery_parameter(&entry, &standalone, "thot.dev/v4").as_deref(),
                Some("disk_path")
            );
            let module = ResolvedTestModule {
                reference: TestModuleReference {
                    module_id: "test".into(),
                    version: "1".into(),
                    package_sha256: "0".repeat(64),
                    manifest_version: 1,
                    capabilities: vec![],
                },
                manifest_bytes: Vec::new(),
                package_bytes: Vec::new(),
                delivery_parameter: catalogue_delivery_parameter(&entry, test, "thot.dev/v4"),
                prior_results_parameter: None,
                binding_template: Some(templates[index].clone()),
                parameter_specs: entry.parameter_specs,
                output_specs: Vec::new(),
                guest_path: String::new(),
            };
            assert!(module.delivery_parameter.is_none());
            let plan = plan_student_test(
                test,
                Some(&module),
                &roster.context,
                &roster.selections,
                None,
                true,
                "thot.dev/v4",
            )
            .unwrap();
            assert_eq!(plan.positions.len(), 1);
            assert_eq!(roster.selections[plan.positions[0]].info.name, "sample.ova");
            let bound = plan.bound.unwrap();
            assert_eq!(bound.parameters.len(), 1);
            assert!(bound.parameters.contains_key("ova"));
            let BindingResolution::Ready(bound) =
                resolve_result_inputs(&templates[index], bound, &prior).unwrap()
            else {
                panic!("expected an inventory match for {}", test.id);
            };
            assert_eq!(bound.parameters["disk_id"].value, "disk1");
            assert_eq!(bound.parameters["partition_number"].value, number);
            assert!(!bound.parameters.contains_key("disk_path"));
        }
    }

    #[test]
    fn deferred_extern_plan_preserves_independent_test_and_cleanup_eligibility() {
        use thot_engine::test_binding::resolve_result_inputs;

        let scratch = TemporaryDirectory::create().unwrap();
        let extern_dir = scratch.0.join("extern");
        fs::create_dir(&extern_dir).unwrap();
        for name in ["probe.sh", "consume.sh", "cleanup.sh"] {
            fs::write(extern_dir.join(name), "#!/bin/sh\nexit 0\n").unwrap();
        }
        fs::write(
            scratch.0.join("configuration.thot.yaml"),
            r#"
schema_version: thot.dev/v4
project_id: deferred-test-fixture
name: Deferred test fixture
sandbox_platforms:
  - id: alpine
    extern:
      consume.sh:
        parameter_specs:
          value: {kind: integer, required: true}
    tests:
      - {id: probe, test: extern/probe.sh}
      - id: consumer
        test: extern/consume.sh
        parameters:
          value: {from_result: {test: probe, field: "$.stdout", jsonpath: "$.absent"}}
      - {id: independent, test: extern/probe.sh}
      - {id: cleanup, test: extern/cleanup.sh, requires: [independent]}
    evaluation:
      cleanup_check: {tests: [cleanup]}
      rubric:
        calculation: weighted_sum
        scale: 10
        criteria: [{check: cleanup_check, points: 10}]
"#,
        )
        .unwrap();
        let (project, _) = settings::load(&scratch.0).unwrap();
        let platform = &project.sandbox_platforms[0];
        let modules = resolve_test_modules(&scratch.0, platform, &project.schema_version).unwrap();
        let plan = effective_test_plan(&scratch.0, &project).unwrap();
        assert_eq!(
            plan["platforms"][0]["tests"][1]["parameters"]["value"]["binding"]["kind"],
            "prior_result"
        );
        let student = thot_engine::student_context::StudentContext {
            student_id: "synthetic".into(),
            properties: Default::default(),
            origins: Default::default(),
        };
        let consumer = &platform.tests[1];
        let module = &modules[&consumer.id];
        let inputs = plan_student_test(
            consumer,
            Some(module),
            &student,
            &[],
            None,
            true,
            &project.schema_version,
        )
        .unwrap();
        assert!(inputs.positions.is_empty());
        let mut results = vec![(
            "probe".into(),
            true,
            serde_json::json!({"status":"completed","stdout":"{}","exit_code":0}),
        )];
        let error = resolve_result_inputs(
            module.binding_template.as_ref().unwrap(),
            inputs.bound.unwrap(),
            &observation_records(&results),
        )
        .unwrap_err();
        assert_eq!(error.source_test.as_deref(), Some("probe"));
        results.push((
            consumer.id.clone(),
            false,
            binding_error_result(&error.to_string()),
        ));
        for test in &platform.tests[2..] {
            let inputs = plan_student_test(
                test,
                modules.get(&test.id),
                &student,
                &[],
                None,
                true,
                &project.schema_version,
            )
            .unwrap();
            assert!(inputs.positions.is_empty());
            assert!(matches!(
                thot_engine::sandbox_requirements::decide_launch(
                    &test.authoring_requirements,
                    &observation_records(&results)
                ),
                thot_engine::sandbox_requirements::LaunchDecision::Run
            ));
            results.push((
                test.id.clone(),
                true,
                serde_json::json!({"status":"completed","exit_code":0}),
            ));
        }
    }

    #[test]
    fn all_unassigned_run_persists_zero_grades_without_a_guest_agent() {
        let template =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/ova-screening-kvm-debian");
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
        // Keep this no-delivery test independent of the example's runnable boot
        // captures and result bindings.
        let configuration = scratch.0.join("configuration.thot.yaml");
        let mut contents: serde_yaml::Value =
            serde_yaml::from_slice(&fs::read(&configuration).unwrap()).unwrap();
        contents["sandbox_platforms"][0]["tests"] = serde_yaml::from_str(
            "- id: import\n  test: libvirt/import_ova\n  parameters: {name: student-multiboot}\n  timeout_seconds: 3600\n",
        )
        .unwrap();
        contents["sandbox_platforms"][0]["evaluation"] = serde_yaml::from_str(
            "import_check:\n  tests: [import]\nrubric:\n  calculation: weighted_sum\n  scale: 10\n  criteria:\n    - {check: import_check, points: 10}\n",
        )
        .unwrap();
        contents
            .as_mapping_mut()
            .unwrap()
            .remove(serde_yaml::Value::String("delivery_agent".into()));
        contents["delivery_folder"] = serde_yaml::Value::String("deliveries".into());
        fs::write(configuration, serde_yaml::to_string(&contents).unwrap()).unwrap();
        fs::write(scratch.0.join("assignments.yaml"), "assignments: []").unwrap();
        fs::write(
            scratch.0.join("students.yaml"),
            "students: [{student_id: first}, {student_id: second}]",
        )
        .unwrap();

        let id = uuid::Uuid::new_v4();
        run_with_id(&scratch.0, &scratch.0.join("absent-agent"), id, None).unwrap();
        let run_dir = fs::read_dir(scratch.0.join("results"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("run_"))
            })
            .unwrap();
        for student in ["first", "second"] {
            let report: serde_json::Value = serde_json::from_slice(
                &fs::read(run_dir.join(student).join("expedient.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(report["grade"], 0);
            assert_eq!(report["scale"], 10);
            assert_eq!(report["assessment_status"], "complete");
            assert_eq!(report["cleanup_status"], "not_required");
            assert_eq!(report["delivery_status"], "not_delivered");
            let tests = report["tests"].as_array().unwrap();
            assert_eq!(tests.len(), 1);
            for test in tests {
                assert_eq!(test["result"]["status"], "skipped");
                assert_eq!(test["result"]["assessment"], "not_delivered");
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
        for (entry, expected) in roster.iter().zip([(0, 0), (1, 1), (1, 1), (1, 0), (0, 1)]) {
            let selections = &entry.selections;
            assert_eq!(
                (
                    matching_deliveries(selections, |name| name.ends_with(".ova")).len(),
                    matching_deliveries(selections, |name| name.ends_with(".pdf")).len()
                ),
                expected
            );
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
        let modules =
            resolve_test_modules(&project_root, platform, &project.schema_version).unwrap();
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

    #[test]
    fn dependency_skip_stays_pending_when_the_dependency_failed_infrastructure() {
        let results = vec![(
            "disk-inventory".into(),
            false,
            serde_json::json!({"assessment":"pending","status":"platform_error"}),
        )];
        assert!(dependency_has_pending_result(
            &["disk-inventory".into()],
            &results
        ));
        assert!(!dependency_has_pending_result(&["other".into()], &results));
    }
}
