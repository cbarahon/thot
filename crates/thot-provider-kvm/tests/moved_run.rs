//! Clean an interrupted run after its project was moved, with substitutes for the host tools.
//!
//! This file has only one test because it changes the program search path of its process.

use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

use thot_core::{
    on_demand::RelativePath,
    sandbox_contracts::{
        ProviderKind,
        provider::{
            GuestNetwork, OwnedResource, Ownership, ProviderConfiguration, ProviderSettings,
        },
    },
};
use thot_provider_kvm::resources::KvmResource;

#[derive(Default)]
struct Journal(Vec<String>);

impl Ownership for Journal {
    fn commit(&mut self, resource: &OwnedResource) -> Result<(), String> {
        self.0.push(resource.state.clone());
        Ok(())
    }
}

fn program(folder: &Path, name: &str, script: &str) {
    let path = folder.join(name);
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn cleanup_after_a_move_removes_only_owned_resources() {
    let root = std::env::temp_dir().join(format!("thot-moved-run-{}", uuid::Uuid::new_v4()));
    let tools = root.join("tools");
    let cache = root.join("cache");
    let key = "a".repeat(64);
    let baseline = cache.join("alpine").join(&key).join("baseline.qcow2");
    let leases = cache.join("alpine/leases").join(&key);
    fs::create_dir_all(&tools).unwrap();
    fs::create_dir_all(baseline.parent().unwrap()).unwrap();
    fs::create_dir_all(&leases).unwrap();
    fs::write(&baseline, b"baseline").unwrap();
    program(
        &tools,
        "qemu-img",
        &format!(
            r#"echo '{{"full-backing-filename":"{}"}}'"#,
            baseline.display()
        ),
    );
    let search = format!("{}:{}", tools.display(), std::env::var("PATH").unwrap());
    // SAFETY: this process has only this test and no other thread reads the environment.
    unsafe { std::env::set_var("PATH", search) };

    let id = uuid::Uuid::new_v4().to_string();
    // The VM stopped with the computer, so libvirt knows no VM, but its storage pool remains.
    // Each file in `pools` is a pool; `active` exists while the pool of the VM is active.
    let pools = root.join("pools");
    let active = root.join("active");
    let calls = root.join("calls");
    fs::create_dir(&pools).unwrap();
    fs::write(
        pools.join(&id),
        format!(
            "<pool type='dir'><name>{id}</name><uuid>pool-id</uuid><target><path>{}</path></target></pool>",
            root.join("before/runs/run_test/runtime/overlays").join(&id).display()
        ),
    )
    .unwrap();
    fs::write(pools.join("other"), b"another pool").unwrap();
    fs::write(&active, b"").unwrap();
    program(
        &tools,
        "virsh",
        &format!(
            r#"shift 2
echo "$*" >> '{calls}'
case "$*" in
  'list --all --uuid') ;;
  'pool-list --name --all') ls '{pools}' ;;
  'pool-list --name') if [ -e '{active}' ]; then echo '{id}'; fi ;;
  'pool-dumpxml {id}') cat '{pools}/{id}' ;;
  'pool-destroy pool-id') rm '{active}' ;;
  'pool-undefine pool-id') [ ! -e '{active}' ] && rm '{pools}/{id}' ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac"#,
            calls = calls.display(),
            pools = pools.display(),
            active = active.display(),
        ),
    );
    let saved = |path: String| RelativePath::try_from(path).unwrap();
    let resource = OwnedResource {
        run_id: "run_test".into(),
        project_id: "project".into(),
        platform_id: "alpine".into(),
        provider: Some(ProviderKind::KvmAlpine),
        student_id: "student".into(),
        uuid: id.clone(),
        state: "active".into(),
        details: OwnedResource::fields(&KvmResource {
            share_identity: None,
            domain: format!("thot-{id}"),
            overlay: saved(format!("runtime/overlays/{id}/disk.qcow2")),
            baseline: saved(format!("alpine/{key}/baseline.qcow2")),
            cache_key: key.clone(),
            cache_lease: saved(format!("alpine/leases/{key}/{id}.json")),
            seed: saved(format!("runtime/overlays/{id}/seed.iso")),
        })
        .unwrap(),
    };
    let before = root.join("before/runs/run_test");
    for (folder, file) in [(id.as_str(), "disk.qcow2"), ("not-owned", "keep")] {
        let folder = before.join("runtime/overlays").join(folder);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(file), b"disk").unwrap();
    }
    let lease = leases.join(format!("{id}.json"));
    fs::write(&lease, serde_json::to_vec(&resource).unwrap()).unwrap();
    fs::write(leases.join("other.json"), b"another VM").unwrap();
    fs::rename(root.join("before"), root.join("after")).unwrap();
    let run = root.join("after/runs/run_test");
    assert_eq!(fs::metadata(&run).unwrap().uid(), unsafe {
        libc::geteuid()
    });

    let configuration = ProviderConfiguration {
        kind: ProviderKind::KvmAlpine,
        provider_settings: ProviderSettings::Alpine { no_kvmapf: true },
        image: Some(thot_core::sandbox_contracts::provider::ResolvedImage {
            url: "https://example.invalid/image".into(),
            version: "test".into(),
            sha512: "b".repeat(128),
            source: thot_core::sandbox_contracts::provider::ImageSource::ProjectUrl,
            notice: None,
        }),
        cpus: 1,
        memory_mib: 512,
        disk_gib: 8,
        packages: vec![],
        agent: root.join("agent"),
        agent_sha256: "c".repeat(64),
        build: "test".into(),
        host_timeout_seconds: 10,
        preparation_timeout_seconds: 10,
        guest_boot_timeout_seconds: 10,
        guest_network: GuestNetwork::Disabled,
        firmware: "bios".into(),
        input_mode: "transfer".into(),
        allow_sharing: false,
        network_mappings: Default::default(),
        preparation_scripts: vec![],
        files: Default::default(),
    };
    let mut journal = Journal::default();
    thot_provider_kvm::guest::reconcile(&configuration, &resource, &run, &cache, &mut journal)
        .unwrap();

    assert_eq!(journal.0, ["destroying", "removed"]);
    assert!(!run.join("runtime/overlays").join(&id).exists());
    assert!(!lease.exists());
    assert!(!pools.join(&id).exists());
    assert!(pools.join("other").exists());
    let calls = fs::read_to_string(calls).unwrap();
    assert!(!calls.contains("pool-delete") && !calls.contains("vol-delete"));
    assert!(run.join("runtime/overlays/not-owned/keep").exists());
    assert!(leases.join("other.json").exists());
    assert!(baseline.exists());
    fs::remove_dir_all(root).unwrap();
}
