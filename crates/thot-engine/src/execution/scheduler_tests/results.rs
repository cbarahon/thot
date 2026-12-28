//! How the result of a test, or its absence, reaches the later tests, checks and student file.
use super::*;
use crate::grading::State;
use serde_json::json;
use thot_core::run_files::FileReference;

/// What the fake guest does when it is asked to run a test.
#[derive(Clone, Default)]
pub(super) struct Answer {
    code: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
    stdout: &'static [u8],
    cut: bool,
    /// The VM stops during the test.
    lost: bool,
}
pub(super) type Answers = Arc<dyn Fn(&ExecuteTaskRequest) -> Answer + Send + Sync>;

/// Answer one request, or return nothing when the VM stops.
pub(super) fn respond(
    request: AgentRequest,
    answers: &Answers,
    output: &mut &'static [u8],
) -> Option<AgentResponse> {
    match request {
        AgentRequest::ExecuteTaskWithProgress(task) => {
            let answer = answers(&task);
            if answer.lost {
                return None;
            }
            *output = answer.stdout;
            Some(AgentResponse::ExecuteTaskResult(ExecuteTaskResult {
                capture: Some(CaptureReference {
                    id: "output".into(),
                    stdout_bytes: answer.stdout.len() as u64,
                    stderr_bytes: 0,
                    stdout_sha256: format!("{:x}", Sha256::digest(answer.stdout)),
                    stderr_sha256: format!("{:x}", Sha256::digest([])),
                    stdout_truncated: answer.cut,
                    stderr_truncated: false,
                }),
                task_id: task.task_id,
                run_id: task.run_id,
                student_unit_id: task.student_unit_id,
                exit_code: answer.code,
                signal: answer.signal,
                stdout: String::new(),
                stderr: String::new(),
                diagnostics: String::new(),
                elapsed_ms: 1,
                status: if answer.timed_out {
                    ExecutionStatus::TimedOut
                } else {
                    ExecutionStatus::Completed
                },
                timed_out: answer.timed_out,
                resource_exceeded: false,
                platform_error: false,
                failure: None,
                cancelled: false,
                interrupted: false,
                truncated: answer.cut,
                output_manifest: None,
            }))
        }
        AgentRequest::ReadCapture { stderr, .. } => Some(AgentResponse::CaptureChunk {
            bytes: if stderr { Vec::new() } else { output.to_vec() },
            complete: true,
        }),
        _ => panic!("unexpected request to the guest"),
    }
}

const EXTERNAL: &str = "extern/probe";
const INTERNAL: &str = "network/nmap";

fn exits(code: i32) -> Answer {
    prints(code, b"")
}
fn prints(code: i32, stdout: &'static [u8]) -> Answer {
    Answer {
        code: Some(code),
        stdout,
        ..Answer::default()
    }
}
fn times_out(stdout: &'static [u8]) -> Answer {
    Answer {
        timed_out: true,
        stdout,
        ..Answer::default()
    }
}

/// Describe one test with one second of time and a retry.
fn node(id: &str, operation: &str, requires: &[&str]) -> Value {
    json!({
        "id":id, "operation":operation, "parameters":{},
        "requires":requires.iter().map(|test| json!({"test":test})).collect::<Vec<_>>(),
        "settings":{"timeout_seconds":1,"retries":1,"stdout_bytes":16384,"stderr_bytes":16384}
    })
}
fn exit_code(test: &str, equals: u8) -> Value {
    json!({"tests":[test],"predicate":{"exit_code":{"equals":equals}}})
}
fn prints_42(test: &str) -> Value {
    json!({"tests":[test],"predicate":{"regex":{"field":"stdout","pattern":"^42"}}})
}

/// Freeze a run of one student with the given tests and checks.
fn class(nodes: Vec<Value>, checks: Value) -> Class {
    class_with_program(nodes, checks, b"#!/bin/sh\n")
}
/// Freeze the same run with a given program for both test operations.
fn class_with_program(nodes: Vec<Value>, checks: Value, program: &[u8]) -> Class {
    let fixture = crate::planning::tests::Fixture::new();
    fixture.configure_standalone_bash();
    let mut plan =
        serde_json::to_value(fixture.compile_for(&["student-01".into()]).unwrap()).unwrap();
    let file = "files/extern/probe";
    let reference = FileReference::new(file.to_owned().try_into().unwrap(), program);
    let digest = &reference.sha256;
    fs::write(fixture.catalog().join("probe"), program).unwrap();
    for (id, implementation) in [(EXTERNAL, "external"), (INTERNAL, "native")] {
        plan["plan"]["operations"][id] = json!({
            "id":id, "implementation":implementation, "interface":"single_v1", "flags":[],
            "capability":"module.standalone-cli/v1",
            "parameters":{"disk_id":{"kind":"text","cardinality":"one"}},
            "binary":{"package":"probe","build":"1","sha256":digest},
        });
    }
    plan["plan"]["operations"][EXTERNAL]["project_executable"] = json!(reference);
    Class::with(fixture, plan, nodes, checks, &[(file, program)])
}

/// Run the class and return the values of its checks. An empty value is pending.
fn grade(
    class: &mut Class,
    answer: impl Fn(&ExecuteTaskRequest) -> Answer + Send + Sync + 'static,
) -> BTreeMap<String, Option<f64>> {
    let provider = Provider {
        answer: Some(Arc::new(answer)),
        ..Provider::default()
    };
    assert_eq!(class.execute(provider), Ok(RunOutcome::Completed));
    checks(class)
}
fn checks(class: &Class) -> BTreeMap<String, Option<f64>> {
    crate::grading::evaluate_run(&class.run())
        .unwrap()
        .remove(0)
        .checks
        .into_iter()
        .map(|(id, result)| {
            assert_eq!(result.value.is_some(), result.state == State::Resolved);
            (id, result.value)
        })
        .collect()
}
fn attention(class: &Class) -> Vec<String> {
    let attention = control::final_state(Ok(RunOutcome::Completed), &class.run()).2;
    let items = attention.unwrap_or_default().items;
    items.into_iter().map(|item| item.test).collect()
}
/// Read the student file and return the entry of one test.
fn student_file(class: &Class, test: &str) -> serde_yaml::Value {
    let bytes = fs::read(class.run().join("student-01.yaml")).unwrap();
    let file: serde_yaml::Value = serde_yaml::from_slice(&bytes).unwrap();
    let tests = file["tests"].as_sequence().unwrap();
    tests
        .iter()
        .find(|item| item["id"] == test)
        .unwrap()
        .clone()
}

/// Return the YAML files below a folder.
fn yaml_files(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .flat_map(|path| {
            if path.is_dir() {
                yaml_files(&path)
            } else {
                vec![path]
            }
        })
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "yaml")
        })
        .collect()
}

#[test]
fn plan_and_student_yaml_contain_no_file_bytes() {
    let mut filtered = node("calculate", EXTERNAL, &[]);
    filtered["filter_grep"] = json!("^kept");
    let mut class = class_with_program(
        vec![filtered],
        json!({"zero":exit_code("calculate", 0)}),
        b"#!/bin/sh\n# MARK-PROGRAM\n",
    );
    grade(&mut class, |_| prints(3, b"MARK-OUTPUT\nkept line\n"));

    let files = yaml_files(&class.run());
    assert!(files.len() > 8, "{files:?}");
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("MARK-"), "{}", path.display());
        // Bytes written as a list of numbers.
        assert!(!text.contains("- 35\n"), "{}", path.display());
    }
    let test = student_file(&class, "calculate");
    assert_eq!(test["diagnosis"], "test exited with code 3");
    let read = |field: &str| fs::read(class.run().join(test[field].as_str().unwrap())).unwrap();
    assert_eq!(test["stdout"], "id-student-01/id-calculate/stdout");
    assert_eq!(read("stdout"), b"MARK-OUTPUT\nkept line\n");
    assert_eq!(read("stdout_filtered"), b"kept line");
    assert_eq!(read("stderr"), b"");
}

#[test]
fn two_megabyte_executable_runs_from_its_reference() {
    let mut program = b"#!/bin/sh\n".to_vec();
    program.resize(2 * 1024 * 1024, b'#');
    let mut class = class_with_program(
        vec![node("calculate", EXTERNAL, &[])],
        json!({"zero":exit_code("calculate", 0)}),
        &program,
    );
    // The fake guest checks the program that it receives.
    assert_eq!(grade(&mut class, |_| exits(0))["zero"], Some(1.0));
    let run = class.run();
    assert_eq!(fs::read(run.join("files/extern/probe")).unwrap(), program);
    assert!(!run.join("runtime/staging/plan").exists());
    let plan = fs::metadata(run.join("snapshots/effective-plan.yaml")).unwrap();
    assert!(plan.len() < 100_000, "{} bytes", plan.len());
}

#[test]
fn test_timeout_matches_saved_partial_output() {
    let mut class = class(
        vec![node("calculate", EXTERNAL, &[])],
        json!({
            "correct":prints_42("calculate"),
            "slow":{"tests":["calculate"],"predicate":{"timed_out":{"equals":true}}},
            "fast":{"tests":["calculate"],"predicate":{"timed_out":{"equals":false}}},
        }),
    );
    let checks = grade(&mut class, |_| times_out(b"42\n"));
    assert_eq!(checks["correct"], Some(1.0));
    assert_eq!(checks["slow"], Some(1.0));
    assert_eq!(checks["fast"], Some(0.0));
    assert!(attention(&class).is_empty());
}

#[test]
fn test_timeout_does_not_meet_exit_code_zero() {
    let mut class = class(
        vec![node("calculate", EXTERNAL, &[])],
        json!({"zero":exit_code("calculate", 0),"shell":exit_code("calculate", 124)}),
    );
    let checks = grade(&mut class, |_| times_out(b""));
    assert_eq!(checks["zero"], Some(0.0));
    // 124 is what a shell reports. This program never returned a code.
    assert_eq!(checks["shell"], Some(0.0));
}

#[test]
fn correct_output_without_finishing_does_not_meet_both_checks() {
    let mut class = class(
        vec![node("calculate", EXTERNAL, &[])],
        json!({"finished":exit_code("calculate", 0),"correct":prints_42("calculate")}),
    );
    let checks = grade(&mut class, |_| times_out(b"42\n"));
    assert_eq!(checks["correct"], Some(1.0));
    assert_eq!(checks["finished"], Some(0.0));
}

#[test]
fn internal_test_can_report_its_own_time_limit() {
    let timed_out = json!({"tests":["probe"],"predicate":{"timed_out":{"equals":true}}});
    for (operation, expected) in [(INTERNAL, 1.0), (EXTERNAL, 0.0)] {
        let mut class = class(
            vec![node("probe", operation, &[])],
            json!({"timed-out":timed_out,"six":exit_code("probe", 6)}),
        );
        let checks = grade(&mut class, |_| exits(6));
        assert_eq!(checks["timed-out"], Some(expected), "{operation}");
        assert_eq!(checks["six"], Some(1.0));
    }
}

/// The VM start and the copies take longer than the time of the test.
#[test]
fn three_second_limit_excludes_vm_start_and_file_copies() {
    let mut first = node("first", EXTERNAL, &[]);
    first["settings"]["timeout_seconds"] = 3.into();
    let mut later = first.clone();
    later["id"] = "later".into();
    let mut class = class(vec![first, later], json!({"first":exit_code("first", 0)}));
    let limits = Arc::new(Mutex::new(Vec::new()));
    let seen = limits.clone();
    let provider = Provider {
        boot_delay: Duration::from_millis(1600),
        copy_delay: Duration::from_millis(1600),
        answer: Some(Arc::new(move |task| {
            seen.lock()
                .unwrap()
                .push(task.standalone.as_ref().unwrap().timeout_ms);
            exits(0)
        })),
        ..Provider::default()
    };
    assert_eq!(class.execute(provider), Ok(RunOutcome::Completed));
    assert_eq!(*limits.lock().unwrap(), [3000, 3000]);
    assert_eq!(checks(&class)["first"], Some(1.0));
}

#[test]
fn retry_gets_the_full_test_time() {
    let mut class = class(
        vec![node("calculate", EXTERNAL, &[])],
        json!({"finished":exit_code("calculate", 0)}),
    );
    let limits = Arc::new(Mutex::new(Vec::new()));
    let seen = limits.clone();
    let checks = grade(&mut class, move |task| {
        let launch = task.standalone.as_ref().unwrap();
        seen.lock().unwrap().push(launch.timeout_ms);
        if launch.attempt == 1 {
            std::thread::sleep(Duration::from_millis(700));
            return Answer {
                lost: true,
                ..Answer::default()
            };
        }
        exits(0)
    });
    assert_eq!(*limits.lock().unwrap(), [1000, 1000]);
    assert_eq!(checks["finished"], Some(1.0));
}

#[test]
fn test_timeout_is_not_retried() {
    let mut class = class(vec![node("calculate", EXTERNAL, &[])], json!({}));
    grade(&mut class, |_| times_out(b""));
    assert_eq!(class.outcomes().len(), 1);
    assert_eq!(class.count("create"), 1);
}

#[test]
fn program_using_several_cores_is_limited_by_elapsed_time() {
    let limits = test_limits(3, 2);
    assert_eq!(limits.wall, Duration::from_secs(3));
    assert!(limits.cpu_seconds > 3 * 2);
}

/// The example of the plan: a program is compiled, and then it is run.
fn compile_and_run() -> Class {
    class(
        vec![
            node("compile", EXTERNAL, &[]),
            node("run", EXTERNAL, &["compile"]),
        ],
        json!({"compiles":exit_code("compile", 0),"correct":prints_42("run")}),
    )
}

#[test]
fn failed_compile_makes_the_dependent_check_not_met() {
    for answer in [exits(1), times_out(b"")] {
        let mut class = compile_and_run();
        let checks = grade(&mut class, move |task| {
            assert_eq!(task.task_id, "compile");
            answer.clone()
        });
        assert_eq!(checks["compiles"], Some(0.0));
        assert_eq!(checks["correct"], Some(0.0));
        assert!(attention(&class).is_empty());
    }
}

#[test]
fn guest_lost_while_compiling_leaves_both_checks_pending() {
    let mut class = compile_and_run();
    let checks = grade(&mut class, |_| Answer {
        lost: true,
        ..Answer::default()
    });
    assert_eq!(checks["compiles"], None);
    assert_eq!(checks["correct"], None);
    assert_eq!(attention(&class), ["compile"]);
}

/// Save a result directly, as if the test had ended that way.
fn save(class: &mut Class, test: &str, outcome: &str, reason: Option<&str>) {
    let time = Utc::now();
    let attempt = json!({
        "student":"student-01", "test":test, "number":1, "prerequisites":[],
        "started_at":time, "finished_at":time, "outcome":outcome, "reason_code":reason,
        "exit_code":null, "stdout":[], "stderr":[], "stdout_truncated":false,
        "stderr_truncated":false, "artifacts":[], "evaluation":null,
        "standalone":false, "signal":null, "process_diagnostic":null,
        "runner_exit_code":null, "runner_signal":null, "child_result":null
    });
    let writer = class.writer.as_mut().unwrap();
    writer
        .commit_attempt(serde_json::from_value(attempt).unwrap())
        .unwrap();
}

#[test]
fn failed_transfer_leaves_the_dependent_check_pending() {
    let mut class = class(
        vec![
            node("transfer", "delivery/transfer", &[]),
            node("run", EXTERNAL, &["transfer"]),
        ],
        json!({"correct":prints_42("run")}),
    );
    save(
        &mut class,
        "transfer",
        "timed_out",
        Some("infrastructure_timeout"),
    );
    let checks = grade(&mut class, |_| panic!("the test cannot run"));
    assert_eq!(checks["correct"], None);
    assert_eq!(attention(&class), ["transfer"]);
}

#[test]
fn mixed_causes_stay_pending() {
    let mut class = class(
        vec![
            node("compile", EXTERNAL, &[]),
            node("prepare", EXTERNAL, &[]),
            node("run", EXTERNAL, &["compile", "prepare"]),
        ],
        json!({"correct":prints_42("run")}),
    );
    let checks = grade(&mut class, |task| match task.task_id.as_str() {
        "compile" => exits(1),
        _ => exits(107),
    });
    assert_eq!(checks["correct"], None);
    assert_eq!(attention(&class), ["prepare"]);
}

#[test]
fn invalid_json_is_not_met_for_any_test() {
    for operation in [INTERNAL, EXTERNAL] {
        let mut class = class(
            vec![node("probe", operation, &[])],
            json!({"row":{"tests":["probe"],"predicate":{
                "json_path":{"field":"stdout","path":"$.rows[?(@.ok == true)]"}
            }}}),
        );
        let checks = grade(&mut class, |_| prints(0, b"not json"));
        assert_eq!(checks["row"], Some(0.0), "{operation}");
    }
}

fn endless(_: &ExecuteTaskRequest) -> Answer {
    Answer {
        cut: true,
        ..times_out(b"42\n42\n")
    }
}

#[test]
fn endless_output_is_judged_using_the_saved_part() {
    let mut class = class(
        vec![node("calculate", EXTERNAL, &[])],
        json!({"correct":prints_42("calculate")}),
    );
    assert_eq!(grade(&mut class, endless)["correct"], Some(1.0));
}

#[test]
fn cut_output_is_reported_in_the_student_file() {
    let mut class = class(
        vec![
            node("calculate", EXTERNAL, &[]),
            node("complete", EXTERNAL, &[]),
        ],
        json!({}),
    );
    grade(&mut class, |task| match task.task_id.as_str() {
        "calculate" => endless(task),
        _ => exits(0),
    });
    let test = student_file(&class, "calculate");
    assert_eq!(test["outcome"], "timed_out");
    assert_eq!(
        test["diagnosis"],
        "stdout was cut at 6 bytes; test timed out"
    );
    assert_eq!(
        test["output_cut"],
        serde_yaml::from_str::<serde_yaml::Value>("[stdout]").unwrap()
    );
    assert!(student_file(&class, "complete").get("output_cut").is_none());
}

#[test]
fn output_cut_check_distinguishes_stdout_and_stderr() {
    let cut = |field: &str, equals: bool| json!({"tests":["calculate"],"predicate":{"output_cut":{"field":field,"equals":equals}}});
    let mut class = class(
        vec![node("calculate", EXTERNAL, &[])],
        json!({
            "stdout-complete":cut("stdout", false), "stdout-cut":cut("stdout", true),
            "stderr-complete":cut("stderr", false)
        }),
    );
    let checks = grade(&mut class, endless);
    assert_eq!(checks["stdout-complete"], Some(0.0));
    assert_eq!(checks["stdout-cut"], Some(1.0));
    assert_eq!(checks["stderr-complete"], Some(1.0));
}

/// A test that receives the disks found by an earlier one, without requiring it.
fn inventory_and_probe(expected_code: u8) -> Class {
    let mut probe = node("probe", EXTERNAL, &[]);
    probe["parameters"]["disk_id"] = json!({"from_result":{
        "test":"inventory", "field":"$.stdout", "jsonpath":"$.disks[?(@.os == \"arch\")].id"
    }});
    class(
        vec![node("inventory", INTERNAL, &[]), probe],
        json!({"probe":exit_code("probe", expected_code)}),
    )
}
/// Give one answer to `inventory`, and check what `probe` receives.
fn probe_receives(
    class: &mut Class,
    inventory: Answer,
    expected: &'static [&'static str],
    probe: Answer,
) -> Option<f64> {
    grade(class, move |task| {
        if task.task_id == "inventory" {
            return inventory.clone();
        }
        assert_eq!(task.argv, expected);
        probe.clone()
    })["probe"]
}

#[test]
fn test_without_an_earlier_value_runs_and_its_result_is_judged() {
    let mut class = inventory_and_probe(0);
    let result = probe_receives(&mut class, prints(0, br#"{"disks":[]}"#), &[], exits(2));
    assert_eq!(result, Some(0.0));
    assert_eq!(
        student_file(&class, "probe")["diagnosis"],
        "test inventory produced no value for disk_id"
    );
    assert!(attention(&class).is_empty());
}

#[test]
fn several_values_are_all_passed_to_the_test() {
    let result = probe_receives(
        &mut inventory_and_probe(2),
        prints(
            0,
            br#"{"disks":[{"os":"arch","id":"disk-0"},{"os":"arch","id":"disk-1"}]}"#,
        ),
        &["--disk_id", "disk-0", "--disk_id", "disk-1"],
        exits(2),
    );
    assert_eq!(result, Some(1.0));
}

#[test]
fn value_is_read_from_a_test_with_a_nonzero_code() {
    let result = probe_receives(
        &mut inventory_and_probe(0),
        prints(4, br#"{"disks":[{"os":"arch","id":"disk-0"}]}"#),
        &["--disk_id", "disk-0"],
        exits(0),
    );
    assert_eq!(result, Some(1.0));
}

#[test]
fn test_needing_a_value_lost_by_the_infrastructure_stays_pending() {
    let lost = Answer {
        lost: true,
        ..Answer::default()
    };
    for answer in [lost, exits(108)] {
        let mut class = inventory_and_probe(0);
        let result = grade(&mut class, move |task| {
            assert_eq!(task.task_id, "inventory");
            answer.clone()
        });
        assert_eq!(result["probe"], None);
        assert_eq!(attention(&class), ["inventory"]);
    }
}

#[test]
fn reserved_code_is_pending_and_needs_attention() {
    let crashed = Answer {
        signal: Some(libc::SIGSEGV),
        ..Answer::default()
    };
    for operation in [INTERNAL, EXTERNAL] {
        for answer in [prints(107, b"42"), exits(119), crashed.clone()] {
            let mut class = class(
                vec![node("probe", operation, &[])],
                json!({"zero":exit_code("probe", 0),"text":prints_42("probe")}),
            );
            let checks = grade(&mut class, move |_| answer.clone());
            assert_eq!(checks["zero"], None, "{operation}");
            assert_eq!(checks["text"], None, "{operation}");
            assert_eq!(attention(&class), ["probe"]);
        }
    }
}

#[test]
fn check_for_an_exact_reserved_code_is_met() {
    for operation in [INTERNAL, EXTERNAL] {
        let mut class = class(
            vec![node("probe", operation, &[])],
            json!({"expected":exit_code("probe", 102),"other":exit_code("probe", 103)}),
        );
        let checks = grade(&mut class, |_| exits(102));
        assert_eq!(checks["expected"], Some(1.0), "{operation}");
        assert_eq!(checks["other"], None);
    }
}

/// `bash/run` ends with code 0 and reports the code of the program separately.
#[test]
fn student_program_can_return_any_code() {
    for (code, signal) in [(Some(101), None), (Some(255), None), (None, Some(9))] {
        let mut class = class(
            vec![node("submission", "bash/run", &[])],
            json!({"zero":exit_code("submission", 0),"same":exit_code("submission", 101)}),
        );
        let time = Utc::now();
        let child = json!({"schema_version":1,"exit_code":code,"signal":signal});
        let attempt = json!({
            "student":"student-01", "test":"submission", "number":1, "prerequisites":[],
            "started_at":time, "finished_at":time, "outcome":"completed", "reason_code":null,
            "exit_code":code, "signal":signal, "stdout":[], "stderr":[],
            "stdout_truncated":false, "stderr_truncated":false, "evaluation":null,
            "standalone":true, "process_diagnostic":null, "runner_exit_code":0,
            "runner_signal":null, "child_result":child,
            "artifacts":[{
                "role":thot_core::native_test::CHILD_RESULT_ROLE, "source_path":thot_core::native_test::CHILD_RESULT_PATH,
                "bytes":serde_json::to_vec(&child).unwrap()
            }]
        });
        let writer = class.writer.as_mut().unwrap();
        writer
            .commit_attempt(serde_json::from_value(attempt).unwrap())
            .unwrap();
        let checks = checks(&class);
        assert_eq!(checks["zero"], Some(0.0));
        assert_eq!(checks["same"], Some(f64::from(code == Some(101))));
        assert!(attention(&class).is_empty());
    }
}
