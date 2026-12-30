//! Purpose: Focused validation tests for v1 project compilation and installation catalogs.
//! Author: Carlos; created 2026-12-12; last edited by Codex on 2026-12-15.

use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::PermissionsExt;

/// Verify evaluation-rule edits change only the evaluation digest, not test execution identity.
///
/// # Parameters
/// This test takes no parameters.
#[test]
fn execution_and_evaluation_plans_have_independent_digests() {
    let mut compiled = json!({
        "plan": {
            "nodes": [{"id":"inventory", "operation":"ova/inspect_disks"}],
            "snapshots": {"assessment": {
                "checks": {"gpt": {"operation":"jsonpath"}},
                "platforms": [{"id":"screening"}]
            }},
            "origins": {"assessment": {
                "checks.gpt.operation":"assessment.yaml",
                "platforms":"assessment.yaml"
            }},
            "evaluation": {"checks":{"gpt":{"predicate":"gpt"}}}
        }
    });
    let execution = execution_plan_digest(&compiled).unwrap();
    let evaluation = evaluation_plan_snapshot(&compiled).unwrap().digest;

    compiled["plan"]["snapshots"]["assessment"]["checks"]["gpt"]["operation"] = json!("regex");
    compiled["plan"]["snapshots"]["assessment"]["checks"]["new-check"] =
        json!({"operation":"pass"});
    compiled["plan"]["origins"]["assessment"]["checks.new-check.operation"] =
        json!("assessment.yaml");
    compiled["plan"]["evaluation"]["checks"]["gpt"]["predicate"] = json!("regex");
    assert_eq!(execution_plan_digest(&compiled).unwrap(), execution);
    assert_ne!(
        evaluation_plan_snapshot(&compiled).unwrap().digest,
        evaluation
    );

    compiled["plan"]["nodes"][0]["operation"] = json!("bash/run");
    assert_ne!(execution_plan_digest(&compiled).unwrap(), execution);
}

pub(crate) struct Fixture {
    pub(crate) root: PathBuf,
    install: Installation,
}
impl Fixture {
    pub(crate) fn new() -> Self {
        let root = std::env::temp_dir().join(format!("thot-plan-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("instances/demo")).unwrap();
        fs::create_dir_all(root.join("definition")).unwrap();
        let install = Installation {
            system: root.join("etc"),
            user: None,
            catalog: root.join("catalog"),
            native: root.join("native"),
        };
        fs::create_dir_all(install.system.join("platforms")).unwrap();
        fs::create_dir_all(&install.catalog).unwrap();
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for file in [
            "project.yaml",
            "definition/assessment.yaml",
            "instances/demo/instance.yaml",
        ] {
            fs::copy(
                repository.join("examples/bash-hello-world").join(file),
                root.join(file),
            )
            .unwrap();
        }
        fs::copy(
            repository.join("deploy/defaults.yaml"),
            install.system.join("defaults.yaml"),
        )
        .unwrap();
        fs::copy(
            repository.join("deploy/platforms/alpine.yaml"),
            install.system.join("platforms/alpine.yaml"),
        )
        .unwrap();
        for package in [
            "thot",
            "thot-alpine-agent",
            "thot-debian-agent",
            "thot-test-bash",
            "thot-engine",
        ] {
            fs::write(install.catalog.join(package), b"test executable").unwrap();
            fs::set_permissions(
                install.catalog.join(package),
                fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        let binary = |package| json!({"package":package,"build":env!("CARGO_PKG_VERSION"),"sha256":format!("{:x}",Sha256::digest(b"test executable"))});
        let mut operations = Vec::new();
        for name in [
            "delivery/acquire",
            "delivery/transfer",
            "delivery/release",
            "bash/run",
        ] {
            let native = name == "bash/run";
            let implementation = || {
                json!({
                    "implementation":if native {"native"} else {"engine"},
                    "abi":1,
                    "capability":if native {"module.native-args-context/v1".to_owned()} else {format!("{}/v1",name.replace('/',"."))},
                    "binary":binary(if native {"thot-test-bash"} else {"thot"})
                })
            };
            let mut implementations = serde_json::Map::new();
            implementations.insert("kvm-alpine".into(), implementation());
            if !native {
                implementations.insert("kvm-debian".into(), implementation());
            }
            operations.push(json!({
                "id":name,
                "implementations":implementations,
                "parameters":if native {json!({
                    "script":{"kind":"file","cardinality":"one","required":true},
                    "args":{"kind":"text","cardinality":"many","required":true}
                })} else {json!({"delivery":{"kind":"delivery_id","cardinality":"one","required":true}})},
                "outputs":if native {json!({"stdout":"bytes","stderr":"bytes","exit_code":"integer"})}
                    else if name.ends_with("acquire") {json!({"availability":"delivery"})} else if name.ends_with("release") {json!({"released":"delivery"})} else {json!({"staged_file":"file"})},
                "risks":[]
            }));
        }
        fs::write(
            install.catalog.join("tests.json"),
            json!({"schema_version":1,"entries":operations}).to_string(),
        )
        .unwrap();
        fs::write(install.catalog.join("platforms.json"), json!({"schema_version":1,"entries":[
            {"id":"kvm-alpine","provider":binary("thot"),"agent":binary("thot-alpine-agent"),"engine":binary("thot-engine"),
             "capabilities":["delivery.acquire/v1","delivery.release/v1","delivery.transfer/v1","module.native-args-context/v1"],"risks":[]},
            {"id":"kvm-debian","provider":binary("thot"),"agent":binary("thot-debian-agent"),"engine":binary("thot-engine"),
             "capabilities":["delivery.acquire/v1","delivery.release/v1","delivery.transfer/v1","virtiofs.input/v1"],"risks":[]}
        ]}).to_string()).unwrap();
        Self { root, install }
    }
    pub(crate) fn installation(&self) -> &Installation {
        &self.install
    }
    /// Move the project, and the installed files that this fixture keeps inside it.
    pub(crate) fn move_to(&mut self, root: PathBuf) {
        fs::rename(&self.root, &root).unwrap();
        self.install = Installation {
            system: root.join("etc"),
            user: None,
            catalog: root.join("catalog"),
            native: root.join("native"),
        };
        self.root = root;
    }
    /// Folder with the installed programs of this fixture.
    pub(crate) fn catalog(&self) -> &Path {
        &self.install.catalog
    }
    /// Compile the plan of a run limited to `students`.
    pub(crate) fn compile_for(&self, students: &[String]) -> Result<CompiledPlan> {
        compile(&self.root, true, None, students, &self.install)
    }

    pub(crate) fn compile(&self) -> Result<CompiledPlan> {
        compile(&self.root, true, None, &[], &self.install)
    }

    /// Resolve the configuration of a plan as a run does, with an image chosen for it.
    fn configuration(
        &self,
        plan: &CompiledPlan,
    ) -> thot_core::sandbox_contracts::provider::ProviderConfiguration {
        let mut plan = serde_json::to_value(plan).unwrap()["plan"].take();
        plan["image"] = json!(test_image());
        self.saved_configuration(&plan).unwrap()
    }

    /// Resolve the configuration of a saved plan.
    fn saved_configuration(
        &self,
        plan: &JsonValue,
    ) -> Result<thot_core::sandbox_contracts::provider::ProviderConfiguration> {
        provider_configuration(&FrozenPlan::read(plan)?, self.catalog(), &self.root)
    }

    pub(crate) fn configure_standalone_bash(&self) {
        let path = self.install.catalog.join("platforms.json");
        let mut platforms: JsonValue = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        platforms["entries"][0]["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!("module.standalone-cli/v1"));
        fs::write(&path, serde_json::to_vec(&platforms).unwrap()).unwrap();

        let path = self.install.catalog.join("tests.json");
        let mut tests: JsonValue = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let bash = tests["entries"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["id"] == "bash/run")
            .unwrap();
        let registry = thot_core::sandbox_contracts::planning::standalone_contracts().unwrap();
        let contract = &registry["bash/run"];
        bash["interface"] = json!(contract.interface);
        bash["packages"] = json!(contract.packages);
        bash["notes"] = json!(contract.notes);
        bash["parameters"] = json!(contract.parameters);
        bash["output_specs"] = json!(contract.output_specs);
        bash["implementations"]["kvm-alpine"]["capability"] = json!(contract.capability);
        fs::write(&path, serde_json::to_vec(&tests).unwrap()).unwrap();
    }

    /// Add a synthetic Debian profile and matching native operation for resolver tests.
    ///
    /// # Parameters
    /// - `self`: fixture whose temporary installation and project are updated.
    fn configure_debian_fixture(&self) {
        let alpine = fs::read_to_string(self.install.system.join("platforms/alpine.yaml")).unwrap();
        let debian = alpine
            .replace("kind: kvm-alpine", "kind: kvm-debian")
            .replace(
                "distribution: Alpine Linux",
                "distribution: Debian GNU/Linux",
            );
        fs::write(
            self.install.system.join("platforms/debian-libvirt.yaml"),
            debian,
        )
        .unwrap();
        fs::write(
            self.install.system.join("system.yaml"),
            "schema_version: thot.system/v1\nhost:\n  providers: [kvm-alpine, kvm-debian]\n",
        )
        .unwrap();
        let assessment = self.root.join("definition/assessment.yaml");
        fs::write(
            &assessment,
            fs::read_to_string(&assessment)
                .unwrap()
                .replace("profile: alpine", "profile: debian-libvirt"),
        )
        .unwrap();
        let tests_path = self.install.catalog.join("tests.json");
        let mut tests: serde_json::Value =
            serde_json::from_slice(&fs::read(&tests_path).unwrap()).unwrap();
        let bash = tests["entries"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["id"] == "bash/run")
            .unwrap();
        bash["implementations"]["kvm-debian"] = json!({
            "implementation":"native", "capability":"module.native-args-context/v1",
            "abi":1, "binary":{"package":"thot-test-bash", "build":env!("CARGO_PKG_VERSION"),
                "sha256":format!("{:x}",Sha256::digest(b"test executable"))}
        });
        fs::write(tests_path, serde_json::to_vec(&tests).unwrap()).unwrap();
        let platforms_path = self.install.catalog.join("platforms.json");
        let mut platforms: serde_json::Value =
            serde_json::from_slice(&fs::read(&platforms_path).unwrap()).unwrap();
        platforms["entries"][1]["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!("module.native-args-context/v1"));
        fs::write(platforms_path, serde_json::to_vec(&platforms).unwrap()).unwrap();
    }

    /// Use the platform `local`, for which `bash/run` is available and `libvirt/boot_capture` is not.
    fn configure_local_fixture(&self) {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        fs::copy(
            repository.join("deploy/platforms/local.yaml"),
            self.install.system.join("platforms/local.yaml"),
        )
        .unwrap();
        fs::write(
            self.install.system.join("system.yaml"),
            "schema_version: thot.system/v1\nhost:\n  providers: [local]\n",
        )
        .unwrap();
        self.replace(
            "definition/assessment.yaml",
            "profile: alpine",
            "profile: local",
        );
        self.replace(
            "definition/assessment.yaml",
            "student_tests: deny",
            "student_tests: allow",
        );
        let path = self.install.catalog.join("tests.json");
        let mut tests: JsonValue = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let entries = tests["entries"].as_array_mut().unwrap();
        for entry in entries.iter_mut() {
            let implementation = entry["implementations"]["kvm-alpine"].clone();
            entry["implementations"]["local"] = implementation;
            if entry["id"] == "bash/run" {
                entry["packages"] = json!({"alpine": ["bash"], "debian": ["bash-debian"]});
                entry["notes"] = json!({"local": "do not run student scripts"});
            }
        }
        let id = "libvirt/boot_capture";
        let contract = &thot_core::sandbox_contracts::planning::standalone_contracts().unwrap()[id];
        let program = self.install.catalog.join(&contract.package);
        fs::write(&program, b"test executable").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        entries.push(json!({
            "id": id, "interface": contract.interface,
            "parameters": contract.parameters, "flags": contract.flags,
            "outputs": {"exit_code": "integer", "stdout": "bytes", "stderr": "bytes"},
            "output_specs": contract.output_specs, "risks": contract.risks,
            "packages": contract.packages, "required_settings": contract.required_settings,
            "incompatible": contract.incompatible, "notes": contract.notes,
            "implementations": {"kvm-debian": {
                "implementation": "native", "capability": contract.capability, "abi": 1,
                "binary": {"package": contract.package, "build": env!("CARGO_PKG_VERSION"),
                    "sha256": format!("{:x}", Sha256::digest(b"test executable"))}
            }}
        }));
        fs::write(&path, tests.to_string()).unwrap();

        let path = self.install.catalog.join("platforms.json");
        let mut platforms: JsonValue = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut local = platforms["entries"][0].clone();
        local["id"] = json!("local");
        local["agent"] = platforms["entries"][1]["agent"].clone();
        platforms["entries"][1]["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!("module.standalone-cli/v1"));
        platforms["entries"].as_array_mut().unwrap().push(local);
        fs::write(&path, platforms.to_string()).unwrap();
    }

    /// Install the real OVA example files and matching synthetic verified native catalog.
    ///
    /// # Parameters
    /// - `self`: fixture whose temporary project, profiles, and catalog are updated.
    fn configure_ova_example(&self) {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let example = repository.join("examples/ova-screening-kvm-debian");
        for file in [
            "project.yaml",
            "definition/assessment.yaml",
            "definition/extern/preparation/prepare-disk-inspection.sh",
            "instances/demo/instance.yaml",
        ] {
            let target = self.root.join(file);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::copy(example.join(file), target).unwrap();
        }
        fs::copy(
            repository.join("deploy/platforms/debian-libvirt.yaml"),
            self.install.system.join("platforms/debian-libvirt.yaml"),
        )
        .unwrap();
        fs::write(
            self.install.system.join("system.yaml"),
            "schema_version: thot.system/v1\nhost:\n  providers: [kvm-debian]\n  max_cpus: 4\n  max_memory_mib: 8192\n  max_disk_gib: 128\n  allow_sharing: true\n",
        )
        .unwrap();
        fs::create_dir_all(self.install.native.join("builtin")).unwrap();
        fs::copy(
            repository.join("deploy/native/debian-libvirt.sh"),
            self.install.native.join("builtin/debian-libvirt.sh"),
        )
        .unwrap();
        for package in ["thot-test-disk", "thot-test-libvirt"] {
            fs::write(self.install.catalog.join(package), b"test executable").unwrap();
            fs::set_permissions(
                self.install.catalog.join(package),
                fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        let binary = |package| {
            json!({
                "package":package,
                "build":env!("CARGO_PKG_VERSION"),
                "sha256":format!("{:x}",Sha256::digest(b"test executable"))
            })
        };
        let native = |package| {
            json!({
                "implementation":"native",
                "capability":"module.native-args-context/v1",
                "abi":1,
                "binary":binary(package)
            })
        };
        let output = json!({"exit_code":"integer","stdout":"bytes","stderr":"bytes"});
        let module_spec: serde_json::Value = serde_json::from_slice(
            &fs::read(repository.join("packaging/native-tests/contracts/standalone-v1.json"))
                .unwrap(),
        )
        .unwrap();
        let capture_specs = module_spec["libvirt/boot_capture"]["output_specs"].clone();
        let operations = vec![
            (
                "libvirt/import_ova",
                "thot-test-libvirt",
                json!({
                    "ova":{"kind":"file","cardinality":"one","required":true},
                    "name":{"kind":"text","cardinality":"one","required":true},
                    "max_vcpus":{"kind":"integer","cardinality":"one","required":false,"minimum":1,"maximum":32},
                    "max_memory_mib":{"kind":"integer","cardinality":"one","required":false,"minimum":128,"maximum":65536}
                }),
            ),
            (
                "libvirt/boot_capture",
                "thot-test-libvirt",
                json!({
                    "name":{"kind":"text","cardinality":"one","required":true},
                    "boot_capture":{"kind":"boolean","cardinality":"one","required":false},
                    "boot_option":{"kind":"integer","cardinality":"one","required":false,"minimum":1,"maximum":32},
                    "time_to_capture_ms":{"kind":"integer","cardinality":"one","required":false,"minimum":0,"maximum":150000},
                    "detection_timeout_ms":{"kind":"integer","cardinality":"one","required":false,"minimum":1,"maximum":150000},
                    "capture_interval_ms":{"kind":"integer","cardinality":"one","required":false,"minimum":100,"maximum":2000},
                    "diagnostic_frame_count":{"kind":"integer","cardinality":"one","required":false,"minimum":0,"maximum":56}
                }),
            ),
            (
                "libvirt/start_vm",
                "thot-test-libvirt",
                json!({"name":{"kind":"text","cardinality":"one","required":true}}),
            ),
            (
                "libvirt/stop_vm",
                "thot-test-libvirt",
                json!({"name":{"kind":"text","cardinality":"one","required":true}}),
            ),
            (
                "libvirt/destroy_vm",
                "thot-test-libvirt",
                json!({
                    "name":{"kind":"text","cardinality":"one","required":true}
                }),
            ),
            (
                "ova/inspect_disks",
                "thot-test-disk",
                json!({
                    "imported_vm":{"kind":"text","cardinality":"one","required":true}
                }),
            ),
            (
                "libguestfs/linux_rootfs_info",
                "thot-test-disk",
                json!({
                    "imported_vm":{"kind":"text","cardinality":"one","required":true},
                    "disk_id":{"kind":"text","cardinality":"one","required":true},
                    "partition_number":{"kind":"integer","cardinality":"one","required":true,"minimum":1,"maximum":128}
                }),
            ),
            (
                "libguestfs/windows_system_info",
                "thot-test-disk",
                json!({
                    "imported_vm":{"kind":"text","cardinality":"one","required":true},
                    "disk_id":{"kind":"text","cardinality":"one","required":true},
                    "partition_number":{"kind":"integer","cardinality":"one","required":true,"minimum":1,"maximum":128}
                }),
            ),
        ];
        let mut catalog: serde_json::Value =
            serde_json::from_slice(&fs::read(self.install.catalog.join("tests.json")).unwrap())
                .unwrap();
        for (id, package, parameters) in operations {
            if catalog["entries"]
                .as_array()
                .is_some_and(|entries| entries.iter().any(|entry| entry["id"] == id))
            {
                continue;
            }
            let mut implementation = native(package);
            if id.starts_with("libvirt/") {
                implementation["capability"] = json!("module.standalone-cli/v1");
            }
            catalog["entries"].as_array_mut().unwrap().push(json!({
                "id":id,
                "implementations":{"kvm-debian":implementation},
                "parameters":parameters,
                "outputs":output,
                "output_specs":if id == "libvirt/boot_capture" {capture_specs.clone()} else {json!([])},
                "packages":module_spec[id]["packages"],
                "risks":[]
            }));
        }
        fs::write(
            self.install.catalog.join("tests.json"),
            serde_json::to_vec(&catalog).unwrap(),
        )
        .unwrap();
        let platforms_path = self.install.catalog.join("platforms.json");
        let mut platforms: serde_json::Value =
            serde_json::from_slice(&fs::read(&platforms_path).unwrap()).unwrap();
        platforms["entries"][1]["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!("module.native-args-context/v1"));
        platforms["entries"][1]["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!("module.native-args-context/v2"));
        platforms["entries"][1]["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!("module.standalone-cli/v1"));
        fs::write(platforms_path, serde_json::to_vec(&platforms).unwrap()).unwrap();
    }

    pub(crate) fn replace(&self, file: &str, from: &str, to: &str) {
        let path = self.root.join(file);
        fs::write(&path, fs::read_to_string(&path).unwrap().replace(from, to)).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// An image as a provider chooses it.
pub(crate) fn test_image() -> ResolvedImage {
    ResolvedImage {
        url: "https://example.invalid/system-1.qcow2".into(),
        version: "1".into(),
        sha512: "a".repeat(128),
        source: ImageSource::Latest,
        notice: None,
    }
}

#[test]
fn resumed_run_keeps_its_image() {
    let fixture = Fixture::new();
    let mut plan = fixture.compile().unwrap();
    assert_eq!(plan.image_request(), ImageRequest::default());
    let without_image = plan.digest().to_owned();
    plan.set_image(test_image()).unwrap();
    assert_ne!(plan.digest(), without_image);

    // A resumed run reads its image from the saved plan, whose digest protects it.
    let saved = serde_json::to_value(&plan).unwrap();
    assert_eq!(execution_plan_digest(&saved).unwrap(), plan.digest());
    let resumed = |plan: &JsonValue| fixture.saved_configuration(plan);
    assert_eq!(resumed(&saved["plan"]).unwrap().image, Some(test_image()));
    let mut changed = saved.clone();
    changed["plan"]["image"]["sha512"] = json!("b".repeat(128));
    assert_ne!(execution_plan_digest(&changed).unwrap(), plan.digest());

    // Plans saved by earlier versions have the image in their profile.
    let mut earlier = saved["plan"].clone();
    earlier.as_object_mut().unwrap().remove("image");
    assert!(resumed(&earlier).unwrap_err().contains("no image"));
    earlier["profile"]["image"] = json!({"url": "https://example.invalid/old.qcow2",
        "sha512": "c".repeat(128), "release": "3.24.1"});
    assert_eq!(resumed(&earlier).unwrap().image.unwrap().version, "3.24.1");
}

#[test]
fn local_plan_has_no_image_and_uses_the_network_of_the_computer() {
    let fixture = Fixture::new();
    fixture.configure_local_fixture();
    let plan = fixture.compile().unwrap();
    assert_eq!(plan.provider_kind().unwrap(), ProviderKind::Local);
    assert_eq!(
        plan.needed_packages(),
        BTreeSet::from(["bash-debian".into()])
    );
    assert_eq!(plan.notes(), ["bash/run: do not run student scripts"]);
    // Its own warning replaces the approval of the network.
    assert!(plan.plan.risks.is_empty());

    let saved = serde_json::to_value(&plan).unwrap();
    assert!(saved["plan"].get("image").is_none());
    assert!(saved["plan"]["profile"].get("firmware").is_none());
    assert!(!saved.to_string().contains("do not run student scripts"));
    let configuration = fixture.saved_configuration(&saved["plan"]).unwrap();
    configuration.validate().unwrap();
    assert_eq!(configuration.image, None);
    assert_eq!(configuration.guest_network, GuestNetwork::Host);
    assert_eq!(configuration.packages, ["bash-debian"]);

    // A virtual machine cannot be given the network of the computer, nor the opposite.
    let mut changed = saved["plan"].clone();
    changed["guest_network"] = json!({"mode": "disabled"});
    assert!(fixture.saved_configuration(&changed).is_err());
}

#[test]
fn tests_that_cannot_work_on_the_platform_are_refused_with_the_reason() {
    let fixture = Fixture::new();
    fixture.configure_local_fixture();
    fixture.replace(
        "definition/assessment.yaml",
        "test: bash/run",
        "test: libvirt/boot_capture",
    );
    let error = fixture.compile().unwrap_err();
    assert!(
        error.contains("libvirt/boot_capture does not work on local: it "),
        "{error}"
    );
}

#[test]
fn image_address_of_the_project_replaces_the_one_of_the_profile() {
    let fixture = Fixture::new();
    let profile = fixture.install.system.join("platforms/alpine.yaml");
    let digest = "a".repeat(128);
    let text = fs::read_to_string(&profile).unwrap().replace(
        "  architecture: x86_64\n",
        &format!("  architecture: x86_64\n  url: https://example.invalid/profile.qcow2\n  sha512: {digest}\n  release: lab\n"),
    );
    fs::write(&profile, text).unwrap();
    let plan = fixture.compile().unwrap();
    assert_eq!(
        plan.image_request(),
        ImageRequest {
            url: Some("https://example.invalid/profile.qcow2"),
            sha512: Some(&digest),
            version: Some("lab"),
        }
    );

    fixture.replace(
        "project.yaml",
        "schema_version: thot.project/v1\n",
        "schema_version: thot.project/v1\nsettings: {platform: {image_url: 'https://example.invalid/exam.qcow2'}}\n",
    );
    let plan = fixture.compile().unwrap();
    assert_eq!(
        plan.image_request(),
        ImageRequest {
            url: Some("https://example.invalid/exam.qcow2"),
            sha512: None,
            version: None,
        }
    );
}

#[test]
fn packages_of_internal_tests_are_added_automatically() {
    // The professor does not list Bash, which `bash/run` needs.
    let fixture = Fixture::new();
    fixture.configure_standalone_bash();
    let profile = fixture.install.system.join("platforms/alpine.yaml");
    let listed = fs::read_to_string(&profile).unwrap();
    assert!(fixture.compile().unwrap().test_packages().is_empty());
    fs::write(&profile, listed.replace("[bash]", "[gawk]")).unwrap();
    let plan = fixture.compile().unwrap();
    assert_eq!(plan.test_packages(), &BTreeSet::from(["bash".to_owned()]));
    assert_eq!(fixture.configuration(&plan).packages, ["gawk", "bash"]);

    // The example lists only what its own scripts and programs need.
    let fixture = Fixture::new();
    fixture.configure_ova_example();
    let plan = fixture.compile().unwrap();
    for package in ["guestfish", "libvirt-daemon-system", "tesseract-ocr-cat"] {
        assert!(plan.test_packages().contains(package), "{package}");
    }
    let packages = fixture.configuration(&plan).packages;
    assert_eq!(
        packages.len(),
        packages.iter().collect::<BTreeSet<_>>().len()
    );
}

#[test]
fn offline_and_startup_freeze_identical_plans_without_input_digests() {
    let fixture = Fixture::new();
    let offline = fixture.compile().unwrap();
    let startup = prepare_run(&fixture.root, true, None, &[], &fixture.install).unwrap();
    assert_eq!(offline.digest(), startup.digest());
    assert_eq!(offline.node_count(), 5);
    assert_eq!(offline.student_count(), 5);
    assert!(offline.plan.students.len() == 5);
}

/// Verify that the complete example compiles to an identical provider-specific offline and startup plan.
///
/// # Parameters
/// This test takes no parameters.
#[test]
fn ova_example_compiles_its_native_workflow_and_result_bindings() {
    let fixture = Fixture::new();
    fixture.configure_ova_example();

    let offline = fixture.compile().unwrap();
    let startup = prepare_run(&fixture.root, true, None, &[], &fixture.install).unwrap();

    assert_eq!(offline.digest(), startup.digest());
    assert_eq!(offline.node_count(), 13);
    assert_eq!(offline.student_count(), 1);
    assert_eq!(
        fixture.configuration(&offline).kind,
        ProviderKind::KvmDebian
    );
    assert_eq!(fixture.configuration(&offline).disk_gib, 80);
    assert_eq!(
        offline.plan.settings["delivery"]["max_bytes"],
        25 * 1024 * 1024 * 1024u64
    );
}

/// Verify formula marks bind numeric test JSON fields and compile their formula configuration.
#[test]
fn formula_mark_rules_compile_from_test_observations() {
    let fixture = Fixture::new();
    let path = fixture.root.join("definition/assessment.yaml");
    let mut definition: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    definition["marks"]["disk-size"] = serde_yaml::from_str(
        "tests: [divide]\ncalculation: formula\nvalues:\n  actual: {test: divide, jsonpath: '$.disk.bytes'}\n  required: 100\nformula: 'max(0, 1 - abs(actual - required) / required)'",
    ).unwrap();
    definition["rubrics"]["correctness"]["scale"] = 12.into();
    definition["rubrics"]["correctness"]["criteria"]
        .as_sequence_mut()
        .unwrap()
        .push(serde_yaml::from_str("{input: disk-size}").unwrap());
    fs::write(&path, serde_yaml::to_string(&definition).unwrap()).unwrap();

    let plan = fixture.compile().unwrap();
    let frozen = serde_json::to_value(plan).unwrap();
    assert_eq!(
        frozen["plan"]["evaluation"]["marks"]["disk-size"]["tests"][0],
        "divide"
    );
    assert_eq!(
        frozen["plan"]["evaluation"]["marks"]["disk-size"]["calculation"],
        "formula"
    );
}

/// Verify Drive source identity is typed and URL validation performs no provider request.
///
/// # Parameters
/// This test takes no parameters.
#[test]
fn drive_sources_freeze_canonically_and_reject_invalid_urls_offline() {
    let fixture = Fixture::new();
    let instance_path = fixture.root.join("instances/demo/instance.yaml");
    let mut instance = fs::read_to_string(&instance_path).unwrap()
        .replace("submissions: {kind: local}", "submissions: {kind: gdrive, folder_url: 'https://drive.google.com/drive/folders/FOLDER_123?usp=sharing'}");
    for student in [
        "student-01",
        "student-02",
        "student-03",
        "student-04",
        "student-05",
    ] {
        instance = instance.replace(&format!("file:{student}/divide.sh"), "gdrive:FILE_123");
    }
    fs::write(&instance_path, &instance).unwrap();
    let compiled = fixture.compile().unwrap();
    assert!(matches!(
        &compiled.plan.sources["submissions"],
        Source::Drive { folder_url } if folder_url == "https://drive.google.com/drive/folders/FOLDER_123"
    ));
    instance = instance.replace(
        "https://drive.google.com/drive/folders/FOLDER_123?usp=sharing",
        "https://drive.google.com.attacker.invalid/drive/folders/FOLDER_123",
    );
    fs::write(instance_path, instance).unwrap();
    assert!(fixture.compile().unwrap_err().contains("folder URL"));
}

/// Verify that catalog resolution selects compatible binaries by provider and fails closed otherwise.
#[test]
fn catalog_selects_only_implementations_declared_for_the_provider() {
    let fixture = Fixture::new();
    let catalog = InstallationCatalog::load(&fixture.install.catalog).unwrap();
    let acquire = catalog
        .resolve_operation("delivery/acquire", ProviderKind::KvmDebian)
        .unwrap();
    assert_eq!(acquire.platform, "kvm-debian");
    assert!(
        catalog
            .resolve_operation("bash/run", ProviderKind::KvmDebian)
            .is_err()
    );
}

/// Verify offline validation, effective provider configuration, and startup digest for both fixture platforms.
#[test]
fn platform_resolution_produces_provider_specific_startup_plans() {
    let fixture = Fixture::new();
    let alpine_validation = fixture.compile().unwrap();
    let alpine_startup = prepare_run(&fixture.root, true, None, &[], &fixture.install).unwrap();
    assert_eq!(alpine_validation.digest(), alpine_startup.digest());
    assert_eq!(
        fixture.configuration(&alpine_validation).kind,
        ProviderKind::KvmAlpine
    );

    fixture.configure_debian_fixture();
    let debian_validation = fixture.compile().unwrap();
    let debian_startup = prepare_run(&fixture.root, true, None, &[], &fixture.install).unwrap();
    assert_eq!(debian_validation.digest(), debian_startup.digest());
    assert_eq!(
        fixture.configuration(&debian_validation).kind,
        ProviderKind::KvmDebian
    );
    assert_ne!(alpine_validation.digest(), debian_validation.digest());
}

/// Verify script bytes, source identity, digest pins, and path confinement are frozen before execution.
#[test]
fn preparation_scripts_are_pinned_and_confined_before_freezing() {
    let root = std::env::temp_dir().join(format!("thot-script-plan-{}", uuid::Uuid::new_v4()));
    let script_path = root.join("definition/extern/preparation/setup.sh");
    fs::create_dir_all(script_path.parent().unwrap()).unwrap();
    let script = b"#!/bin/sh\nexit 0\n";
    fs::write(&script_path, script).unwrap();
    let assessment_path = root.join("definition/assessment.yaml");
    fs::write(&assessment_path, "# test origin\n").unwrap();
    let digest = format!("{:x}", Sha256::digest(script));
    let settings = Document::new(
        serde_yaml::from_str(&format!(
            "platform:\n  preparation:\n    scripts:\n      - path: definition/extern/preparation/setup.sh\n        sha256: {digest}\n        timeout_seconds: 600\n"
        )).unwrap(),
        &assessment_path,
    );
    let install = Installation {
        system: root.join("etc"),
        user: None,
        catalog: root.join("catalog"),
        native: root.join("native"),
    };
    let (frozen, files) = resolve_scripts(&root, &install, &settings).unwrap();
    assert_eq!(frozen.len(), 1);
    let content = &frozen[0].content;
    assert_eq!(content.file.as_str(), "files/preparation/1-setup.sh");
    assert_eq!(files[&content.file], script);
    assert_eq!(content.sha256, digest);
    assert_eq!(frozen[0].timeout_seconds, 600);
    assert_eq!(frozen[0].origin.as_str(), "definition/assessment.yaml");
    fs::write(&script_path, b"tampered").unwrap();
    assert!(
        resolve_scripts(&root, &install, &settings)
            .unwrap_err()
            .contains("SHA-256")
    );
    let system_settings = Document::new(
        serde_yaml::from_str(&format!(
            "platform:\n  preparation:\n    scripts:\n      - path: definition/extern/preparation/setup.sh\n        sha256: {digest}\n"
        ))
        .unwrap(),
        Path::new("/etc/thot/system.yaml"),
    );
    assert!(
        resolve_scripts(&root, &install, &system_settings)
            .unwrap_err()
            .contains("non-project layers")
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn invalid_frozen_script_is_an_error() {
    let fixture = Fixture::new();
    let mut plan = serde_json::to_value(fixture.compile().unwrap()).unwrap()["plan"].take();
    plan["image"] = json!(test_image());
    let configuration = |plan: &JsonValue| {
        fixture
            .saved_configuration(plan)
            .map(|configuration| configuration.preparation_scripts.len())
    };
    assert_eq!(configuration(&plan), Ok(0));
    // A script saved with its bytes, as older versions did, must not be skipped in silence.
    plan["preparation_scripts"] = json!([{
        "path":"definition/extern/setup.sh", "sha256":"0".repeat(64), "timeout_seconds":60,
        "bytes":[35, 33], "origin":"definition/assessment.yaml"
    }]);
    let error = configuration(&plan).unwrap_err();
    assert!(error.contains("the saved plan is not valid"), "{error}");
}

#[test]
fn compiler_rejects_invalid_plans_before_dispatch() {
    for (from, to, expected) in [
        (
            "requires: [transfer-script]",
            "requires: [invalid-format]",
            "earlier",
        ),
        ("pattern: '^4([.]0+)?\\n?$'", "pattern: '['", "pattern"),
        ("weight: 5", "weight: 50", "maximum"),
        (
            "script: {delivery: script}",
            "script: /tmp/divide.sh",
            "mapping",
        ),
    ] {
        let fixture = Fixture::new();
        fixture.replace("definition/assessment.yaml", from, to);
        assert!(fixture.compile().unwrap_err().contains(expected));
    }
    let fixture = Fixture::new();
    fixture.replace(
        "instances/demo/instance.yaml",
        "file:student-01/divide.sh",
        "file:../divide.sh",
    );
    assert!(fixture.compile().unwrap_err().contains("relative path"));
    let fixture = Fixture::new();
    fixture.replace(
        "instances/demo/instance.yaml",
        "student_id: \"student-02\", name",
        "student_id: \"student-01\", name",
    );
    assert!(fixture.compile().unwrap_err().contains("duplicate"));
    let fixture = Fixture::new();
    fs::remove_file(fixture.install.system.join("platforms/alpine.yaml")).unwrap();
    assert!(fixture.compile().unwrap_err().contains("alpine.yaml"));
    let fixture = Fixture::new();
    fs::write(fixture.install.catalog.join("thot-test-bash"), b"stale").unwrap();
    assert!(fixture.compile().unwrap_err().contains("SHA-256"));
}

#[test]
fn precedence_origins_and_yaml_composition_are_enforced() {
    let fixture = Fixture::new();
    fixture.replace(
        "project.yaml",
        "name: Bash hello world",
        "name: Bash hello world\nsettings:\n  test: {timeout_seconds: 150}",
    );
    fixture.replace("definition/assessment.yaml","name: Bash division activity","name: Bash division activity\ninclude: [{path: shared.yaml}]\nsettings:\n  test: {timeout_seconds: 200}");
    fs::write(
        fixture.root.join("definition/shared.yaml"),
        "settings:\n  test: {timeout_seconds: 180}\n",
    )
    .unwrap();
    let plan = fixture.compile().unwrap();
    assert_eq!(plan.plan.nodes[2].settings.timeout_seconds, 200);
    let origins = &plan.plan.nodes[2].origins;
    assert_eq!(
        origins["timeout_seconds"],
        Path::new("definition/assessment.yaml")
    );
    assert_eq!(origins["retries"], Path::new("<system>/defaults.yaml"));
    fixture.replace("definition/shared.yaml", "180", "!custom 180");
    assert!(fixture.compile().unwrap_err().contains("tags"));
}

#[test]
fn discovery_group_selection_and_composition_reject_ambiguity() {
    let fixture = Fixture::new();
    let nested = fixture.root.join("definition");
    assert_eq!(
        compile(&nested, false, None, &[], &fixture.install)
            .unwrap()
            .digest(),
        fixture.compile().unwrap().digest()
    );
    fs::create_dir_all(fixture.root.join("instances/other")).unwrap();
    fs::write(
        fixture.root.join("instances/other/instance.yaml"),
        "malformed: [",
    )
    .unwrap();
    assert!(fixture.compile().unwrap_err().contains("--group"));
    assert!(compile(&fixture.root, true, Some("demo"), &[], &fixture.install).is_ok());
    fs::write(nested.join("project.yaml"), "schema_version: wrong").unwrap();
    assert!(
        compile(&nested, false, Some("demo"), &[], &fixture.install)
            .unwrap_err()
            .contains("schema_version")
    );
}

#[test]
fn aliases_duplicate_keys_cycles_and_unknown_fields_are_rejected() {
    for content in [
        "name: &label Example\nproject_id: *label\n",
        "name: One\nname: Two\n",
        "include: [{path: loop.yaml}]\n",
        "settings: {runtime: {storage_root: /tmp}}\n",
    ] {
        let fixture = Fixture::new();
        fs::write(
            fixture.root.join("loop.yaml"),
            "include: [{path: loop.yaml}]",
        )
        .unwrap();
        fs::write(
            fixture.root.join("project.yaml"),
            format!("schema_version: thot.project/v1\nproject_id: fixture\n{content}"),
        )
        .unwrap();
        assert!(fixture.compile().is_err(), "{content}");
    }
}

/// Verify catalogs reject unsupported versions, duplicate IDs, wrong builds, and capabilities.
#[test]
fn catalog_versions_duplicates_builds_and_capabilities_are_checked() {
    for alteration in ["version", "duplicate", "build", "capability"] {
        let fixture = Fixture::new();
        let path = fixture.install.catalog.join("tests.json");
        let mut catalog: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        match alteration {
            "version" => catalog["schema_version"] = json!(2),
            "duplicate" => {
                let first = catalog["entries"][0].clone();
                catalog["entries"].as_array_mut().unwrap().push(first);
            }
            "build" => {
                let path = fixture.install.catalog.join("platforms.json");
                let mut platforms: serde_json::Value =
                    serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                platforms["entries"][0]["agent"]["build"] = json!("stale-build");
                fs::write(path, platforms.to_string()).unwrap();
            }
            _ => {
                catalog["entries"][0]["implementations"]["kvm-alpine"]["capability"] =
                    json!("unsupported/v1")
            }
        }
        fs::write(path, catalog.to_string()).unwrap();
        assert!(fixture.compile().is_err(), "{alteration}");
    }
}

/// Keep unassigned rows out of execution, while allowing a student to receive
/// distinct logical deliveries in separate rows after manual review.
#[test]
fn freezes_only_assigned_resources_and_allows_distinct_roles_per_student() {
    let fixture = Fixture::new();
    let instance = fixture.root.join("instances/demo/instance.yaml");
    let assignment_yaml = fs::read_to_string(&instance).unwrap();
    fixture.replace(
        "definition/assessment.yaml",
        "deliveries:",
        "deliveries:\n  pdf: {kind: file, required: false}",
    );
    let pdf = "  - student_id: student-01\n    resources:\n      pdf: {source: submissions, locator: 'file:worksheet.pdf'}\n";
    let blank = "  - student_id:\n    resources:\n      '': {source: submissions, locator: 'file:unclassified.txt'}\n";
    let blank_ova = "  - student_id: ''\n    resources:\n      script: {source: submissions, locator: 'file:alternate.sh'}\n";
    fs::write(
        &instance,
        format!("{assignment_yaml}{pdf}{blank}{blank_ova}"),
    )
    .unwrap();
    let frozen = serde_json::to_value(fixture.compile().unwrap()).unwrap();
    let assignments = &frozen["plan"]["students"][0]["assignments"];
    assert_eq!(assignments["pdf"]["locator"], "file:worksheet.pdf");
    assert_eq!(
        assignments["script"]["locator"],
        "file:student-01/divide.sh"
    );
    assert_eq!(assignments.as_object().unwrap().len(), 2);

    fs::write(&instance, format!("{assignment_yaml}{pdf}{pdf}")).unwrap();
    assert!(
        fixture
            .compile()
            .unwrap_err()
            .contains("already has an assignment for")
    );
}

#[test]
fn external_reference_compiles_and_encodes_the_documented_arguments() {
    let fixture = Fixture::new();
    let executable = fixture.root.join("definition/extern/summary");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    let host_marker = fixture.root.join("must-not-run-during-validation");
    fs::write(
        &executable,
        format!(
            "#!/bin/sh\nprintf executed > '{}'\nexit 0\n",
            host_marker.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();

    let assessment = fixture.root.join("definition/assessment.yaml");
    let source = fs::read_to_string(&assessment).unwrap().replace(
        "checks:\n",
        r#"      - id: count-lines
        test: extern/summary
        requires: [transfer-script]
        flags: [h, c]
        parameters:
          input: {delivery: script}
          min_lines: 2
          label: ["Part A", "-draft"]
          strict: false
        timeout_seconds: 15
extern:
  summary:
    path: definition/extern/summary
    flags: [h, c]
    parameters:
      input: {kind: file, required: true}
      label: {kind: text, cardinality: many}
      min_lines: {kind: integer, minimum: 0}
      strict: {kind: boolean}
    outputs:
      report: {path: report.txt, required: true}
checks:
"#,
    );
    fs::write(&assessment, &source).unwrap();
    let compiled = fixture.compile().unwrap();
    assert!(
        !host_marker.exists(),
        "validation executed a project payload on the host"
    );
    let frozen = serde_json::to_value(&compiled).unwrap();
    let typed = FrozenPlan::read(&frozen["plan"]).unwrap();
    fs::write(&executable, b"changed after compilation").unwrap();
    let staged = fixture.root.join("staged");
    compiled.stage_files(&staged).unwrap();
    crate::recovery::verify_tools(&typed, fixture.catalog(), &staged).unwrap();
    let plan = &frozen["plan"];
    let node = plan["nodes"].as_array().unwrap().last().unwrap();
    assert_eq!(
        node["parameters"]["input"],
        json!({"file_delivery":"script"})
    );
    assert!(require_dispatchable_interfaces(&typed).is_ok());
    crate::recovery::verify_tools(&typed, fixture.catalog(), &staged).unwrap();
    let parameters = json!({
        "input":"/work/answer file","label":["Part A","-draft"],"min_lines":2,"strict":false
    });
    let args = crate::execution::standalone_arguments(
        &typed.operations["extern/summary"],
        &typed.nodes.last().unwrap().flags,
        parameters.as_object().unwrap(),
        &Default::default(),
        Some("/run/thot/outputs/attempts/run-student-01-count-lines-1"),
        &thot_core::guest_folders::GuestFolders::default(),
    )
    .unwrap();
    assert_eq!(
        args,
        [
            "-h",
            "-c",
            "--input",
            "/work/answer file",
            "--label",
            "Part A",
            "--label",
            "-draft",
            "--min_lines",
            "2",
            "--strict",
            "false",
            "--output_dir",
            "/run/thot/outputs/attempts/run-student-01-count-lines-1"
        ]
    );
    let digest = execution_plan_digest(&frozen).unwrap();
    for (field, replacement) in [
        ("/plan/nodes/5/flags", json!(["c", "h"])),
        (
            "/plan/operations/extern~1summary/interface",
            json!("multi_v1"),
        ),
        (
            "/plan/operations/extern~1summary/project_executable",
            json!({"file":"files/extern/summary","sha256":"0".repeat(64),"bytes":1}),
        ),
    ] {
        let mut changed = frozen.clone();
        *changed.pointer_mut(field).unwrap() = replacement;
        assert_ne!(execution_plan_digest(&changed).unwrap(), digest);
        let typed = FrozenPlan::read(&changed["plan"]).unwrap();
        if field.ends_with("project_executable") || field.ends_with("interface") {
            assert!(crate::recovery::verify_tools(&typed, fixture.catalog(), &staged).is_err());
        }
    }

    for flags in ["[h, h]", "[-h]", "[hc]", "[7]", "[x]"] {
        fs::write(
            &assessment,
            source.replacen("flags: [h, c]", &format!("flags: {flags}"), 1),
        )
        .unwrap();
        assert!(
            fixture.compile().unwrap_err().contains("flag")
                || fixture.compile().unwrap_err().contains("switch")
        );
    }
}

#[test]
fn external_directory_delivery_is_a_checked_predecessor_and_uses_its_guest_directory() {
    let fixture = Fixture::new();
    let executable = fixture.root.join("definition/extern/read-tree.sh");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    let tree = fixture
        .root
        .join("instances/demo/deliveries/student-01/tree");
    fs::create_dir_all(&tree).unwrap();
    fs::write(tree.join("input.txt"), b"synthetic\n").unwrap();

    let assessment = fixture.root.join("definition/assessment.yaml");
    let source = fs::read_to_string(&assessment).unwrap().replace(
        "deliveries:\n  script: {kind: file}",
        "deliveries:\n  script: {kind: file}\n  tree: {kind: directory}",
    );
    let source = source.replace(
        "      - id: transfer-script\n",
        r#"      - id: acquire-tree
        test: delivery/acquire
        parameters: {delivery: tree}
      - id: transfer-tree
        test: delivery/transfer
        requires: [{delivery: tree}]
        parameters: {delivery: tree}
      - id: inspect-tree
        test: extern/tree-reader
        requires: [transfer-tree]
        parameters: {input: {delivery: tree}, label: "a folder"}
      - id: transfer-script
"#,
    );
    let source = source.replace(
        "checks:\n",
        r#"extern:
  tree-reader:
    path: definition/extern/read-tree.sh
    parameters:
      input: {kind: directory, required: true}
      label: {kind: text}
checks:
"#,
    );
    fs::write(&assessment, source).unwrap();
    let instance = fixture.root.join("instances/demo/instance.yaml");
    let mut assignment = fs::read_to_string(&instance).unwrap();
    assignment.push_str(
        "\n  - student_id: student-01\n    resources: {tree: {source: submissions, locator: 'file:student-01/tree'}}\n",
    );
    fs::write(instance, assignment).unwrap();

    let frozen = serde_json::to_value(fixture.compile().unwrap()).unwrap();
    let plan = &frozen["plan"];
    let node = plan["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == "inspect-tree")
        .unwrap();
    assert_eq!(
        node["parameters"]["input"],
        json!({"directory_delivery":"tree"})
    );
    assert_eq!(plan["deliveries"]["tree"]["kind"], "directory");
    assert_eq!(node["requires"], json!([{"test":"transfer-tree"}]));
    let dispatchable =
        |plan: &JsonValue| require_dispatchable_interfaces(&FrozenPlan::read(plan).unwrap());
    assert!(dispatchable(plan).is_ok());

    let mut shared_input = plan.clone();
    shared_input["settings"]["platform"]["input_mode"] = json!("share");
    assert!(
        dispatchable(&shared_input)
            .unwrap_err()
            .contains("transfer input mode")
    );

    let mut drive_source = plan.clone();
    let source = drive_source["students"][0]["assignments"]["tree"]["source"]
        .as_str()
        .unwrap()
        .to_owned();
    drive_source["sources"][&source] =
        json!({"kind":"gdrive", "folder_url":"https://drive.google.com/drive/folders/example"});
    assert!(
        dispatchable(&drive_source)
            .unwrap_err()
            .contains("local source")
    );

    let mut wrong_parameter_kind = plan.clone();
    wrong_parameter_kind["operations"]["extern/tree-reader"]["parameters"]["input"]["kind"] =
        json!("file");
    assert!(
        dispatchable(&wrong_parameter_kind)
            .unwrap_err()
            .contains("operation directory parameter")
    );

    let mut unused_directory = plan.clone();
    unused_directory["deliveries"]["unused-tree"] = json!({"kind":"directory", "required":false});
    assert!(dispatchable(&unused_directory).is_ok());

    let args = crate::execution::standalone_arguments(
        &FrozenPlan::read(plan).unwrap().operations["extern/tree-reader"],
        &[],
        &json!({"input":"/work/.thot/inputs/tree","label":"a folder"})
            .as_object()
            .unwrap()
            .clone(),
        &Default::default(),
        None,
        &thot_core::guest_folders::GuestFolders::default(),
    )
    .unwrap();
    assert_eq!(
        args,
        ["--input", "/work/.thot/inputs/tree", "--label", "a folder"]
    );
}

#[test]
fn standalone_registry_covers_the_baselines_and_keeps_fixture_contracts() {
    use thot_core::sandbox_contracts::planning::{standalone_contracts, validate_parameter};
    let contracts = standalone_contracts().unwrap();
    assert_eq!(contracts.len(), 28);
    for contract in contracts.values() {
        for (name, spec) in &contract.parameters {
            thot_core::on_demand::standalone::validate_parameter_name(name).unwrap();
            validate_parameter(spec).unwrap();
        }
        if !contract.output_specs.is_empty() {
            thot_core::native_test::validate_output_specs(&contract.output_specs).unwrap();
        }
    }
    assert_eq!(
        contracts["bash/run"].parameters["args"].cardinality,
        thot_core::sandbox_contracts::planning::Cardinality::Many
    );
    assert!(
        contracts["libvirt/boot_capture"]
            .output_specs
            .iter()
            .any(|output| output.required)
    );
    assert!(contracts["rest/request_from_result"].parameters["result_value"].required);
}

#[test]
fn standalone_argv_keeps_empty_utf8_and_structured_values() {
    use thot_core::on_demand::standalone::{Interface, argv};
    let args = argv(
        Interface::MultiV1,
        "fixture/probe",
        &[],
        BTreeMap::from([
            ("empty_list", (&json!([]), true)),
            ("empty_value", (&json!(""), false)),
            ("structured", (&json!({"values": ["ç", false]}), false)),
        ]),
        Some("/work/output dir"),
    )
    .unwrap();
    assert_eq!(
        args,
        [
            "fixture/probe",
            "--empty_value",
            "",
            "--structured",
            r#"{"values":["ç",false]}"#,
            "--output_dir",
            "/work/output dir"
        ]
    );
}

#[test]
fn standalone_catalog_resolves_schema_fixtures_before_building_nodes() {
    let fixture = Fixture::new();
    let catalog_dir = &fixture.install.catalog;
    let read = |name| -> JsonValue {
        serde_json::from_slice(&fs::read(catalog_dir.join(name)).unwrap()).unwrap()
    };
    let write = |name, value: &JsonValue| {
        fs::write(catalog_dir.join(name), serde_json::to_vec(value).unwrap()).unwrap();
    };
    let mut platforms = read("platforms.json");
    for platform in platforms["entries"].as_array_mut().unwrap() {
        platform["capabilities"]
            .as_array_mut()
            .unwrap()
            .push(json!("module.standalone-cli/v1"));
    }
    write("platforms.json", &platforms);
    let mut tests = read("tests.json");
    let entries = tests["entries"].as_array_mut().unwrap();
    entries.retain(|entry| entry["id"] != "bash/run");
    let registry = thot_core::sandbox_contracts::planning::standalone_contracts().unwrap();
    for (id, provider) in [
        ("bash/run", "kvm-alpine"),
        ("rest/request_from_result", "kvm-alpine"),
        ("libvirt/boot_capture", "kvm-debian"),
    ] {
        let contract = &registry[id];
        let executable = catalog_dir.join(&contract.package);
        fs::write(&executable, b"schema fixture").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        entries.push(json!({
            "id": id, "interface": contract.interface,
            "parameters": contract.parameters, "flags": contract.flags,
            "outputs": {"exit_code":"integer", "stdout":"bytes", "stderr":"bytes"},
            "output_specs": contract.output_specs, "risks": contract.risks,
            "packages": contract.packages, "incompatible": contract.incompatible,
            "notes": contract.notes,
            "implementations": {provider: {
                "implementation":"native", "capability":contract.capability, "abi":1,
                "binary":{"package":contract.package, "build":env!("CARGO_PKG_VERSION"),
                    "sha256":format!("{:x}", Sha256::digest(b"schema fixture"))}
            }}
        }));
    }
    write("tests.json", &tests);

    let assessment = fixture.root.join("definition/assessment.yaml");
    let source = fs::read_to_string(&assessment)
        .unwrap()
        .replace(
            "network: {student_tests: deny}",
            "network: {student_tests: allow, default: lab}",
        )
        .replace(
            "checks:\n",
            r#"      - id: dependent
        test: rest/request_from_result
        parameters:
          base_url: "http://example.invalid"
          path: /items
          result_value: {from_result: {test: divide, field: "$.stdout", jsonpath: "$.id"}}
checks:
"#,
        );
    fs::write(&assessment, &source).unwrap();
    let compiled = fixture.compile().unwrap();
    let plan = serde_json::to_value(compiled).unwrap();
    assert_eq!(
        plan["plan"]["operations"]["bash/run"]["interface"],
        "single_v1"
    );
    assert_eq!(
        plan["plan"]["nodes"][5]["parameters"]["result_value"]["from_result"]["test"],
        "divide"
    );
    for (from, to, expected) in [
        ("$.id\"}}", "$.id\", on_missing: skip}}", "delete this line"),
        (
            "{test: divide,",
            "{test: dependent,",
            "must be an earlier test",
        ),
    ] {
        fs::write(&assessment, source.replace(from, to)).unwrap();
        let error = fixture.compile().unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
    fs::write(&assessment, &source).unwrap();
    assert_eq!(
        plan["plan"]["nodes"][5]["parameters"]["method"],
        json!({"text":["GET"]})
    );
    let catalog = InstallationCatalog::load(catalog_dir).unwrap();
    let boot = catalog
        .resolve_operation("libvirt/boot_capture", ProviderKind::KvmDebian)
        .unwrap();
    let parameters = json!({"boot_capture":true, "name":"demo vm"});
    let args = crate::execution::standalone_arguments(
        &boot,
        &[],
        parameters.as_object().unwrap(),
        &Default::default(),
        Some("/work/output"),
        &thot_core::guest_folders::GuestFolders::default(),
    )
    .unwrap();
    assert_eq!(
        args,
        [
            "libvirt/boot_capture",
            "--boot_capture",
            "true",
            "--name",
            "demo vm",
            "--output_dir",
            "/work/output"
        ]
    );
}

#[test]
fn activity_properties_compile_unchanged_with_deferred_rest_inputs() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.join("definition/extern")).unwrap();
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for file in [
        "project.yaml",
        "definition/assessment.yaml",
        "definition/extern/check-amounts",
        "definition/extern/read-catalogue",
        "instances/demo/instance.yaml",
    ] {
        fs::copy(
            repository.join("examples/handtime").join(file),
            fixture.root.join(file),
        )
        .unwrap();
    }
    let instance = fixture.root.join("instances/demo/instance.yaml");
    let source = fs::read_to_string(&instance).unwrap().replace(
        "web_url: https://shop-01.example.invalid",
        "web_url: 'https://shop-01.example.invalid/'\n    base_url: 'not an origin/  '\n    Arbitrary name: '  preserved exactly  '",
    );
    fs::write(instance, source).unwrap();
    let registry = thot_core::sandbox_contracts::planning::standalone_contracts().unwrap();
    let mut tests: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.install.catalog.join("tests.json")).unwrap())
            .unwrap();
    let mut platforms: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.install.catalog.join("platforms.json")).unwrap())
            .unwrap();
    let capabilities = platforms["entries"][0]["capabilities"]
        .as_array_mut()
        .unwrap();
    capabilities.push(json!("module.standalone-cli/v1"));
    capabilities.push(json!("network.http-request/v1"));
    for operation in [
        "http/collect",
        "rest/collect",
        "rest/request",
        "rest/request_from_result",
    ] {
        let contract = &registry[operation];
        let package = contract.package.as_str();
        fs::write(
            fixture.install.catalog.join(package),
            b"fixture standalone module",
        )
        .unwrap();
        fs::set_permissions(
            fixture.install.catalog.join(package),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let digest = format!("{:x}", Sha256::digest(b"fixture standalone module"));
        tests["entries"].as_array_mut().unwrap().push(json!({
            "id":operation,
            "interface":contract.interface,
            "parameters":contract.parameters,
            "output_specs":contract.output_specs,
            "outputs":{"exit_code":"integer","stdout":"bytes","stderr":"bytes"},
            "risks":contract.risks,
            "implementations":{"kvm-alpine":{
                "implementation":"native","capability":contract.capability,"abi":1,
                "binary":{"package":package,"build":env!("CARGO_PKG_VERSION"),"sha256":digest}
            }}
        }));
    }
    fs::write(
        fixture.install.catalog.join("tests.json"),
        serde_json::to_vec(&tests).unwrap(),
    )
    .unwrap();
    fs::write(
        fixture.install.catalog.join("platforms.json"),
        serde_json::to_vec(&platforms).unwrap(),
    )
    .unwrap();

    let plan = serde_json::to_value(fixture.compile().unwrap()).unwrap();
    assert_eq!(plan["plan"]["nodes"].as_array().unwrap().len(), 37);
    assert_eq!(
        plan["plan"]["evaluation"]["checks"]
            .as_object()
            .unwrap()
            .len(),
        38
    );
    assert_eq!(
        plan["plan"]["students"][0]["properties"]["web_url"],
        "https://shop-01.example.invalid/"
    );
    assert_eq!(
        plan["plan"]["students"][0]["properties"]["base_url"],
        "not an origin/  "
    );
    assert_eq!(
        plan["plan"]["students"][0]["properties"]["Arbitrary name"],
        "  preserved exactly  "
    );
    assert_eq!(
        plan["plan"]["nodes"][0]["parameters"]["base_url"],
        json!({"student_property":"web_url"})
    );
    let detail = plan["plan"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == "product-detail")
        .unwrap();
    assert_eq!(
        detail["parameters"]["result_value"]["from_result"]["jsonpath"],
        "$.id"
    );
    for file in [
        "project.yaml",
        "definition/assessment.yaml",
        "instances/demo/instance.yaml",
    ] {
        fs::copy(
            repository.join("examples/roombook").join(file),
            fixture.root.join(file),
        )
        .unwrap();
    }
    let plan = fixture.compile().unwrap().saved().unwrap().plan;
    let counts = plan
        .students
        .iter()
        .map(|student| {
            plan.nodes
                .iter()
                .filter(|node| {
                    crate::execution::student_bindings(
                        &node.parameters,
                        plan.operation(node).unwrap(),
                        student,
                    )
                    .is_ok()
                })
                .count()
        })
        .collect::<Vec<_>>();
    assert_eq!(counts, vec![16; plan.students.len()]);
}

#[test]
fn removed_student_timeout_is_rejected_with_its_location() {
    let line = "student_timeout_seconds: 600";
    for (from, to, location) in [
        (
            "    profile: alpine",
            format!("    profile: alpine\n    {line}"),
            "definition/assessment.yaml: platforms[0].student_timeout_seconds",
        ),
        (
            "      network: {student_tests: deny}",
            format!("      network: {{student_tests: deny}}\n      {line}"),
            "definition/assessment.yaml: platforms[0].platform.student_timeout_seconds",
        ),
        (
            "deliveries:",
            format!("settings: {{platform: {{{line}}}}}\ndeliveries:"),
            "definition/assessment.yaml: settings.platform.student_timeout_seconds",
        ),
    ] {
        let fixture = Fixture::new();
        fixture.replace("definition/assessment.yaml", from, &to);
        let error = fixture.compile().unwrap_err();
        assert!(error.contains(location), "{error}");
        assert!(error.contains("delete this line"), "{error}");
    }
}

#[test]
fn longest_time_includes_vm_start_and_retries() {
    let fixture = Fixture::new();
    let boot = 180;
    // Five tests with the 90 seconds of the Alpine profile, without retries.
    assert_eq!(
        fixture.compile().unwrap().longest_student_time(),
        Duration::from_secs(5 * (boot + 90))
    );
    fixture.replace(
        "definition/assessment.yaml",
        "      - id: divide\n",
        "      - id: divide\n        retries: 2\n        timeout_seconds: 100\n",
    );
    assert_eq!(
        fixture.compile().unwrap().longest_student_time(),
        Duration::from_secs(4 * (boot + 90) + 3 * (boot + 100))
    );
}

#[test]
fn selected_students_are_frozen_in_roster_order() {
    let fixture = Fixture::new();
    let select = |ids: &[&str]| {
        let ids = ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        prepare_run(&fixture.root, true, None, &ids, &fixture.install)
    };
    let plan = select(&["student-04", "student-02"]).unwrap();
    assert_eq!(plan.plan.selection, ["student-02", "student-04"]);
    assert_eq!(plan.student_count(), 2);
    assert_eq!(
        plan.digest(),
        select(&["student-02", "student-04"]).unwrap().digest()
    );
    assert_ne!(plan.digest(), fixture.compile().unwrap().digest());
    assert!(
        serde_json::to_value(fixture.compile().unwrap()).unwrap()["plan"]
            .get("selection")
            .is_none()
    );
    assert!(
        select(&["student-02", "student-02"])
            .unwrap_err()
            .contains("more than once")
    );
}

#[test]
fn unknown_student_is_rejected_before_a_run_is_created() {
    let fixture = Fixture::new();
    let error = prepare_run(
        &fixture.root,
        true,
        None,
        &["student-99".to_owned()],
        &fixture.install,
    )
    .unwrap_err();
    assert_eq!(error, "student \"student-99\" is not in the roster");
    assert!(!fixture.root.join("runs").exists());
}

#[test]
fn reevaluation_keeps_the_student_selection() {
    let fixture = Fixture::new();
    let frozen = prepare_run(
        &fixture.root,
        true,
        None,
        &["student-03".to_owned()],
        &fixture.install,
    )
    .unwrap()
    .saved()
    .unwrap();
    let candidate =
        prepare_reevaluation(&fixture.root, true, None, &fixture.install, &frozen).unwrap();
    let candidate = serde_json::to_value(candidate).unwrap();
    assert_eq!(
        candidate["plan"]["students"],
        frozen.document()["plan"]["students"]
    );
}

#[test]
fn output_filters_are_frozen_and_checked() {
    let compile = |lines: &str| {
        let fixture = Fixture::new();
        fixture.replace(
            "definition/assessment.yaml",
            "- id: divide\n",
            &format!("- id: divide\n        {lines}\n"),
        );
        fixture
            .compile()
            .map(|plan| serde_json::to_value(plan).unwrap()["plan"]["nodes"].clone())
    };
    let nodes = compile(
        "stdout_jsonpath: \"$.items[?@.id == 1].name\"\n        stderr_grep: ^Error\n        stdout_max_bytes: 2048",
    )
    .unwrap();
    let nodes = nodes.as_array().unwrap();
    let node = nodes.iter().find(|node| node["id"] == "divide").unwrap();
    assert_eq!(node["stdout_jsonpath"], "$.items[?@.id == 1].name");
    assert_eq!(node["stderr_grep"], "^Error");
    assert!(node.get("stdout_grep").is_none());
    assert_eq!(node["settings"]["stdout_max_bytes"], 2048);
    assert_eq!(node["settings"]["stderr_max_bytes"], 1024);

    for (line, reason) in [
        ("stdout_grep: '('", "stdout_grep: regex parse error"),
        ("stderr_jsonpath: name", "stderr_jsonpath: invalid JSONPath"),
        ("stdout_max_bytes: 0", "expected an integer in 1..=1048576"),
        (
            "filter_grep: a",
            "filter_grep: this property is now called stdout_grep",
        ),
        (
            "filter_jsonpath: $.a",
            "this property is now called stdout_jsonpath",
        ),
    ] {
        let error = compile(line).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
}
