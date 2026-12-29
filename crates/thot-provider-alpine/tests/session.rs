//! Start real Alpine VMs and check that their cleanup leaves nothing in libvirt.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use thot_core::sandbox_contracts::{ProviderKind, provider::*};
use thot_provider_alpine::AlpineProvider;
use thot_provider_kvm::resources::KvmResource;

#[derive(Default)]
struct Journal(Vec<OwnedResource>);

impl Ownership for Journal {
    fn commit(&mut self, resource: &OwnedResource) -> Result<(), String> {
        self.0.push(resource.clone());
        Ok(())
    }
}

/// List the names that a `virsh` command writes.
fn names(command: &str) -> Vec<String> {
    let output = Command::new("virsh")
        .args(["-c", "qemu:///session", command, "--all", "--name"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{command}: {output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|name| name.trim().to_owned())
        .collect()
}

fn assert_removed(resource: &OwnedResource, run: &Path) {
    let owned: KvmResource = resource.details().unwrap();
    assert!(!names("list").contains(&owned.domain));
    assert!(!names("pool-list").contains(&resource.uuid));
    assert!(!owned.overlay.resolve(run).parent().unwrap().exists());
}

/// Run with `cargo test -p thot-provider-alpine --test session -- --ignored --nocapture`.
///
/// `THOT_ALPINE_AGENT` is the static agent and `THOT_ALPINE_TEST_CACHE` the cache folder.
#[test]
#[ignore = "requires an authorized Linux KVM host and a built static Alpine agent"]
fn closed_and_interrupted_guests_leave_no_vm_or_storage_pool() {
    let variable = |name: &str| PathBuf::from(std::env::var_os(name).expect(name));
    let agent = variable("THOT_ALPINE_AGENT");
    let cache = variable("THOT_ALPINE_TEST_CACHE").canonicalize().unwrap();
    let provider = AlpineProvider;
    let cancel = Arc::new(AtomicBool::new(false));
    let image = provider
        .resolve_image(
            &ImageRequest::default(),
            &cache,
            Instant::now() + Duration::from_secs(120),
            &cancel,
        )
        .unwrap();
    let run_id = format!("host-smoke-{}", uuid::Uuid::new_v4().simple());
    let run = cache.join("qualification-runs").join(&run_id);
    let runtime = run.join("runtime");
    fs::create_dir_all(&runtime).unwrap();
    let config = ProviderConfiguration {
        kind: ProviderKind::KvmAlpine,
        provider_settings: ProviderSettings::Alpine { no_kvmapf: true },
        image: Some(image),
        cpus: 1,
        memory_mib: 512,
        disk_gib: 4,
        packages: vec!["bash".into()],
        agent_sha256: thot_provider_kvm::hash(&agent, false).unwrap(),
        agent,
        build: env!("CARGO_PKG_VERSION").into(),
        host_timeout_seconds: 300,
        preparation_timeout_seconds: 900,
        guest_boot_timeout_seconds: 120,
        guest_network: GuestNetwork::Disabled,
        firmware: "bios".into(),
        input_mode: "transfer".into(),
        allow_sharing: false,
        network_mappings: Default::default(),
        preparation_scripts: vec![],
        files: run.clone(),
    };
    provider.preflight(&config, &cache).unwrap();
    let context = PreparationContext {
        run_id: run_id.clone(),
        project_id: "project".into(),
        platform_id: "alpine".into(),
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
            platform_id: "alpine".into(),
            student_id: student.into(),
            runtime: runtime.clone(),
        };
        let guest = provider
            .create_student(&config, &baseline, &request, journal)
            .unwrap();
        let resource = journal.0.last().unwrap().clone();
        let pool = names("pool-list").contains(&resource.uuid);
        println!("{student}: vm={} pool_while_running={pool}", resource.uuid);
        (guest, resource)
    };

    let (mut closed, first) = start("closed", &mut journal);
    let (interrupted, second) = start("interrupted", &mut journal);
    closed.close(&mut journal).unwrap();
    assert_removed(&first, &run);
    let domain = second.details::<KvmResource>().unwrap().domain;
    assert!(names("list").contains(&domain));

    // As after a crash: the VM stops, but its files and its pool remain.
    drop(interrupted);
    provider
        .reconcile(&config, &second, &run, &cache, &mut journal)
        .unwrap();
    assert_removed(&second, &run);
    fs::remove_dir_all(run).unwrap();
}
