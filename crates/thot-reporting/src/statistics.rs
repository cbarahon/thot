//! Build Thot report matrices, delivery summaries, and statistics from run evidence.
//! Original implementation: Carlos, 2026-11-02. Migrated by Codex on 2026-12-15.

use chrono::Utc;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use crate::{
    saved::{Run, Student},
    tables::Report,
};

struct DeliveryData {
    delivery_id: String,
    filename: String,
    student_count: i64,
    status: String,
    report: Value,
}

#[derive(Clone)]
struct ExpedientData {
    expedient_id: String,
    delivery_filename: String,
    report: Value,
}

/// Build the run history rows from `runs`, ordered newest first.
pub(crate) fn runs(runs: impl Iterator<Item = crate::Result<Run>>) -> crate::Result<Value> {
    let mut result = Vec::new();
    for run in runs {
        let run = run?;
        let run_id = &run.status.run_id;
        let project_id = &run.plan["project_id"];
        let status = &run.status.state;
        let created_at = run.created_at();
        let data = expedients(&run);
        let deliveries = group_deliveries(&run, &data);
        let test_names = run.columns("tests");
        let active = run.status.active();
        let mut counts = TestCounts::default();
        let mut started_at = None::<String>;
        for delivery in &deliveries {
            let by_name = delivery_test_statuses(&delivery.report);
            for test_name in &test_names {
                let status = by_name.get(test_name).copied().unwrap_or("not_run");
                match status {
                    "not_run" | "pending" | "queued" => counts.pending += 1,
                    "running" => counts.running += 1,
                    status => {
                        counts.finished += 1;
                        if is_error_status(status) {
                            counts.finished_with_errors += 1;
                        } else {
                            counts.finished_without_errors += 1;
                        }
                    }
                }
            }
            if let Some(value) = delivery.report["started_at"].as_str() {
                choose_earlier(&mut started_at, value);
            }
        }
        if started_at.is_none() {
            started_at = Some(created_at.clone());
        }
        let visible_finished_at = (!active).then(|| run.status.updated_at.to_rfc3339());
        let duration_ms = started_at.as_deref().and_then(|start| {
            let start = parse_time(start)?;
            let end = if active {
                Utc::now()
            } else {
                parse_time(visible_finished_at.as_deref()?)?
            };
            // The time between the end of the run and a retry is not work.
            let idle: i64 = run
                .retries
                .iter()
                .map(|retry| {
                    let from = parse_time(&retry.run_finished_at.to_rfc3339())?.max(start);
                    let to = parse_time(&retry.started_at.to_rfc3339())?;
                    Some((to - from).num_milliseconds().max(0))
                })
                .sum::<Option<i64>>()?;
            Some(((end - start).num_milliseconds() - idle).max(0) as u64)
        });
        let mut run_report = json!({
            "run_id": run_id,
            "project_id": project_id,
            "status": status,
            // Null means the whole class.
            "selected_students": run.plan["selection"],
            // Null means unknown: the run has not completed or is from an earlier version.
            "students_needing_attention":
                run.status.attention.as_ref().map(|attention| attention.students),
            "started_at": started_at,
            "finished_at": visible_finished_at,
            "duration_ms": duration_ms,
            // Null means that `thot run retry` was not used.
            "last_retry_at": run.retries.last().map(|retry| retry.started_at.to_rfc3339()),
            "tests_pending": counts.pending,
            "tests_running": counts.running,
            "tests_finished": counts.finished,
            "tests_finished_without_errors": counts.finished_without_errors,
            "tests_finished_with_errors": counts.finished_with_errors,
        });
        if active {
            run_report["deliveries"] = json!(
                deliveries
                    .iter()
                    .map(|delivery| delivery_progress(delivery, &test_names))
                    .collect::<Vec<_>>()
            );
        }
        result.push(run_report);
    }
    Ok(json!({"runs": result}))
}

/// Summarize the assigned files in `run` using the requested delivery `view`.
fn deliveries(run: &Run, expedients: &[ExpedientData], view: Report) -> Value {
    let test_names = run.columns("tests");
    let check_names = run.columns("checks");
    let deliveries = group_deliveries(run, expedients);
    let rows = deliveries
        .iter()
        .map(|delivery| {
            let delivery_test_statuses = delivery_test_statuses(&delivery.report);
            let tests = test_names
                .iter()
                .map(|name| {
                    let status = delivery_test_statuses
                        .get(name)
                        .copied()
                        .map(test_status_label)
                        .unwrap_or("pending");
                    (name.clone(), json!(status))
                })
                .collect::<serde_json::Map<_, _>>();
            let checks = check_names
                .iter()
                .map(|name| {
                    let result = delivery.report["checks"].as_array().and_then(|rows| {
                        rows.iter()
                            .find(|row| row["name"].as_str() == Some(name.as_str()))
                    });
                    let label = result.map(check_status_label).unwrap_or("pending");
                    (name.clone(), json!(label))
                })
                .collect::<serde_json::Map<_, _>>();
            let tests_passed = tests.values().filter(|value| *value == "pass").count();
            let tests_failed = tests.values().filter(|value| *value == "error").count();
            let checks_passed = checks.values().filter(|value| *value == "pass").count();
            let checks_failed = checks.values().filter(|value| *value == "error").count();
            let mut row = json!({
                "delivery_id": delivery.delivery_id,
                "filename": delivery.filename,
                "student_count": delivery.student_count,
                "tests_passed": tests_passed,
                "tests_failed": tests_failed,
                "checks_passed": checks_passed,
                "checks_failed": checks_failed,
            });
            if view == Report::DeliveryTests {
                row["tests"] = Value::Object(tests);
            }
            if view == Report::DeliveryChecks {
                row["checks"] = Value::Object(checks);
            }
            row
        })
        .collect::<Vec<_>>();
    json!({
        "run_id": run.status.run_id,
        "deliveries": rows,
        "test_names": test_names,
        "check_names": check_names,
    })
}

/// Summarize test `name` from committed or running `expedients` and frozen metadata in `run`.
fn test_statistic(name: &str, run: &Run, expedients: &[ExpedientData]) -> Value {
    let definition = run.node(name);
    let timeout_seconds = definition["settings"]["timeout_seconds"].as_u64();
    let mut passed = 0;
    let mut failed = 0;
    let mut errors = 0;
    let mut skipped = 0;
    let mut pending = 0;
    let mut running = 0;
    let mut observed_signals = 0;
    let mut unavailable = 0;
    let mut runner_errors = 0;
    let mut durations = Vec::new();
    for expedient in expedients {
        let result = expedient.report["test_results"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["test_id"].as_str() == Some(name));
        let status = result
            .and_then(|row| row["status"].as_str())
            .unwrap_or("not_run");
        match status {
            "passed" => passed += 1,
            "failed" | "timed_out" => failed += 1,
            "input_unavailable" | "not_delivered" => unavailable += 1,
            "error" | "cancelled" => errors += 1,
            "skipped" => skipped += 1,
            "running" => running += 1,
            _ => pending += 1,
        }
        if let Some(result) = result {
            observed_signals += usize::from(status == "failed" && result["signal"].is_i64());
            runner_errors += usize::from(status == "error" && result["runner_exit_code"].is_i64());
        }
        if let Some(duration) = result.and_then(|row| row["duration_ms"].as_u64()) {
            durations.push(duration as f64);
        }
    }
    let completed = passed + failed + errors;
    let success_rate_percent = percentage(passed, completed);
    let duration_summary = numeric_summary(&mut durations);
    let mut signals = Vec::new();
    if completed > 0 && passed == 0 {
        signals.push(
            "no expedient passed; verify test setup, assumptions, and prerequisites".to_owned(),
        );
    }
    if completed >= 3 && passed == completed {
        signals.push(
            "all observed expedients passed; the test may have low discriminative power".to_owned(),
        );
    }
    if expedients.len() >= 3 && skipped * 2 >= expedients.len() {
        signals.push(
            "at least half of expedients skipped this test; review its prerequisites".to_owned(),
        );
    }
    if duration_summary
        .avg
        .is_some_and(|average| average >= 30_000.0)
    {
        signals.push("average execution time is at least 30 seconds".to_owned());
    }
    if let (Some(timeout), Some(p95)) = (timeout_seconds, duration_summary.p95)
        && p95 >= timeout as f64 * 800.0
    {
        signals.push("95th percentile is within 20% of the configured timeout".to_owned());
    }
    json!({
        "name": name,
        "test_reference": definition["operation"],
        "timeout_seconds": timeout_seconds,
        "total_expedients": expedients.len(),
        "completed_successfully": passed,
        "failed": failed,
        "errors": errors,
        "inputs_unavailable": unavailable,
        "runner_errors": runner_errors,
        "observed_signals": observed_signals,
        "skipped": skipped,
        "pending": pending,
        "running": running,
        "success_rate_percent": success_rate_percent,
        "duration_samples": duration_summary.count,
        "avg_duration_ms": duration_summary.avg,
        "median_duration_ms": duration_summary.median,
        "p95_duration_ms": duration_summary.p95,
        "max_duration_ms": duration_summary.max,
        "signals": signals,
    })
}

/// Summarize outcomes for check `name` over the supplied `expedients`.
fn check_statistic(name: &str, expedients: &[ExpedientData]) -> Value {
    let mut passed = 0;
    let mut failed = 0;
    let mut errors = 0;
    let mut pending = 0;
    let mut durations = Vec::new();
    for expedient in expedients {
        let result = find_named_result(&expedient.report["checks"], name);
        match result {
            Some(row) if !row["err"].is_null() => errors += 1,
            Some(row) if row["result"].as_i64() == Some(1) => passed += 1,
            Some(row) if row["result"].as_i64() == Some(0) => failed += 1,
            _ => pending += 1,
        }
        if let Some(duration) = result.and_then(|row| row["duration_ms"].as_u64()) {
            durations.push(duration as f64);
        }
    }
    let completed = passed + failed + errors;
    let success_rate_percent = percentage(passed, passed + failed);
    let duration_summary = numeric_summary(&mut durations);
    let mut signals = Vec::new();
    if completed > 0 && passed == 0 {
        signals.push("no expedient passed; review the check rule or its source test".to_owned());
    }
    if completed >= 3 && passed == completed {
        signals.push(
            "all observed expedients passed; the check may have low discriminative power"
                .to_owned(),
        );
    }
    if errors > 0 {
        signals.push("one or more check evaluations returned errors".to_owned());
    }
    if duration_summary
        .avg
        .is_some_and(|average| average >= 30_000.0)
    {
        signals.push("average check evaluation time is at least 30 seconds".to_owned());
    }
    json!({
        "name": name,
        "total_expedients": expedients.len(),
        "completed_successfully": passed,
        "failed": failed,
        "errors": errors,
        "pending": pending,
        "running": 0,
        "success_rate_percent": success_rate_percent,
        "duration_samples": duration_summary.count,
        "avg_duration_ms": duration_summary.avg,
        "median_duration_ms": duration_summary.median,
        "p95_duration_ms": duration_summary.p95,
        "max_duration_ms": duration_summary.max,
        "signals": signals,
    })
}

/// Summarize scores for rubric `name` over the supplied `expedients`.
fn rubric_statistic(name: &str, expedients: &[ExpedientData]) -> Value {
    let mut calculated = 0;
    let mut errors = 0;
    let mut pending = 0;
    let mut scores = Vec::new();
    let mut durations = Vec::new();
    for expedient in expedients {
        let result = find_named_result(rubric_results(&expedient.report), name);
        match result {
            Some(row) if !row["err"].is_null() => errors += 1,
            Some(row) if row["result"].as_f64().is_some() => {
                calculated += 1;
                scores.push(row["result"].as_f64().unwrap_or_default());
            }

            _ => pending += 1,
        }
        if let Some(duration) = result.and_then(|row| row["duration_ms"].as_u64()) {
            durations.push(duration as f64);
        }
    }
    let score_summary = numeric_summary(&mut scores);
    let duration_summary = numeric_summary(&mut durations);
    let mut signals = Vec::new();
    if !expedients.is_empty() && calculated == 0 && errors > 0 {
        signals.push(
            "no rubric mark was calculated; inspect rubric errors and required checks".to_owned(),
        );
    }
    if score_summary.count >= 3 && score_summary.min == score_summary.max {
        signals.push(
            "all calculated marks are identical; the rubric may have low discrimination".to_owned(),
        );
    }
    if errors > 0 {
        signals.push("one or more rubric calculations returned errors".to_owned());
    }
    if duration_summary
        .avg
        .is_some_and(|average| average >= 30_000.0)
    {
        signals.push("average rubric calculation time is at least 30 seconds".to_owned());
    }
    json!({
        "name": name,
        "total_expedients": expedients.len(),
        "completed_successfully": calculated,
        "failed": errors,
        "errors": errors,
        "pending": pending,
        "running": 0,
        "score_samples": score_summary.count,
        "avg_score": score_summary.avg,
        "median_score": score_summary.median,
        "p10_score": score_summary.p10,
        "p90_score": score_summary.p90,
        "min_score": score_summary.min,
        "max_score": score_summary.max,
        "stddev_score": score_summary.stddev,
        "duration_samples": duration_summary.count,
        "avg_duration_ms": duration_summary.avg,
        "p95_duration_ms": duration_summary.p95,
        "max_duration_ms": duration_summary.max,
        "signals": signals,
    })
}

/// Find the row identified by `name` in the list `value`.
fn find_named_result<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value
        .as_array()?
        .iter()
        .find(|row| row["name"].as_str() == Some(name))
}

/// Build a test matrix for `expedients` with columns ordered by `names`.
fn test_matrix(names: &[String], expedients: &[ExpedientData]) -> Value {
    let rows = expedients
        .iter()
        .map(|expedient| {
            let results = names
                .iter()
                .map(|name| {
                    let row = expedient.report["test_results"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|row| row["test_id"].as_str() == Some(name));
                    if let Some(reason) = row
                        .filter(|r| r["status"] == "input_unavailable")
                        .and_then(|r| r["reason_code"].as_str())
                        .filter(|reason| *reason == "student_input_unavailable")
                    {
                        let diagnostic = row
                            .and_then(|row| row["process_diagnostic"].as_str())
                            .unwrap_or(reason);
                        return (name.clone(), json!(diagnostic));
                    }
                    let mut value = row
                        .and_then(|row| row["status"].as_str())
                        .map(test_matrix_marker)
                        .unwrap_or_default()
                        .to_owned();
                    if row.is_some_and(|row| !crate::saved::array(&row["output_cut"]).is_empty()) {
                        value.push_str(" (output cut)");
                    }
                    (name.clone(), json!(value))
                })
                .collect::<serde_json::Map<_, _>>();
            json!({
                "expedient_id": expedient.expedient_id,
                "delivery_filename": expedient.delivery_filename,
                "values": results,
            })
        })
        .collect::<Vec<_>>();
    json!({"columns": names, "rows": rows})
}

/// Build a check matrix for `expedients` with columns ordered by `names`.
fn check_matrix(names: &[String], expedients: &[ExpedientData]) -> Value {
    let rows = expedients
        .iter()
        .map(|expedient| {
            let results = names
                .iter()
                .map(|name| {
                    let row = find_named_result(&expedient.report["checks"], name);
                    let value = row
                        .and_then(|r| r["reason_code"].as_str())
                        .filter(|reason| *reason == "student_input_unavailable")
                        .map(|_| "Input")
                        .or_else(|| row.map(check_matrix_marker))
                        .unwrap_or_default();
                    (name.clone(), json!(value))
                })
                .collect::<serde_json::Map<_, _>>();
            json!({
                "expedient_id": expedient.expedient_id,
                "delivery_filename": expedient.delivery_filename,
                "values": results,
            })
        })
        .collect::<Vec<_>>();
    json!({"columns": names, "rows": rows})
}

/// Build a rubric matrix for `expedients` with columns ordered by `names`.
fn rubric_matrix(names: &[String], expedients: &[ExpedientData]) -> Value {
    let rows = expedients
        .iter()
        .map(|expedient| {
            let results = names
                .iter()
                .map(|name| {
                    let row = find_named_result(rubric_results(&expedient.report), name);
                    let value = row.map(rubric_matrix_marker).unwrap_or_default();
                    (name.clone(), json!(value))
                })
                .collect::<serde_json::Map<_, _>>();
            json!({
                "expedient_id": expedient.expedient_id,
                "delivery_filename": expedient.delivery_filename,
                "values": results,
            })
        })
        .collect::<Vec<_>>();
    json!({"columns": names, "rows": rows})
}

/// Build a final grade matrix for `expedients` with columns ordered by `names`.
fn evaluation_matrix(names: &[String], expedients: &[ExpedientData]) -> Value {
    let rows = expedients
        .iter()
        .map(|expedient| {
            let results = names
                .iter()
                .map(|name| {
                    let row = find_named_result(&expedient.report["evaluation"]["results"], name);
                    let value = row.map(rubric_matrix_marker).unwrap_or_default();
                    (name.clone(), json!(value))
                })
                .collect::<serde_json::Map<_, _>>();
            json!({
                "expedient_id": expedient.expedient_id,
                "delivery_filename": expedient.delivery_filename,
                "values": results,
            })
        })
        .collect::<Vec<_>>();
    json!({"columns": names, "rows": rows})
}

/// Return the rubric rows in an expedient `report`.
fn rubric_results(report: &Value) -> &Value {
    if report["rubrics"].is_array() {
        &report["rubrics"]
    } else {
        // Read expedients written before rubric results had their own top-level section.
        &report["evaluation"]["results"]
    }
}

/// Map a legacy test `status` to its compact matrix marker.
fn test_matrix_marker(status: &str) -> &'static str {
    match status {
        "passed" => "Ok",
        "not_delivered" => "Missing",
        "timed_out" => "Timeout",
        "failed" | "error" | "cancelled" => "X",
        "running" => "R",
        "not_run" => "Not run",
        _ => "",
    }
}

/// Map the check result `row` to its compact matrix marker.
fn check_matrix_marker(row: &Value) -> &'static str {
    if row["reason_code"] == "student_input_unavailable" {
        "Input"
    } else if !row["err"].is_null() || row["result"].as_i64() == Some(0) {
        "X"
    } else if row["result"].as_i64() == Some(1) {
        "Ok"
    } else {
        ""
    }
}

/// Format the score or diagnostic status of numeric result `row`.
fn rubric_matrix_marker(row: &Value) -> String {
    if !row["err"].is_null() {
        return "X".into();
    }
    let Some(score) = row["result"].as_f64() else {
        return String::new();
    };
    let mut value = format!("{score:.3}");
    while value.ends_with('0') {
        value.pop();
    }
    if value.ends_with('.') {
        value.pop();
    }
    value
}

struct NumericSummary {
    count: usize,
    avg: Option<f64>,
    median: Option<f64>,
    p10: Option<f64>,
    p90: Option<f64>,
    p95: Option<f64>,
    min: Option<f64>,
    max: Option<f64>,
    stddev: Option<f64>,
}

/// Sort the numeric `values` and compute the report statistics.
fn numeric_summary(values: &mut [f64]) -> NumericSummary {
    if values.is_empty() {
        return NumericSummary {
            count: 0,
            avg: None,
            median: None,
            p10: None,
            p90: None,
            p95: None,
            min: None,
            max: None,
            stddev: None,
        };
    }
    values.sort_by(f64::total_cmp);
    let avg = values.iter().sum::<f64>() / values.len() as f64;
    let variance = values
        .iter()
        .map(|value| (value - avg).powi(2))
        .sum::<f64>()
        / values.len() as f64;
    NumericSummary {
        count: values.len(),
        avg: Some(avg),
        median: percentile(values, 50.0),
        p10: percentile(values, 10.0),
        p90: percentile(values, 90.0),
        p95: percentile(values, 95.0),
        min: values.first().copied(),
        max: values.last().copied(),
        stddev: Some(variance.sqrt()),
    }
}

/// Interpolate a `percentile` in the sorted sample `values`.
fn percentile(values: &[f64], percentile: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let index =
        (percentile / 100.0 * (values.len() - 1) as f64).clamp(0.0, (values.len() - 1) as f64);
    let lower = index.floor() as usize;
    let upper = index.ceil() as usize;
    let fraction = index - lower as f64;
    Some(values[lower] * (1.0 - fraction) + values[upper] * fraction)
}

/// Return the percentage that `part` represents out of `total`.
fn percentage(part: usize, total: usize) -> Option<f64> {
    (total > 0).then_some(part as f64 * 100.0 / total as f64)
}

/// Index the test statuses of a delivery `report` by test ID.
fn delivery_test_statuses(report: &Value) -> BTreeMap<String, &str> {
    report["test_results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row["test_id"].as_str()?.to_owned(), row["status"].as_str()?)))
        .collect()
}

/// Summarize progress of a `delivery` across the frozen `test_names`.
fn delivery_progress(delivery: &DeliveryData, test_names: &[String]) -> Value {
    let test_statuses = delivery_test_statuses(&delivery.report);
    let mut pending = 0;
    let mut running = 0;
    let mut failed = 0;
    let mut completed = 0;
    for test_name in test_names {
        let status = test_statuses.get(test_name).copied().unwrap_or("not_run");
        match status {
            "not_run" | "pending" | "queued" => pending += 1,
            "running" => running += 1,
            "passed" => completed += 1,
            _ => failed += 1,
        }
    }
    let status = if delivery.status == "pending" {
        "pending"
    } else if delivery.status == "running" {
        "running"
    } else if failed > 0 || delivery.report["overall_status"] == "completed_with_errors" {
        "failed"
    } else {
        "completed"
    };
    json!({
        "delivery_id": delivery.delivery_id,
        "filename": delivery.filename,
        "status": status,
        "started_at": delivery.report["started_at"],
        "finished_at": delivery.report["finished_at"],
        "tests_pending": pending,
        "tests_running": running,
        "tests_failed": failed,
        "tests_completed": completed,
        "tests_total": test_names.len(),
    })
}

#[derive(Default)]
struct TestCounts {
    pending: usize,
    running: usize,
    finished: usize,
    finished_without_errors: usize,
    finished_with_errors: usize,
}

/// Translate the test `status` into a delivery matrix label.
fn test_status_label(status: &str) -> &'static str {
    match status {
        "passed" => "pass",
        "input_unavailable" | "not_delivered" => "missing",
        "not_run" | "pending" | "queued" => "pending",
        "running" => "running",
        _ => "error",
    }
}

/// Translate a saved `check` row into a delivery matrix label.
fn check_status_label(check: &Value) -> &'static str {
    match check_matrix_marker(check) {
        "Ok" => "pass",
        "X" => "error",
        _ => "pending",
    }
}

/// Identify test `status` values counted as errors in the run history.
fn is_error_status(status: &str) -> bool {
    status != "passed"
}

/// Parse the saved timestamp `value` as UTC.
fn parse_time(value: &str) -> Option<chrono::DateTime<Utc>> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// Update `target` when `candidate` supplies an earlier timestamp.
fn choose_earlier(target: &mut Option<String>, candidate: &str) {
    if target
        .as_deref()
        .and_then(parse_time)
        .zip(parse_time(candidate))
        .is_none_or(|(current, next)| next < current)
    {
        *target = Some(candidate.to_owned());
    }
}

/// Format `run` as the selected matrix or aggregate `report`.
pub(crate) fn build(run: &Run, report: Report) -> Value {
    let all = expedients(run);
    let tested: Vec<_> = all
        .iter()
        .filter(|row| {
            row.report["has_delivery"] == true
                || run.plan["deliveries"]
                    .as_object()
                    .is_some_and(|roles| roles.is_empty())
        })
        .cloned()
        .collect();
    let tests = run.columns("tests");
    let checks = run.columns("checks");
    let rubrics = run.columns("rubrics");
    let grades = run.columns("grades");
    let statistics = match report {
        Report::Runs => unreachable!("run history has a separate entry point"),
        Report::Expedients => {
            return json!({
                "run_id": run.status.run_id,
                "expedient_x_test": test_matrix(&tests, &all),
                "expedient_x_check": check_matrix(&checks, &all),
                "expedient_x_rubric": rubric_matrix(&rubrics, &all),
                "expedient_x_evaluation": evaluation_matrix(&grades, &all),
            });
        }
        Report::DeliveriesSummary | Report::DeliveryTests | Report::DeliveryChecks => {
            return deliveries(run, &all, report);
        }
        Report::TestStats => tests
            .iter()
            .map(|name| test_statistic(name, run, &tested))
            .collect::<Vec<_>>(),
        Report::ChecksStats => checks
            .iter()
            .map(|name| check_statistic(name, &tested))
            .collect(),
        Report::RubricStats => rubrics
            .iter()
            .map(|name| rubric_statistic(name, &tested))
            .collect(),
    };
    json!({"run_id": run.status.run_id, "statistics": statistics})
}

/// Project the report fields used for matrices, statistics and delivery progress in `run`.
fn expedients(run: &Run) -> Vec<ExpedientData> {
    run.students
        .iter()
        .map(|student| {
            let (start, finish) = student.timestamps();
            ExpedientData {
                expedient_id: student.student_id.clone(),
                delivery_filename: student.delivery_names(),
                report: json!({
                    "started_at": start,
                    "finished_at": finish,
                    "has_delivery": !student.assignment.is_empty(),
                    "test_results": run.test_results(student),
                    "checks": run.check_results(student),
                    "rubrics": scores(run, student, "rubrics"),
                    "evaluation": {"results": scores(run, student, "grades")},
                }),
            }
        })
        .collect()
}

/// Read numeric results and infrastructure errors for `section` of one `student` in `run`.
fn scores(run: &Run, student: &Student, section: &str) -> Vec<Value> {
    run.columns(section)
        .into_iter()
        .map(|name| {
            let result = &student.evaluation[section][&name];
            json!({
                "name": name,
                "result": result["value"],
                "err": crate::projection::infrastructure_error(result),
            })
        })
        .collect()
}

/// Group physical deliveries by saved source and locator using the students in `run`.
///
/// For shared files, the first student's row in `expedients` supplies the tests
/// and checks, as in the original delivery report.
fn group_deliveries(run: &Run, expedients: &[ExpedientData]) -> Vec<DeliveryData> {
    let mut grouped = BTreeMap::new();
    for (student, expedient) in run.students.iter().zip(expedients) {
        for (id, assignment) in &student.assignment {
            let (delivery, last_student) = grouped
                .entry((&assignment.source, &assignment.locator))
                .or_insert_with(|| {
                    (
                        DeliveryData {
                            delivery_id: format!("{}:{}", assignment.source, assignment.locator),
                            filename: student.filename(id, assignment).to_owned(),
                            student_count: 0,
                            status: "finished".to_owned(),
                            report: expedient.report.clone(),
                        },
                        None,
                    )
                });
            if *last_student != Some(&student.student_id) {
                delivery.student_count += 1;
                *last_student = Some(&student.student_id);
            }
            if run.status.active() {
                let running = crate::saved::array(&expedient.report["test_results"])
                    .iter()
                    .any(|row| row["status"] == "running");
                if running {
                    delivery.status = "running".into();
                } else if delivery.status != "running" && expedient.report["started_at"].is_null() {
                    delivery.status = "pending".into();
                }
            }
        }
    }
    let mut deliveries: Vec<_> = grouped
        .into_values()
        .map(|(delivery, _)| delivery)
        .collect();
    deliveries.sort_by_cached_key(|row| (row.filename.to_lowercase(), row.delivery_id.clone()));
    deliveries
}
