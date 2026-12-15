//! Purpose: Render read-only instructor reports from committed on-demand evaluation evidence.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-15.
use std::{error::Error, fs, path::Path};
use thot_engine::{
    grading::{self, StudentEvaluation, ValueResult},
    sandbox_repository::on_demand as repository,
};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
/// Select and print one terminal run's committed instructor report.
///
/// # Parameters
/// - `project`: project root or subdirectory used to discover the v1 project.
/// - `args`: optional run ID supplied by the CLI.
pub fn handle(project: &Path, args: &[String]) -> Result<()> {
    if args.len() > 1 || args.first().is_some_and(|id| !id.starts_with("run_")) {
        return Err("usage: thot report [RUN_ID] (terminal instructor report only)".into());
    }
    let root = thot_core::on_demand::discover(project, false)?;
    let path = repository::select(&root, args.first().map(String::as_str))?;
    print!("{}", render(&path)?);
    Ok(())
}
/// Escape control characters so user data cannot break report table rows.
///
/// # Parameters
/// - `value`: untrusted text displayed in the terminal report.
fn cell(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}
/// Format a resolved score or a stable pending-state label.
///
/// # Parameters
/// - `result`: computed check, rubric, or grade value.
fn number(result: &ValueResult) -> String {
    match result.value {
        Some(value) => match result.scale {
            Some(scale) => format!("{value}/{scale}"),
            None => value.to_string(),
        },
        None => {
            if result.state == thot_engine::grading::State::MissingSubmission {
                "pending (missing submission)".into()
            } else {
                "pending".into()
            }
        }
    }
}
/// Render run status, evaluation values, and diagnostics from durable run files.
///
/// # Parameters
/// - `run`: selected run directory containing frozen plan and committed evidence.
fn render(run: &Path) -> Result<String> {
    let status = repository::read_status(run)?;
    let mut output = format!("Run {} • {:?}\n", status.run_id, status.state);
    if let Some(error) = status.error {
        output.push_str("Error:\n");
        for line in error.lines() {
            output.push_str(&format!("  {}\n", cell(line)));
        }
    }
    let bytes = match fs::read(run.join("snapshots/effective-plan.yaml")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            output.push_str("Evaluation unavailable: no frozen plan was committed.\n");
            return Ok(output);
        }
        Err(error) => return Err(error.into()),
    };
    let frozen: serde_json::Value = serde_yaml::from_slice(&bytes)?;
    let plan = &frozen["plan"];
    let evaluation_plan = grading::evaluation_plan(run)?;
    let (execution_digest, evaluation_digest) = grading::plan_digests(run)?;
    let mut headings = vec!["Student".to_owned(), "Completed".into(), "Elapsed".into()];
    let mut columns: Vec<(&str, String)> = Vec::new();
    for (section, label) in [
        ("checks", "Check"),
        ("rubrics", "Rubric"),
        ("grades", "Grade"),
    ] {
        for id in evaluation_plan["definition"][section]
            .as_object()
            .ok_or("frozen evaluation section missing")?
            .keys()
        {
            headings.push(format!("{label}: {}", cell(id)));
            columns.push((section, id.to_owned()));
        }
    }
    output.push_str(&headings.join("\t"));
    output.push('\n');
    let nodes = plan["nodes"]
        .as_array()
        .ok_or("frozen nodes missing")?
        .len();
    for student in repository::expedients(run)? {
        let completed = student
            .tests
            .values()
            .filter_map(|a| a.iter().max_by_key(|a| a.number))
            .filter(|a| a.outcome == "completed")
            .count();
        let all = student.tests.values().flatten().collect::<Vec<_>>();
        let elapsed = all
            .iter()
            .map(|a| a.started_at)
            .min()
            .zip(all.iter().map(|a| a.finished_at).max())
            .map(|(start, end)| (end - start).num_milliseconds().max(0))
            .unwrap_or(0);
        let mut row = vec![
            cell(&student.student_id),
            format!("{completed}/{nodes}"),
            format!("{}.{:03}s", elapsed / 1000, elapsed % 1000),
        ];
        let evaluation = if student.evaluation.is_null() {
            None
        } else {
            let evaluation: StudentEvaluation = serde_yaml::from_value(student.evaluation)?;
            if evaluation.schema_version != "thot.evaluation/v1"
                || evaluation.student_id != student.student_id
                || (evaluation.execution_plan_digest != execution_digest
                    && frozen["digest"].as_str() != Some(evaluation.execution_plan_digest.as_str()))
                || (!evaluation.evaluation_plan_digest.is_empty()
                    && evaluation.evaluation_plan_digest != evaluation_digest)
            {
                return Err("committed evaluation identity mismatch".into());
            }
            Some(evaluation)
        };
        let mut reasons = Vec::new();
        for (section, id) in &columns {
            let value = evaluation.as_ref().and_then(|evaluation| match *section {
                "checks" => evaluation.checks.get(id.as_str()),
                "rubrics" => evaluation.rubrics.get(id.as_str()),
                _ => evaluation.grades.get(id.as_str()),
            });
            row.push(value.map(number).unwrap_or_else(|| "pending".into()));
            if let Some(value) = value {
                for reason in &value.reasons {
                    reasons.push(format!(
                        "  {}/{}: {}",
                        cell(&student.student_id),
                        cell(id),
                        cell(reason)
                    ));
                }
            }
        }
        output.push_str(&row.join("\t"));
        output.push('\n');
        if evaluation.is_none() {
            reasons.push(format!(
                "  {}: evaluation not committed",
                cell(&student.student_id)
            ));
        } else if let Some(evaluation) = &evaluation
            && !evaluation.missing_deliveries.is_empty()
        {
            reasons.push(format!(
                "  {}: missing submission for {}",
                cell(&student.student_id),
                evaluation
                    .missing_deliveries
                    .iter()
                    .map(|id| cell(id))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        for reason in reasons {
            output.push_str(&reason);
            output.push('\n');
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    use thot_engine::{
        grading::{Evidence, State as EvaluationState},
        sandbox_repository::on_demand::{Attempt, Expedient, State, Status, Stream},
    };
    /// Ensure reports use committed results after live project files change.
    #[test]
    fn instructor_report_uses_committed_results_after_live_definition_changes() {
        let root = std::env::temp_dir().join(format!("thot-report-{}", uuid::Uuid::new_v4()));
        let run = root.join("runs/run_20261212_000000_000");
        fs::create_dir_all(run.join("snapshots")).unwrap();
        fs::create_dir_all(root.join("definition")).unwrap();
        fs::write(
            root.join("project.yaml"),
            "schema_version: thot.project/v1\n",
        )
        .unwrap();
        let date = "2026-12-12T00:00:00Z"
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap();
        let status = Status {
            schema_version: "thot.status/v1".into(),
            run_id: run.file_name().unwrap().to_str().unwrap().into(),
            project: root.clone(),
            group: Some("demo".into()),
            state: State::Completed,
            updated_at: date,
            committed_attempts: 1,
            error: None,
        };
        fs::write(
            run.join("status.yaml"),
            serde_yaml::to_string(&status).unwrap(),
        )
        .unwrap();
        let definition = serde_json::json!({
            "checks":{"zero-status":{}},
            "rubrics":{"correctness":{}},
            "grades":{"final":{}}
        });
        let rules = serde_json::json!({
            "checks":{"zero-status":{}},
            "marks":{},
            "rubrics":{"correctness":{}},
            "grades":{"final":{}}
        });
        let plan = serde_json::json!({
            "project_root":root,
            "nodes":[{"id":"zero"}],
            "snapshots":{"assessment":{}}
        });
        let execution_digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&plan).unwrap()));
        let evaluation_payload = serde_json::json!({"definition":definition,"rules":rules});
        let evaluation_digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&evaluation_payload).unwrap())
        );
        let frozen = serde_json::json!({
            "schema_version":"thot.run-plan/v2",
            "digest":execution_digest,
            "plan":plan
        });
        fs::write(
            run.join("snapshots/effective-plan.yaml"),
            serde_yaml::to_string(&frozen).unwrap(),
        )
        .unwrap();
        fs::write(
            run.join("snapshots/evaluation-plan.yaml"),
            serde_yaml::to_string(&serde_json::json!({
                "schema_version":"thot.evaluation-plan/v1",
                "digest":evaluation_digest,
                "definition":definition,
                "rules":rules
            }))
            .unwrap(),
        )
        .unwrap();
        let value = ValueResult {
            state: EvaluationState::Resolved,
            value: Some(0.),
            scale: None,
            reasons: vec![],
            evidence: Vec::<Evidence>::new(),
        };
        let mut points = value.clone();
        points.value = Some(9.);
        points.scale = Some(10.);
        let evaluation = StudentEvaluation {
            schema_version: "thot.evaluation/v1".into(),
            execution_plan_digest: execution_digest,
            evaluation_plan_digest: evaluation_digest,
            student_id: "student\t01".into(),
            missing_deliveries: vec![],
            reviews: BTreeMap::new(),
            checks: BTreeMap::from([("zero-status".into(), value)]),
            marks: BTreeMap::new(),
            rubrics: BTreeMap::from([("correctness".into(), points.clone())]),
            grades: BTreeMap::from([("final".into(), points)]),
        };
        let stream = Stream {
            path: "unused".into(),
            bytes: 0,
            truncated: false,
            sha256: String::new(),
        };
        let attempt = Attempt {
            number: 1,
            prerequisites: vec![],
            started_at: date,
            finished_at: date + chrono::Duration::milliseconds(2345),
            outcome: "completed".into(),
            exit_code: Some(99),
            stdout: stream.clone(),
            stderr: stream,
            artifacts: vec![],
            evaluation: serde_yaml::Value::Null,
        };
        let student = Expedient {
            nodes: BTreeMap::new(),
            schema_version: "thot.expedient/v1".into(),
            student_id: evaluation.student_id.clone(),
            name: "Student".into(),
            email: None,
            assignment: serde_yaml::Value::Null,
            availability: BTreeMap::new(),
            tests: BTreeMap::from([("zero".into(), vec![attempt])]),
            evaluation: serde_yaml::to_value(evaluation).unwrap(),
        };
        let file = run.join(format!(
            "{}.yaml",
            repository::encode_id(&student.student_id)
        ));
        fs::write(&file, serde_yaml::to_string(&student).unwrap()).unwrap();
        let before = fs::read(&file).unwrap();
        let report = render(&run).unwrap();
        assert!(report.contains("student\\t01\t1/1\t2.345s\t0\t9/10\t9/10"));
        fs::write(
            root.join("definition/assessment.yaml"),
            "invalid: [live definition",
        )
        .unwrap();
        assert_eq!(render(&run).unwrap(), report);
        assert_eq!(fs::read(file).unwrap(), before);
        let mut fault_status = status;
        fault_status.state = State::Failed;
        fault_status.error = Some("timed out\nsource inaccessible".into());
        fs::write(
            run.join("status.yaml"),
            serde_yaml::to_string(&fault_status).unwrap(),
        )
        .unwrap();
        assert!(
            render(&run)
                .unwrap()
                .contains("Error:\n  timed out\n  source inaccessible\n")
        );
        fs::remove_dir_all(root).unwrap();
    }
    /// Ensure unsupported report formats fail before project discovery.
    #[test]
    fn unsupported_report_outputs_are_rejected_before_accessing_a_project() {
        assert!(
            handle(Path::new("/does-not-exist"), &["--json".into()])
                .unwrap_err()
                .to_string()
                .contains("terminal instructor report only")
        );
    }
}
