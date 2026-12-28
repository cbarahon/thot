//! Complete saved runs with real files. Only the VM is replaced: its results are chosen here.
use std::fs;

use super::*;
use crate::{
    grading::{self, ReviewRecord},
    planning::tests::{Fixture, test_image},
    recovery::{ResumeStep, history, resume_steps},
    sandbox_repository::on_demand::{
        AcquireRequest, AttemptCommit, NodeProgress, RunWriter, STAGED_PLAN, State, expedients,
        read_status, retries, test_reserve,
    },
};

const ASSESSMENT: &str = "definition/assessment.yaml";
const INSTANCE: &str = "instances/demo/instance.yaml";
const GOOD: (&str, i32) = ("completed", 0);
const LOST: (&str, i32) = ("platform_error", 1);

/// A project with its run.
struct World {
    fixture: Fixture,
    /// Nothing while the run is closed.
    writer: Option<RunWriter>,
    run: PathBuf,
    /// Students and tests executed since the last retry.
    executed: Vec<(String, String)>,
}

impl World {
    /// Execute a run in which every student delivered a file, except those in `missing`.
    fn new(missing: &[&str], results: impl Fn(&str, &str) -> (&'static str, i32)) -> Self {
        let fixture = Fixture::new();
        for number in 1..=5 {
            let student = format!("student-0{number}");
            if !missing.contains(&student.as_str()) {
                deliver(&fixture, &student, "first");
            }
        }
        let mut plan = fixture.compile().unwrap();
        plan.set_image(test_image()).unwrap();
        let mut writer = test_reserve(&fixture.root).unwrap();
        writer.transition(State::Validating, None, None).unwrap();
        plan.stage_files(&writer.path().join(STAGED_PLAN)).unwrap();
        let plan = serde_json::to_value(&plan).unwrap();
        writer
            .freeze_value(serde_yaml::to_value(&plan).unwrap())
            .unwrap();
        writer.transition(State::Running, None, None).unwrap();
        let mut world = Self {
            fixture,
            run: writer.path().to_owned(),
            writer: Some(writer),
            executed: Vec::new(),
        };
        world.execute(usize::MAX, results);
        world.finish();
        world
    }

    fn writer(&mut self) -> &mut RunWriter {
        self.writer.as_mut().unwrap()
    }

    /// Execute what is pending, up to `limit` tests.
    fn execute(&mut self, limit: usize, results: impl Fn(&str, &str) -> (&'static str, i32)) {
        let frozen = crate::recovery::frozen(&self.run).unwrap();
        let nodes = &frozen.plan.nodes;
        let history = history(&self.run).unwrap();
        let mut executed = 0;
        for row in &frozen.plan.students {
            let id = row.student_id.as_str();
            if row.left_project {
                continue;
            }
            let steps =
                resume_steps(nodes, id, history.students.get(id), history.retry.as_ref()).unwrap();
            for (node, step) in nodes.iter().zip(steps) {
                if step == ResumeStep::Reuse {
                    continue;
                }
                if executed == limit {
                    return;
                }
                executed += 1;
                self.execute_test(nodes, node, id, &results);
            }
        }
    }

    fn execute_test(
        &mut self,
        nodes: &[Node],
        node: &Node,
        student: &str,
        results: &impl Fn(&str, &str) -> (&'static str, i32),
    ) {
        let test = node.id.as_str();
        let known = self.student(student);
        let number = newest_attempt(&known, test).map_or(1, |attempt| attempt.number + 1);
        let stopped = node.required_tests(nodes).find(|source| {
            latest_attempt(&known, source)
                .is_none_or(|result| result.outcome != "completed" || result.exit_code != Some(0))
        });
        let now = Utc::now();
        self.writer()
            .node(
                student,
                test,
                NodeProgress {
                    started_at: Some(now),
                    attempt: number,
                    eligible: stopped.is_none(),
                    reason: None,
                },
            )
            .unwrap();
        let mut reason_code = None;
        let (outcome, exit_code) = if let Some(source) = stopped {
            if latest_attempt(&known, source).is_none_or(no_result) {
                reason_code = Some(ReasonCode::InfrastructureFailure);
            }
            ("blocked".to_owned(), None)
        } else if node.operation == "delivery/acquire" {
            let answer = self
                .writer()
                .acquire(&AcquireRequest {
                    student,
                    test,
                    delivery: "script",
                    source: "submissions",
                    attempt: number,
                    timeout_ms: 5000,
                    cancel: Default::default(),
                })
                .unwrap();
            if answer["available"] == true {
                ("completed".to_owned(), Some(0))
            } else {
                (answer["outcome"].as_str().unwrap().to_owned(), Some(1))
            }
        } else {
            if node.operation == "delivery/release" {
                let attempt = known.availability["script"].attempt;
                self.writer()
                    .release(student, test, "script", number, attempt)
                    .unwrap();
            }
            let (outcome, code) = results(student, test);
            (outcome.to_owned(), Some(code))
        };
        self.writer()
            .commit_attempt(AttemptCommit {
                student: student.into(),
                test: test.into(),
                number,
                prerequisites: vec![],
                started_at: now,
                finished_at: Utc::now(),
                outcome,
                reason_code,
                exit_code,
                standalone: false,
                signal: None,
                process_diagnostic: None,
                runner_exit_code: None,
                runner_signal: None,
                child_result: None,
                stdout: b"4\n".to_vec(),
                stderr: vec![],
                stdout_truncated: false,
                stderr_truncated: false,
                artifacts: vec![],
                evaluation: serde_yaml::Value::Null,
            })
            .unwrap();
        self.executed.push((student.into(), test.into()));
    }

    /// Grade the run and end it, as the engine does.
    fn finish(&mut self) {
        for evaluation in grading::evaluate_run(&self.run).unwrap() {
            self.writer().commit_evaluation(evaluation).unwrap();
        }
        let attention = crate::attention::run_attention(&self.run).unwrap();
        self.writer()
            .transition(State::Completed, None, Some(attention))
            .unwrap();
    }

    fn prepare(&self, students: &[&str], tests: &[&str]) -> Result<Prepared> {
        let owned = |list: &[&str]| list.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        prepare(
            &self.run,
            &self.fixture.compile().unwrap(),
            &owned(students),
            &owned(tests),
            Default::default(),
        )
    }

    /// Change the run for a retry, without executing anything.
    fn start(&mut self, tests: &[&str]) -> RetryPlan {
        let prepared = self.prepare(&[], tests).unwrap();
        assert!(prepared.image.is_some(), "the image is used again");
        self.executed.clear();
        self.writer().begin_retry().unwrap();
        self.writer()
            .transition(State::Validating, None, None)
            .unwrap();
        let staged = self.run.join(STAGED_PLAN);
        self.fixture
            .compile()
            .unwrap()
            .stage_files(&staged)
            .unwrap();
        self.writer()
            .reopen_for_retry(
                prepared.saved.document().clone(),
                prepared.plan.clone(),
                None,
            )
            .unwrap();
        prepared.plan
    }

    /// Complete the run with good results.
    fn retry(&mut self, tests: &[&str]) -> RetryPlan {
        let plan = self.start(tests);
        self.execute(usize::MAX, |_, _| GOOD);
        self.finish();
        plan
    }

    fn student(&self, id: &str) -> Expedient {
        expedients(&self.run)
            .unwrap()
            .into_iter()
            .find(|student| student.student_id == id)
            .unwrap()
    }

    fn attempts(&self, student: &str, test: &str) -> usize {
        self.student(student).tests[test].len()
    }

    fn result(&self, student: &str, test: &str) -> String {
        let student = self.student(student);
        latest_attempt(&student, test).unwrap().outcome.clone()
    }

    /// Tests executed for one student since the last retry.
    fn executed_for(&self, student: &str) -> Vec<&str> {
        self.executed
            .iter()
            .filter(|(id, _)| id == student)
            .map(|(_, test)| test.as_str())
            .collect()
    }

    fn check(&self, student: &str, check: &str) -> Option<f64> {
        let evaluation: grading::StudentEvaluation =
            serde_yaml::from_value(self.student(student).evaluation).unwrap();
        evaluation.checks[check].value
    }

    /// Close the run and open it again, as after a restart of the local agent.
    fn reopen(&mut self) {
        self.writer = None;
        self.writer = Some(RunWriter::reopen_for_test(&self.run).unwrap());
    }
}

fn submission(fixture: &Fixture, student: &str) -> PathBuf {
    fixture
        .root
        .join("instances/demo/deliveries")
        .join(student)
        .join("divide.sh")
}

fn deliver(fixture: &Fixture, student: &str, content: &str) {
    let path = submission(fixture, student);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Tests of the example project with this one and everything that it needs.
fn with_needed(test: &str) -> Vec<&str> {
    vec!["acquire-script", "transfer-script", test]
}

/// Leave out the release of the submission, which the compiler can add.
fn workflow(tests: Vec<&str>) -> Vec<&str> {
    tests
        .into_iter()
        .filter(|test| !test.contains("release"))
        .collect()
}

#[test]
fn pending_test_runs_with_its_required_tests_only() {
    let mut world = World::new(&[], |student, test| {
        if (student, test) == ("student-02", "divide") {
            LOST
        } else {
            GOOD
        }
    });
    let status = read_status(&world.run).unwrap();
    assert_eq!(status.attention.unwrap().students, 1);
    let plan = world.retry(&[]);
    assert_eq!(
        workflow(world.executed_for("student-02")),
        with_needed("divide")
    );
    assert!(world.executed.iter().all(|(id, _)| id == "student-02"));
    let reason = |test: &str| {
        let step = plan.steps.iter().find(|step| step.test == test).unwrap();
        step.reason.clone()
    };
    assert_eq!(reason("divide"), Reason::Pending);
    assert_eq!(
        reason("transfer-script"),
        Reason::RequiredBy("divide".into())
    );
    assert!(
        plan.summary()
            .contains("student-02: divide (no result yet)")
    );

    assert_eq!(world.result("student-02", "divide"), "completed");
    assert_eq!(world.check("student-02", "division"), Some(1.0));
    let status = read_status(&world.run).unwrap();
    assert_eq!(status.state, State::Completed);
    assert_eq!(status.attention.unwrap().students, 0);
    let saved = retries(&world.run).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].plan, plan);
    assert_eq!(saved[0].state.as_deref(), Some("completed"));
    assert!(saved[0].finished_at.unwrap() >= saved[0].started_at);
}

#[test]
fn completed_long_test_is_not_repeated() {
    let mut world = World::new(&[], |_, test| if test == "divide" { LOST } else { GOOD });
    world.retry(&[]);
    for number in 1..=5 {
        let student = format!("student-0{number}");
        assert_eq!(world.attempts(&student, "divide-by-zero"), 1);
        assert_eq!(world.attempts(&student, "divide"), 2);
    }
}

#[test]
fn new_student_runs_all_tests() {
    let mut world = World::new(&[], |_, _| GOOD);
    world.fixture.replace(
        INSTANCE,
        "assignments:\n",
        "  - {student_id: \"student-06\", name: Fay Example}\nassignments:\n  - student_id: \"student-06\"\n    resources: {script: {source: submissions, locator: \"file:student-06/divide.sh\"}}\n",
    );
    deliver(&world.fixture, "student-06", "late");
    let plan = world.retry(&[]);
    assert!(plan.steps.iter().all(|step| step.student == "student-06"));
    assert!(
        plan.steps
            .iter()
            .all(|step| step.reason == Reason::NewStudent)
    );
    assert_eq!(world.executed_for("student-06").len(), world.executed.len());
    assert_eq!(world.check("student-06", "division"), Some(1.0));
    assert_eq!(world.student("student-06").name, "Fay Example");
    // The student file for people is complete too.
    let summary = fs::read_to_string(world.run.join("student-06.yaml")).unwrap();
    assert!(summary.contains("divide-by-zero"), "{summary}");
}

#[test]
fn new_test_runs_with_its_required_tests_for_every_student() {
    let mut world = World::new(&[], |_, _| GOOD);
    world.fixture.replace(
        ASSESSMENT,
        "checks:\n",
        "      - id: divide-more\n        test: bash/run\n        requires: [transfer-script]\n        parameters:\n          script: {delivery: script}\n          args: [\"8\", \"2\"]\nchecks:\n  more:\n    tests: [divide-more]\n",
    );
    world.retry(&[]);
    for number in 1..=5 {
        let student = format!("student-0{number}");
        assert_eq!(
            workflow(world.executed_for(&student)),
            with_needed("divide-more")
        );
        assert_eq!(world.check(&student, "more"), Some(1.0));
        assert_eq!(world.attempts(&student, "divide"), 1);
    }
}

#[test]
fn changed_submission_repeats_the_student_and_removes_old_results() {
    let mut world = World::new(&[], |_, _| ("completed", 1));
    // The first run stopped at the transfer, so the old outputs are of blocked tests.
    let output = world.run.join("id-student-01/id-divide/attempt-1/stderr");
    assert!(output.exists());
    let before = fs::metadata(&output).unwrap().modified().unwrap();
    deliver(&world.fixture, "student-01", "second version");
    let plan = world.start(&[]);
    assert_eq!(
        plan.changed_submissions,
        BTreeSet::from(["student-01".to_owned()])
    );
    assert!(world.student("student-01").tests.is_empty());
    assert!(!output.exists());
    world.execute(usize::MAX, |_, _| GOOD);
    world.finish();
    assert!(world.executed.iter().all(|(id, _)| id == "student-01"));
    assert_eq!(world.attempts("student-01", "divide"), 1);
    assert_eq!(world.result("student-01", "divide"), "completed");
    assert!(fs::metadata(&output).unwrap().modified().unwrap() > before);
    assert_eq!(
        world.student("student-01").availability["script"].bytes,
        Some("second version".len() as u64)
    );
}

#[test]
fn new_date_with_the_same_content_repeats_nothing() {
    let mut world = World::new(&[], |student, test| {
        if (student, test) == ("student-01", "divide") {
            LOST
        } else {
            GOOD
        }
    });
    let path = submission(&world.fixture, "student-02");
    let time = std::time::SystemTime::now() + Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(time))
        .unwrap();
    let old = world.student("student-02").availability["script"]
        .modified_at
        .clone();
    let plan = world.retry(&[]);
    assert!(plan.changed_submissions.is_empty());
    assert_eq!(plan.new_dates.len(), 1);
    assert!(world.executed_for("student-02").is_empty());
    let new = world.student("student-02").availability["script"]
        .modified_at
        .clone();
    assert_eq!(new.as_ref(), Some(&plan.new_dates[0].modified_at));
    assert_ne!(new, old);
}

#[test]
fn late_submission_replaces_a_missing_one() {
    let mut world = World::new(&["student-03"], |_, _| GOOD);
    assert_eq!(world.result("student-03", "acquire-script"), "missing");
    // Not delivered is a result, so there is nothing to complete yet.
    assert!(world.prepare(&[], &[]).unwrap().plan.steps.is_empty());
    deliver(&world.fixture, "student-03", "late");
    let plan = world.retry(&[]);
    assert!(plan.steps.iter().all(|step| step.student == "student-03"));
    assert_eq!(world.result("student-03", "divide"), "completed");
    assert_eq!(world.attempts("student-03", "acquire-script"), 1);
    assert_eq!(world.check("student-03", "division"), Some(1.0));
}

#[test]
fn lost_result_does_not_replace_a_good_one() {
    let mut world = World::new(&[], |_, _| GOOD);
    world.start(&["divide"]);
    world.execute(
        usize::MAX,
        |_, test| if test == "divide" { LOST } else { GOOD },
    );
    world.finish();
    assert_eq!(world.attempts("student-01", "divide"), 2);
    assert_eq!(world.result("student-01", "divide"), "completed");
    assert_eq!(world.check("student-01", "division"), Some(1.0));
    let status = read_status(&world.run).unwrap();
    assert_eq!(status.attention.unwrap().students, 0);
    // The file for people shows the good result too.
    let summary: Value =
        serde_yaml::from_slice(&fs::read(world.run.join("student-01.yaml")).unwrap()).unwrap();
    let text = serde_json::to_string(&summary).unwrap();
    assert!(!text.contains("platform_error"), "{text}");
}

#[test]
fn changed_test_shows_a_warning_and_continues() {
    let world = World::new(&[], |_, _| GOOD);
    world
        .fixture
        .replace(ASSESSMENT, r#"["12", "3"]"#, r#"["12", "4"]"#);
    let plan = world.prepare(&[], &[]).unwrap().plan;
    assert!(plan.steps.is_empty());
    assert!(
        plan.warnings
            .iter()
            .any(|warning| warning.contains("divide")),
        "{:?}",
        plan.warnings
    );
}

#[test]
fn complete_run_has_nothing_to_do() {
    let mut world = World::new(&[], |_, _| GOOD);
    assert!(world.prepare(&[], &[]).unwrap().plan.steps.is_empty());
    let before = fs::read_to_string(world.run.join("status.yaml")).unwrap();

    // The engine finds it out after the run was opened. The run stays as it was.
    world.writer().begin_retry().unwrap();
    assert!(!read_status(&world.run).unwrap().state.terminal());
    for state in [State::Validating, State::Failed, State::Failed] {
        world
            .writer()
            .transition(state, Some(COMPLETE.into()), None)
            .unwrap();
    }
    let after = fs::read_to_string(world.run.join("status.yaml")).unwrap();
    assert_eq!(after, format!("{before}retry_error: {COMPLETE}\n"));
    assert!(retries(&world.run).unwrap().is_empty());

    world.writer().begin_retry().unwrap();
    world
        .writer()
        .transition(State::Cancelled, None, None)
        .unwrap();
    let status = read_status(&world.run).unwrap();
    assert_eq!(status.state, State::Completed);
    assert!(status.retry_error.unwrap().contains("cancelled"));
}

#[test]
fn cancelled_run_with_every_result_is_graded_and_completed() {
    let mut world = World::new(&[], |_, _| GOOD);
    assert!(world.prepare(&[], &[]).unwrap().nothing_to_do());
    world.start(&["divide"]);
    world.writer().unfinished("cancelled", true).unwrap();
    world
        .writer()
        .transition(State::Cancelled, None, None)
        .unwrap();
    let prepared = world.prepare(&[], &[]).unwrap();
    assert!(prepared.plan.steps.is_empty() && !prepared.nothing_to_do());
    world.retry(&[]);
    assert!(world.executed.is_empty());
    assert_eq!(world.writer().status().state, State::Completed);
    assert_eq!(world.check("student-01", "division"), Some(1.0));
    assert!(world.prepare(&[], &[]).unwrap().nothing_to_do());
}

#[test]
fn run_with_a_virtual_machine_left_has_to_be_cleaned_first() {
    let world = World::new(&[], |_, _| GOOD);
    let manifest = world.run.join("runtime/ownership.yaml");
    let text = fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("resources: []"), "{text}");
    let left = text.replace("resources: []", "resources: [{state: running}]");
    // The file is read-only, so it is replaced.
    fs::remove_file(&manifest).unwrap();
    fs::write(&manifest, left).unwrap();
    let error = world.prepare(&[], &[]).err().unwrap();
    assert!(error.contains("use thot cleanup run_"), "{error}");
}

#[test]
fn interrupted_retry_can_continue() {
    let mut world = World::new(&[], |_, test| if test == "divide" { LOST } else { GOOD });
    let plan = world.start(&[]);
    // The engine stops in the second student, during a test.
    world.execute(5, |_, _| GOOD);
    world
        .writer()
        .node(
            "student-02",
            "transfer-script",
            NodeProgress {
                started_at: Some(Utc::now()),
                attempt: 9,
                eligible: true,
                reason: None,
            },
        )
        .unwrap();
    world.reopen();
    world.writer().unfinished("interrupted", false).unwrap();
    let first = workflow(world.executed_for("student-01")).len();
    world.execute(usize::MAX, |_, _| GOOD);
    world.finish();
    assert_eq!(workflow(world.executed_for("student-01")).len(), first);
    for number in 1..=5 {
        let student = format!("student-0{number}");
        assert_eq!(world.result(&student, "divide"), "completed");
        assert_eq!(world.attempts(&student, "divide"), 2);
        assert_eq!(world.attempts(&student, "invalid-format"), 1);
    }
    let saved = retries(&world.run).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].plan, plan);
    assert!(world.prepare(&[], &[]).unwrap().plan.steps.is_empty());
}

/// The change of the run is saved before it is applied, so a power cut cannot leave half of it.
#[test]
fn interrupted_change_is_applied_when_the_run_is_opened() {
    let mut world = World::new(&[], |_, test| if test == "divide" { LOST } else { GOOD });
    deliver(&world.fixture, "student-01", "second version");
    let prepared = world.prepare(&[], &[]).unwrap();
    world.writer().begin_retry().unwrap();
    let staged = world.run.join(STAGED_PLAN);
    world
        .fixture
        .compile()
        .unwrap()
        .stage_files(&staged)
        .unwrap();
    let pending = serde_json::json!({
        "plan": prepared.saved.document(),
        "record": RetryRecord {
            started_at: Utc::now(),
            run_finished_at: Utc::now(),
            finished_at: None,
            state: None,
            plan: prepared.plan,
        },
        "approval": [],
    });
    let journal = world.run.join("snapshots/pending-retry.yaml");
    let text = serde_yaml::to_string(&pending).unwrap();
    fs::write(&journal, &text).unwrap();
    let error = world
        .writer()
        .transition(State::Failed, None, None)
        .unwrap_err();
    assert!(error.contains("continues"), "{error}");
    world.reopen();
    assert!(!journal.exists());
    assert!(!staged.exists());
    assert_eq!(world.writer().status().state, State::Running);
    assert!(world.student("student-01").tests.is_empty());

    // The power cut can also come just before the end.
    fs::write(&journal, &text).unwrap();
    world.reopen();
    assert_eq!(retries(&world.run).unwrap().len(), 1);
    world.execute(usize::MAX, |_, _| GOOD);
    world.finish();
    assert!(world.prepare(&[], &[]).unwrap().plan.steps.is_empty());
}

#[test]
fn requested_test_is_repeated_even_with_a_result() {
    let mut world = World::new(&[], |_, _| GOOD);
    let error = world.prepare(&[], &["unknown"]).err().unwrap();
    assert!(error.contains("unknown"), "{error}");
    let plan = world.prepare(&["student-04"], &["divide"]).unwrap().plan;
    assert!(plan.steps.iter().all(|step| step.student == "student-04"));
    world.retry(&["divide"]);
    assert_eq!(world.attempts("student-04", "divide"), 2);
    assert_eq!(world.attempts("student-04", "invalid-format"), 1);
}

#[test]
fn student_who_left_keeps_the_results() {
    let mut world = World::new(&[], |_, test| if test == "divide" { LOST } else { GOOD });
    let instance = world.fixture.root.join(INSTANCE);
    let text = fs::read_to_string(&instance).unwrap();
    let kept: String = text
        .split_inclusive('\n')
        .filter(|line| !line.contains("student-05"))
        .collect();
    fs::write(&instance, kept).unwrap();
    let plan = world.retry(&[]);
    assert!(
        plan.warnings.iter().any(|text| text.contains("student-05")),
        "{:?}",
        plan.warnings
    );
    assert!(world.executed_for("student-05").is_empty());
    assert_eq!(world.result("student-05", "divide"), "platform_error");
    assert_eq!(world.result("student-04", "divide"), "completed");
}

#[test]
fn review_is_asked_again_only_when_its_test_has_a_new_result() {
    let mut world = World::new(&[], |_, _| GOOD);
    world.fixture.replace(
        ASSESSMENT,
        "checks:\n",
        "checks:\n  manual:\n    tests: [divide]\n    operation: review\n    parameters: {prompt: Look at the output}\n",
    );
    world.retry(&["invalid-format"]);
    for student in ["student-01", "student-02"] {
        let decision = ReviewRecord {
            decision: true,
            reviewer: "instructor".into(),
            reviewed_at: Utc::now(),
            comment: None,
        };
        world
            .writer()
            .record_review(student, "manual", decision)
            .unwrap();
    }
    world.retry(&["invalid-format"]);
    assert_eq!(world.check("student-01", "manual"), Some(1.0));
    assert_eq!(world.check("student-03", "manual"), None);

    let plan = world.start(&["divide"]);
    assert!(plan.warnings.iter().any(|text| text.contains("manual")));
    world.execute(usize::MAX, |student, test| {
        if (student, test) == ("student-02", "divide") {
            LOST
        } else {
            GOOD
        }
    });
    world.finish();
    assert_eq!(world.check("student-01", "manual"), None);
    assert_eq!(world.check("student-02", "manual"), Some(1.0));
}
