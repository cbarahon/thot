use super::*;
use serde_json::json;
use std::fs;
use std::os::unix::fs::PermissionsExt;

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
        for package in ["thot", "thot-alpine-agent", "thot-test-bash", "thot-engine"] {
            fs::write(install.catalog.join(package), b"test executable").unwrap();
            fs::set_permissions(
                install.catalog.join(package),
                fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        let binary = |package| json!({"package":package,"build":env!("CARGO_PKG_VERSION"),"sha256":format!("{:x}",Sha256::digest(b"test executable"))});
        let mut operations = Vec::new();
        for name in ["delivery/acquire", "delivery/transfer", "bash/run"] {
            let native = name == "bash/run";
            operations.push(json!({
                "id":name,"implementation":if native {"native"} else {"engine"},
                "platform":"kvm-alpine","abi":1,
                "capability":if native {"module.native-args-context/v1".to_owned()} else {format!("{}/v1",name.replace('/',"."))},
                "binary":binary(if native {"thot-test-bash"} else {"thot"}),
                "parameters":if native {json!({
                    "script":{"kind":"file","cardinality":"one","required":true},
                    "args":{"kind":"text","cardinality":"many","required":true}
                })} else {json!({"delivery":{"kind":"delivery_id","cardinality":"one","required":true}})},
                "outputs":if native {json!({"stdout":"bytes","stderr":"bytes","exit_code":"integer"})}
                    else if name.ends_with("acquire") {json!({"availability":"delivery"})} else {json!({"staged_file":"file"})},
                "risks":[]
            }));
        }
        fs::write(
            install.catalog.join("tests.json"),
            json!({"schema_version":1,"entries":operations}).to_string(),
        )
        .unwrap();
        fs::write(install.catalog.join("platforms.json"), json!({"schema_version":1,"entries":[{
            "id":"kvm-alpine","provider":binary("thot"),"agent":binary("thot-alpine-agent"),"engine":binary("thot-engine"),
            "capabilities":["delivery.acquire/v1","delivery.transfer/v1","module.native-args-context/v1"],"risks":[]
        }]}).to_string()).unwrap();
        Self { root, install }
    }
    pub(crate) fn compile(&self) -> Result<CompiledPlan> {
        compile(&self.root, true, None, &self.install)
    }
    fn replace(&self, file: &str, from: &str, to: &str) {
        let path = self.root.join(file);
        fs::write(&path, fs::read_to_string(&path).unwrap().replace(from, to)).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn offline_and_startup_freeze_identical_plans_without_input_digests() {
    let fixture = Fixture::new();
    let offline = fixture.compile().unwrap();
    let startup = prepare_run(&fixture.root, true, None, &fixture.install).unwrap();
    assert_eq!(offline.digest(), startup.digest());
    assert_eq!(offline.node_count(), 5);
    assert_eq!(offline.student_count(), 5);
    assert!(offline.plan.students.len() == 5);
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
    assert_eq!(
        plan.plan.nodes[2].settings["timeout_seconds"].as_u64(),
        Some(200)
    );
    assert!(plan.plan.nodes[2].origins["timeout_seconds"].ends_with("definition/assessment.yaml"));
    fixture.replace("definition/shared.yaml", "180", "!custom 180");
    assert!(fixture.compile().unwrap_err().contains("tags"));
}

#[test]
fn discovery_group_selection_and_composition_reject_ambiguity() {
    let fixture = Fixture::new();
    let nested = fixture.root.join("definition");
    assert_eq!(
        compile(&nested, false, None, &fixture.install)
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
    assert!(compile(&fixture.root, true, Some("demo"), &fixture.install).is_ok());
    fs::write(nested.join("project.yaml"), "schema_version: wrong").unwrap();
    assert!(
        compile(&nested, false, Some("demo"), &fixture.install)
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

#[test]
fn catalog_versions_duplicates_and_capabilities_are_checked() {
    for alteration in ["version", "duplicate", "capability"] {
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
            _ => catalog["entries"][0]["capability"] = json!("unsupported/v1"),
        }
        fs::write(path, catalog.to_string()).unwrap();
        assert!(fixture.compile().is_err(), "{alteration}");
    }
}
