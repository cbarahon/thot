//! Exercise Thot report commands against a saved run with no engine or live project inputs.
//! Author: Codex; created and last edited 2026-12-15.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thot_core::run_files::{
    RUN_PLAN_SCHEMA, STATUS_SCHEMA, evaluation_plan_snapshot, execution_plan_digest,
};

const RUN_ID: &str = "run_20261215_123456_001";
const DATE: &str = "2026-12-15T12:34:56Z";

struct Fixture(PathBuf);

impl Drop for Fixture {
    /// Remove the temporary project created for this test.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Fixture {
    /// Create a saved run with one student, a retry, an artifact, and two grade outcomes.
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("thot-reporting-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let fixture = Self(root);
        fs::write(
            fixture.0.join("project.yaml"),
            "schema_version: thot.project/v1\n",
        )
        .unwrap();
        fs::create_dir_all(fixture.0.join("inside")).unwrap();
        fs::create_dir_all(fixture.0.join("definition")).unwrap();
        fs::write(fixture.0.join("definition/assessment.yaml"), "broken: [").unwrap();
        let definition = json!({
            "name": "Frozen activity",
            "checks": {"layout": {"description": "Check partition layout", "tests": ["inventory"]}},
            "rubrics": {"disk": {}},
            "grades": {"automated": {}, "reviewed": {}}
        });
        let rules = json!({
            "checks": {"layout": {"tests": ["inventory"], "predicate": {"exit_code": {"equals": 0}}}},
            "marks": {},
            "rubrics": {"disk": {"calculation": "weighted_sum", "scale": 8, "criteria": [{"input": "layout", "weight": 6}]}},
            "grades": {
                "automated": {"calculation": "weighted_avg", "rubrics": ["disk"], "weights": [1], "scale": 10},
                "reviewed": {"calculation": "weighted_avg", "rubrics": ["disk"], "weights": [1], "scale": 10}
            }
        });
        let plan = json!({
            "project_id": "demo", "project_name": "Frozen project",
            "snapshots": {"assessment": definition}, "evaluation": rules,
            "nodes": [{"id": "inventory", "name": "Inventory", "operation": "vm/inventory", "settings": {"timeout_seconds": 30}}]
        });
        let mut frozen = json!({"plan": plan});
        let evaluation = evaluation_plan_snapshot(&frozen).unwrap();
        frozen["schema_version"] = json!(RUN_PLAN_SCHEMA);
        let execution_digest = execution_plan_digest(&frozen).unwrap();
        frozen["digest"] = json!(execution_digest);
        let run = fixture.run();
        write_yaml(
            &run.join("status.yaml"),
            &json!({
                "schema_version": STATUS_SCHEMA, "run_id": RUN_ID,
                "state": "completed", "updated_at": "2026-12-15T12:35:00Z",
            }),
        );
        write_yaml(&run.join("snapshots/effective-plan.yaml"), &frozen);
        write_yaml(
            &run.join("snapshots/evaluation-plan.yaml"),
            &serde_json::to_value(&evaluation).unwrap(),
        );
        let stdout = stream(
            &run,
            "id-s01/id-inventory/attempt-2/stdout",
            b"captured evidence",
        );
        let stderr = stream(&run, "id-s01/id-inventory/attempt-2/stderr", b"");
        let artifact = stream(
            &run,
            "id-s01/id-inventory/id-log.attempt-2.txt",
            b"saved artifact",
        );
        let mut result = json!({
            "schema_version": "thot.evaluation/v1", "student_id": "s01",
            "checks": {"layout": {"state": "resolved", "value": 1.0}},
            "rubrics": {"disk": {"state": "resolved", "value": 6.0, "scale": 8}},
            "grades": {
                "automated": {"state": "resolved", "value": 7.5, "scale": 10},
                "reviewed": {"state": "pending", "value": null, "scale": 10}
            }
        });
        result["execution_plan_digest"] = json!(execution_digest);
        result["evaluation_plan_digest"] = json!(evaluation.digest);
        let student = json!({
            "schema_version": "thot.expedient/v1", "student_id": "s01", "name": "A, Student", "email": "s01@example.test",
            "assignment": {"ova": {"source": "local", "locator": "file:submission.ova"}},
            "tests": {"inventory": [
                {"number": 1, "started_at": DATE, "finished_at": DATE, "outcome": "timed_out", "exit_code": 124,
                 "stdout": stdout, "stderr": stderr},
                {"number": 2, "started_at": DATE, "finished_at": "2026-12-15T12:34:58Z", "outcome": "completed", "exit_code": 0,
                 "stdout": stdout, "stderr": stderr, "artifacts": [{"role": "log", "source_path": "result.txt", "stream": artifact}]}
            ]}, "evaluation": result,
        });
        write_yaml(
            &run.join("s01.yaml"),
            &json!({"student": {"student_id": "s01"}, "tests": [{
                "id": "inventory", "stdout": "id-s01/id-inventory/stdout",
                "stderr": "id-s01/id-inventory/stderr"
            }]}),
        );
        write_yaml(&run.join("id-s01/runtime.yaml"), &student);
        fixture
    }

    /// Return the fixture run directory.
    fn run(&self) -> PathBuf {
        self.0.join("runs").join(RUN_ID)
    }

    /// Execute the standalone reporting tool from a nested project directory with `args`.
    fn report(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_thot-reporting"))
            .current_dir(self.0.join("inside"))
            .args(args)
            .output()
            .unwrap()
    }

    /// Parse the successful JSON report selected by `args`.
    fn json(&self, args: &[&str]) -> Value {
        let output = self.report(args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

#[test]
fn pdf_report_contains_referenced_output() {
    let fixture = Fixture::new();
    let output = fixture.report(&["grades", "--all", "--output-dir", "outputs"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let pdf = fs::read(fixture.0.join("inside/outputs/students/s01.pdf")).unwrap();
    assert!(String::from_utf8_lossy(&pdf).contains("captured evidence"));
}

/// Write one fixture `value` as YAML at `path`.
fn write_yaml(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_yaml::to_string(value).unwrap()).unwrap();
}

/// Write fixture evidence `bytes` to `path` relative to `run` and return its descriptor.
fn stream(run: &Path, path: &str, bytes: &[u8]) -> Value {
    fs::create_dir_all(run.join(path).parent().unwrap()).unwrap();
    fs::write(run.join(path), bytes).unwrap();
    json!({"path": path, "bytes": bytes.len(), "sha256": hex(bytes)})
}

/// Return the lowercase SHA-256 digest of `bytes`.
fn hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Verify the report formats, resolved and pending scores, and the PDF/CSV bundle.
#[test]
fn renders_all_reports_from_one_saved_run() {
    let fixture = Fixture::new();
    let matrix = fixture.json(&["expedients", "--json"]);
    assert_eq!(fixture.json(&[RUN_ID, "--json"]), matrix);
    assert_eq!(
        matrix["expedient_x_test"]["rows"][0]["values"]["inventory"],
        "Ok"
    );
    assert_eq!(
        matrix["expedient_x_check"]["rows"][0]["values"]["layout"],
        "Ok"
    );
    assert_eq!(
        matrix["expedient_x_rubric"]["rows"][0]["values"]["disk"],
        "6"
    );
    assert_eq!(
        matrix["expedient_x_evaluation"]["rows"][0]["values"],
        json!({"automated": "7.5", "reviewed": ""})
    );
    let csv = fixture.report(&["expedients", "--csv"]);
    assert!(csv.status.success());
    assert!(
        String::from_utf8(csv.stdout)
            .unwrap()
            .contains("s01,submission.ova,7.5,\r\n")
    );
    let yaml = fixture.report(&["expedients", "--yaml"]);
    assert!(yaml.status.success());
    assert_eq!(
        serde_yaml::from_slice::<Value>(&yaml.stdout).unwrap(),
        matrix
    );

    assert_eq!(
        fixture.json(&["runs", "--json"])["runs"][0]["tests_finished"],
        1
    );
    assert_eq!(
        fixture.json(&["deliveries", "--json"])["deliveries"][0]["student_count"],
        1
    );
    assert_eq!(
        fixture.json(&["deliveries", "tests", "--json"])["deliveries"][0]["tests"]["inventory"],
        "pass"
    );
    assert_eq!(
        fixture.json(&["deliveries", "checks", "--json"])["deliveries"][0]["checks"]["layout"],
        "pass"
    );
    assert_eq!(
        fixture.json(&["test_stats", "--json"])["statistics"][0]["avg_duration_ms"],
        2000.0
    );
    assert_eq!(
        fixture.json(&["checks_stats", "--json"])["statistics"][0]["completed_successfully"],
        1
    );
    assert_eq!(
        fixture.json(&["rubric_stats", "--json"])["statistics"][0]["avg_score"],
        6.0
    );

    let output = fixture.report(&["grades", "--all", "--output-dir", "outputs"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let dir = fixture.0.join("inside/outputs");
    for (name, title) in [
        ("professor_grades.pdf", "Final grades by evaluation item"),
        ("students/s01.pdf", "Student progress report"),
    ] {
        let pdf = fs::read(dir.join(name)).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&pdf).contains(title));
    }
    assert_eq!(
        fs::read(dir.join("students/s01_artifacts/inventory/result.txt")).unwrap(),
        b"saved artifact"
    );
    let csv = fixture.report(&["grades", "--evaluation-items", "--csv"]);
    assert!(csv.status.success());
    assert_eq!(csv.stdout, fs::read(dir.join("moodle_grades.csv")).unwrap());
    assert_eq!(csv.stdout, b"student_name,student_external_id,student_email,automated,reviewed\r\n\"A, Student\",s01,s01@example.test,7.5,\r\n");
    assert!(!fixture.run().join("outputs").exists());
}

/// A run of an earlier version is refused with instructions and does not hide the others.
#[test]
fn older_run_format_is_refused_with_instructions() {
    let fixture = Fixture::new();
    let older = fixture.0.join("runs/run_20261214_123456_001");
    write_yaml(
        &older.join("status.yaml"),
        &json!({
            "schema_version": "thot.status/v1", "run_id": "run_20261214_123456_001",
            "project": fixture.0, "state": "completed", "updated_at": DATE,
        }),
    );
    let output = fixture.report(&["expedients", "run_20261214_123456_001"]);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    for expected in [
        "run_20261214_123456_001 was saved by another version of Thot",
        "Use the version of Thot that created it",
        "start a new run",
    ] {
        assert!(message.contains(expected), "{message}");
    }
    let output = fixture.report(&["runs", "--json"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Not listed: 1 run(s)"));
    let listed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(listed["runs"].as_array().unwrap().len(), 1);
}

/// Verify the switch to a newly committed evaluation.
#[test]
fn reports_the_replaced_evaluation() {
    let current = Fixture::new();
    let expected = current.json(&["expedients", "--json"]);
    fs::copy(
        current.run().join("s01.yaml"),
        current.run().join("id-s01.yaml"),
    )
    .unwrap();
    assert_eq!(current.json(&["expedients", "--json"]), expected);
    let runtime = current.run().join("id-s01/runtime.yaml");
    let mut record: Value = serde_yaml::from_slice(&fs::read(&runtime).unwrap()).unwrap();
    record["evaluation"]["evaluation_plan_digest"] = json!("stale");
    write_yaml(&runtime, &record);
    let output = current.report(&["expedients", "--json"]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("committed evaluation identity mismatch")
    );
    let plan_path = current.run().join("snapshots/evaluation-plan.yaml");
    let mut snapshot: Value = serde_yaml::from_slice(&fs::read(&plan_path).unwrap()).unwrap();
    snapshot["rules"]["grades"]["automated"]["scale"] = json!(20);
    let payload = json!({"definition": snapshot["definition"], "rules": snapshot["rules"]});
    snapshot["digest"] = json!(hex(&serde_json::to_vec(&payload).unwrap()));
    write_yaml(&plan_path, &snapshot);
    record["evaluation"]["evaluation_plan_digest"] = snapshot["digest"].clone();
    record["evaluation"]["grades"]["automated"]["value"] = json!(15.0);
    write_yaml(&runtime, &record);
    let matrix = current.json(&["expedients", "--json"]);
    assert_eq!(
        matrix["expedient_x_evaluation"]["rows"][0]["values"]["automated"],
        "15"
    );
    assert_eq!(
        matrix["expedient_x_test"]["rows"][0]["values"]["inventory"],
        "Ok"
    );
}

#[test]
fn reports_pin_the_active_evaluation_revision() {
    let fixture = Fixture::new();
    let run = fixture.run();
    let mut plan: Value =
        serde_yaml::from_slice(&fs::read(run.join("snapshots/evaluation-plan.yaml")).unwrap())
            .unwrap();
    plan["rules"]["grades"]["automated"]["scale"] = json!(12);
    let payload = json!({"definition": plan["definition"], "rules": plan["rules"]});
    plan["digest"] = json!(hex(&serde_json::to_vec(&payload).unwrap()));
    let revision_id = "a".repeat(32);
    let revision = run.join("evaluation-revisions").join(&revision_id);
    fs::create_dir_all(revision.join("students")).unwrap();
    write_yaml(&revision.join("evaluation-plan.yaml"), &plan);
    let runtime = run.join("id-s01/runtime.yaml");
    let mut student: Value = serde_yaml::from_slice(&fs::read(&runtime).unwrap()).unwrap();
    student["evaluation"]["evaluation_plan_digest"] = plan["digest"].clone();
    student["evaluation"]["grades"]["automated"]["value"] = json!(12.0);
    student["evaluation"]["grades"]["automated"]["scale"] = json!(12.0);
    write_yaml(
        &revision.join("students/id-s01.yaml"),
        &student["evaluation"],
    );
    write_yaml(
        &run.join("snapshots/evaluation-revision.yaml"),
        &json!({
            "schema_version":"thot.evaluation-revision/v1",
            "revision_id":revision_id,
            "evaluation_plan_digest":plan["digest"]
        }),
    );
    // A corrected name and a student added after the run.
    write_yaml(
        &revision.join("roster.yaml"),
        &json!({"schema_version":"thot.evaluation-roster/v1", "students":[
            {"student_id":"s01", "name":"Corrected", "email":"new@example.test"},
            {"student_id":"s02", "name":"Late", "email":"late@example.test"}
        ]}),
    );
    let mut late = student["evaluation"].clone();
    late["student_id"] = json!("s02");
    late["checks"] = json!({"layout":{"state":"pending","value":null}});
    late["rubrics"] = json!({"disk":{"state":"pending","value":null}});
    late["grades"] = json!({
        "automated":{"state":"pending","value":null}, "reviewed":{"state":"pending","value":null}
    });
    write_yaml(&revision.join("students/id-s02.yaml"), &late);

    let report = fixture.json(&["expedients", "--json"]);
    assert_eq!(
        report["expedient_x_evaluation"]["rows"][0]["values"]["automated"],
        "12"
    );
    let late = &report["expedient_x_test"]["rows"][1];
    assert_eq!(late["expedient_id"], "s02");
    assert_eq!(late["values"]["inventory"], "Not run");
    assert_eq!(
        report["expedient_x_evaluation"]["rows"][1]["values"]["automated"],
        ""
    );
    let csv = String::from_utf8(
        fixture
            .report(&["grades", "--evaluation-items", "--csv"])
            .stdout,
    )
    .unwrap();
    assert!(csv.contains("Corrected,s01,new@example.test,12"), "{csv}");
    assert!(csv.contains("Late,s02,late@example.test,,"), "{csv}");
    assert!(!csv.contains("A, Student"), "{csv}");
}

#[test]
fn missing_input_is_visible_without_revealing_unused_properties() {
    let fixture = Fixture::new();
    let path = fixture.run().join("id-s01/runtime.yaml");
    let mut saved: Value = serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["properties"] = json!({"unused":"private-value"});
    let attempt = &mut saved["tests"]["inventory"][1];
    attempt["outcome"] = json!("invalid_input");
    attempt["reason_code"] = json!("student_input_unavailable");
    attempt["process_diagnostic"] = json!("missing student input api_ip for base_url");
    write_yaml(&path, &saved);
    let matrix = fixture.json(&["expedients", "--json"]);
    assert_eq!(
        matrix["expedient_x_test"]["rows"][0]["values"]["inventory"],
        "missing student input api_ip for base_url"
    );
    assert!(!matrix.to_string().contains("private-value"));
}

/// Verify that the run list shows the chosen students and how many need attention.
#[test]
fn run_list_shows_selected_students_and_attention() {
    let fixture = Fixture::new();
    let run = fixture.json(&["runs", "--json"])["runs"][0].clone();
    assert_eq!(run["selected_students"], Value::Null);
    assert_eq!(run["students_needing_attention"], Value::Null);

    let plan_path = fixture.run().join("snapshots/effective-plan.yaml");
    let mut plan: Value = serde_yaml::from_slice(&fs::read(&plan_path).unwrap()).unwrap();
    plan["plan"]["selection"] = json!(["s01"]);
    let digest = execution_plan_digest(&plan).unwrap();
    plan["digest"] = json!(digest);
    write_yaml(&plan_path, &plan);
    let runtime = fixture.run().join("id-s01/runtime.yaml");
    let mut student: Value = serde_yaml::from_slice(&fs::read(&runtime).unwrap()).unwrap();
    student["evaluation"]["execution_plan_digest"] = json!(digest);
    write_yaml(&runtime, &student);
    let status_path = fixture.run().join("status.yaml");
    let mut status: Value = serde_yaml::from_slice(&fs::read(&status_path).unwrap()).unwrap();
    status["attention"] = json!({"students": 1, "items": [
        {"student_id": "s01", "test": "inventory", "reason_code": "infrastructure_failure"}
    ]});
    write_yaml(&status_path, &status);

    let run = fixture.json(&["runs", "--json"])["runs"][0].clone();
    assert_eq!(run["selected_students"], json!(["s01"]));
    assert_eq!(run["students_needing_attention"], 1);
    // Only the selected student is counted.
    assert_eq!(run["tests_finished"], 1);
    assert_eq!(run["tests_pending"], 0);
    let table = fixture.report(&["runs"]);
    assert!(table.status.success());
    let table = String::from_utf8(table.stdout).unwrap();
    for line in [
        "only these students were selected: s01",
        "1 student needs attention",
    ] {
        assert!(table.contains(&format!("{RUN_ID}: {line}")), "{table}");
    }
    let csv = String::from_utf8(fixture.report(&["runs", "--csv"]).stdout).unwrap();
    assert!(
        csv.contains(",Students,Need attention,Last retry\r\n"),
        "{csv}"
    );
    assert!(csv.contains(",s01,1,\r\n"), "{csv}");
}

/// A time limit and cut output are results of the test. Reserved codes are not.
#[test]
fn time_limits_and_cut_output_are_normal_results() {
    let fixture = Fixture::new();
    let path = fixture.run().join("id-s01/runtime.yaml");
    let saved: Value = serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    let marker = |changes: Value| {
        let mut student = saved.clone();
        let attempt = student["tests"]["inventory"][1].as_object_mut().unwrap();
        for (key, value) in changes.as_object().unwrap() {
            attempt.insert(key.clone(), value.clone());
        }
        write_yaml(&path, &student);
        let matrix = fixture.json(&["expedients", "--json"]);
        matrix["expedient_x_test"]["rows"][0]["values"]["inventory"].clone()
    };
    let mut cut = saved["tests"]["inventory"][1]["stdout"].clone();
    cut["truncated"] = json!(true);
    let limit = json!({"outcome": "timed_out", "reason_code": "test_timeout", "exit_code": null});
    assert_eq!(marker(limit), "Timeout");
    assert_eq!(marker(json!({"stdout": cut})), "Ok (output cut)");
    let infrastructure =
        json!({"outcome": "timed_out", "reason_code": "infrastructure_timeout", "exit_code": null});
    assert_eq!(marker(infrastructure), "X");
    assert_eq!(
        marker(json!({"exit_code": 104, "runner_exit_code": 104})),
        "X"
    );
}

/// An older lost result does not appear, and the wait before a retry is not work.
#[test]
fn retried_run_shows_the_good_result_and_the_date_of_the_retry() {
    let fixture = Fixture::new();
    let path = fixture.run().join("id-s01/runtime.yaml");
    let mut student: Value = serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    let attempts = student["tests"]["inventory"].as_array_mut().unwrap();
    let mut lost = attempts[0].clone();
    lost["number"] = json!(3);
    lost["outcome"] = json!("platform_error");
    lost["finished_at"] = json!("2026-12-16T12:00:10Z");
    attempts.push(lost);
    write_yaml(&path, &student);
    let status_path = fixture.run().join("status.yaml");
    let mut status: Value = serde_yaml::from_slice(&fs::read(&status_path).unwrap()).unwrap();
    status["updated_at"] = json!("2026-12-16T12:00:20Z");
    write_yaml(&status_path, &status);
    let before = fixture.json(&["runs", "--json"])["runs"][0].clone();
    assert_eq!(before["last_retry_at"], Value::Null);
    write_yaml(
        &fixture.run().join("retries.yaml"),
        &json!({"schema_version": "thot.retries/v1", "retries": [{
            "started_at": "2026-12-16T12:00:00Z", "run_finished_at": "2026-12-15T12:35:00Z",
            "finished_at": "2026-12-16T12:00:20Z", "state": "completed", "steps": []
        }]}),
    );

    let run = fixture.json(&["runs", "--json"])["runs"][0].clone();
    assert_eq!(run["last_retry_at"], "2026-12-16T12:00:00+00:00");
    let waited = 1000 * (23 * 3600 + 25 * 60);
    assert_eq!(
        run["duration_ms"].as_u64().unwrap(),
        before["duration_ms"].as_u64().unwrap() - waited
    );
    let matrix = fixture.json(&["expedients", "--json"]);
    assert_eq!(
        matrix["expedient_x_test"]["rows"][0]["values"]["inventory"],
        "Ok"
    );
    let table = String::from_utf8(fixture.report(&["runs"]).stdout).unwrap();
    assert!(
        table.contains("last completed with thot run retry"),
        "{table}"
    );
}

/// Verify that a run whose folders have plain IDs gives the same reports.
#[test]
fn reports_read_plain_and_encoded_folders() {
    let fixture = Fixture::new();
    let old = fixture.json(&["expedients", "--json"]);
    let run = fixture.run();
    fs::rename(run.join("id-s01"), run.join("s01")).unwrap();
    fs::rename(run.join("s01/id-inventory"), run.join("s01/inventory")).unwrap();
    let runtime = run.join("s01/runtime.yaml");
    let text = fs::read_to_string(&runtime).unwrap();
    assert!(text.contains("id-s01/id-inventory/"));
    fs::write(
        &runtime,
        text.replace("id-s01/id-inventory/", "s01/inventory/"),
    )
    .unwrap();
    assert_eq!(fixture.json(&["expedients", "--json"]), old);
    let grades = fixture.report(&["grades", "--students", "--pdf"]);
    assert!(
        grades.status.success(),
        "{}",
        String::from_utf8_lossy(&grades.stderr)
    );
}
