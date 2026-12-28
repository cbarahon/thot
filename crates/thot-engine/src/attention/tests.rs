use super::*;
use serde_json::json;

/// Outcome, reason code and exit code of one attempt.
type SavedAttempt<'a> = (&'a str, Option<&'a str>, i32);

/// Build a student from the attempts of each test.
fn student(tests: &[(&str, &[SavedAttempt])]) -> Expedient {
    let stream = json!({"path":"","bytes":0,"truncated":false,"sha256":""});
    let time = "2026-12-27T10:00:00Z";
    let tests = tests
        .iter()
        .map(|(test, attempts)| {
            let attempts = attempts
                .iter()
                .enumerate()
                .map(|(index, (outcome, reason, exit_code))| {
                    json!({
                        "number":index + 1, "prerequisites":[], "started_at":time,
                        "finished_at":time, "outcome":outcome, "reason_code":reason,
                        "exit_code":exit_code, "stdout":stream, "stderr":stream,
                        "evaluation":null
                    })
                })
                .collect::<Vec<_>>();
            (test.to_string(), json!(attempts))
        })
        .collect::<serde_json::Map<_, _>>();
    serde_json::from_value(json!({
        "schema_version":"thot.expedient/v1", "student_id":"ana", "assignment":null,
        "availability":{}, "tests":tests, "evaluation":null
    }))
    .unwrap()
}

fn plan(tests: &[&str]) -> Vec<Node> {
    crate::test_plan::nodes(tests.iter().map(|id| json!({ "id": id })).collect())
}

#[test]
fn failed_check_does_not_need_attention() {
    let ana = student(&[
        ("wrong", &[("completed", Some("test_failure"), 1)]),
        ("absent", &[("missing", Some("confirmed_not_delivered"), 1)]),
        ("dependent", &[("blocked", None, 1)]),
        ("too-slow", &[("timed_out", Some("test_timeout"), 124)]),
        ("unmatched", &[("skipped", None, 0)]),
        (
            "no-address",
            &[("invalid_input", Some("student_input_unavailable"), 1)],
        ),
        (
            "retried",
            &[
                ("platform_error", Some("retryable_transport"), 1),
                ("completed", None, 0),
            ],
        ),
    ]);
    let plan = plan(&[
        "wrong",
        "absent",
        "dependent",
        "too-slow",
        "unmatched",
        "no-address",
        "retried",
    ]);
    assert_eq!(needs_attention(&plan, &ana), []);
}

#[test]
fn infrastructure_faults_and_absent_results_need_attention() {
    let ana = student(&[
        ("vm", &[("platform_error", Some("retryable_transport"), 1)]),
        ("old-record", &[("inaccessible", None, 1)]),
        (
            "slow",
            &[("timed_out", Some("infrastructure_timeout"), 124)],
        ),
        ("broken", &[("platform_error", Some("test_crash"), 1)]),
    ]);
    let items = needs_attention(
        &plan(&["vm", "old-record", "slow", "broken", "never-run"]),
        &ana,
    );
    assert_eq!(
        items
            .iter()
            .map(|item| (item.test.as_str(), item.reason_code))
            .collect::<Vec<_>>(),
        [
            ("vm", ReasonCode::RetryableTransport),
            ("old-record", ReasonCode::InfrastructureFailure),
            ("slow", ReasonCode::InfrastructureTimeout),
            ("broken", ReasonCode::TestCrash),
            ("never-run", ReasonCode::InfrastructureFailure),
        ]
    );
    let mut attention = Attention::new(items);
    assert_eq!(attention.to_string(), "1 student needs attention: ana");
    attention.items.push(AttentionItem {
        student_id: "bo".into(),
        test: "vm".into(),
        reason_code: ReasonCode::InfrastructureFailure,
    });
    assert_eq!(
        Attention::new(attention.items).to_string(),
        "2 students need attention: ana, bo"
    );
}
