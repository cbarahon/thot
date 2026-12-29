//! Start real agents on this computer and check that nothing of them remains.
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::PathBuf,
    process::Command,
    sync::{Arc, atomic::AtomicBool},
};

use sha2::{Digest, Sha256};
use thot_core::sandbox_contracts::{ProviderKind, provider::*};
use thot_provider_local::LocalProvider;

#[derive(Default)]
struct Journal(Vec<OwnedResource>);

impl Ownership for Journal {
    fn commit(&mut self, resource: &OwnedResource) -> Result<(), String> {
        self.0.push(resource.clone());
        Ok(())
    }
}

/// Read one property of a group of processes.
fn property(unit: &str, name: &str) -> String {
    let output = Command::new("systemctl")
        .args(["--user", "show", "--value", "--property", name, unit])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Run with `cargo test -p thot-provider-local --test session -- --ignored`.
///
/// `THOT_LOCAL_AGENT` is the program `thot-debian-agent`.
#[test]
#[ignore = "requires a systemd user session and a built agent"]
fn closed_and_interrupted_students_leave_no_processes_or_folders() {
    let agent = PathBuf::from(std::env::var_os("THOT_LOCAL_AGENT").expect("THOT_LOCAL_AGENT"));
    let provider = LocalProvider;
    let project = tempfile::tempdir().unwrap();
    let cache = project.path().join("cache");
    let run_id = format!("run-{}", uuid::Uuid::new_v4().simple());
    let run = project.path().canonicalize().unwrap().join(&run_id);
    let runtime = run.join("runtime");
    fs::create_dir_all(&runtime).unwrap();
    fs::write(project.path().join("personal"), "kept").unwrap();
    let config = ProviderConfiguration {
        kind: ProviderKind::Local,
        provider_settings: ProviderSettings::Local,
        image: None,
        cpus: 1,
        memory_mib: 512,
        disk_gib: 1,
        packages: vec!["bash".into()],
        agent_sha256: format!("{:x}", Sha256::digest(fs::read(&agent).unwrap())),
        agent,
        build: env!("CARGO_PKG_VERSION").into(),
        host_timeout_seconds: 30,
        preparation_timeout_seconds: 30,
        guest_boot_timeout_seconds: 30,
        guest_network: GuestNetwork::Host,
        firmware: "bios".into(),
        input_mode: "transfer".into(),
        allow_sharing: false,
        network_mappings: Default::default(),
        preparation_scripts: vec![],
        files: run.clone(),
    };
    provider.preflight(&config, &cache).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let context = PreparationContext {
        run_id: run_id.clone(),
        project_id: "project".into(),
        platform_id: "local".into(),
        run_runtime: runtime.clone(),
        cancel: cancel.clone(),
    };
    let mut journal = Journal::default();
    let baseline = provider
        .prepare(&config, &cache, &context, &mut journal)
        .unwrap();
    let start = |student: &str, journal: &mut Journal| {
        let request = StudentEnvironment {
            cancel: cancel.clone(),
            run_id: run_id.clone(),
            project_id: "project".into(),
            platform_id: "local".into(),
            student_id: student.into(),
            runtime: runtime.clone(),
        };
        let guest = provider
            .create_student(&config, &baseline, &request, journal)
            .unwrap();
        let resource = journal.0.last().unwrap().clone();
        let unit = format!("thot-local-{}.scope", resource.uuid);
        let folder = runtime.join("local").join(&resource.uuid);
        assert_eq!(resource.state, "authenticated");
        assert!(!folder.join("secret").exists());
        assert_eq!(guest.folders().work, folder.join("work"));
        (guest, resource, unit, folder)
    };

    let (mut closed, _, first, first_folder) = start("closed", &mut journal);
    let (interrupted, resource, second, second_folder) = start("interrupted", &mut journal);
    assert_eq!(property(&first, "MemoryMax"), (512 << 20).to_string());
    // The agent uses the account of this test.
    let group = property(&first, "ControlGroup");
    let processes = fs::read_to_string(format!("/sys/fs/cgroup{group}/cgroup.procs")).unwrap();
    let account = fs::metadata("/proc/self").unwrap().uid();
    assert!(!processes.is_empty());
    for process in processes.lines() {
        assert_eq!(
            fs::metadata(format!("/proc/{process}")).unwrap().uid(),
            account
        );
    }

    closed.close(&mut journal).unwrap();
    assert_eq!(journal.0.last().unwrap().state, "removed");
    assert_eq!(property(&first, "ActiveState"), "inactive");
    assert!(!first_folder.exists());
    assert_eq!(property(&second, "ActiveState"), "active");
    assert!(second_folder.exists());

    // As after a crash of the engine: the record and the folder remain.
    drop(interrupted);
    assert!(second_folder.exists());
    for _ in 0..2 {
        provider
            .reconcile(&config, &resource, &run, &cache, &mut journal)
            .unwrap();
        assert_eq!(property(&second, "ActiveState"), "inactive");
        assert!(!second_folder.exists());
    }
    assert!(project.path().join("personal").exists());
}
