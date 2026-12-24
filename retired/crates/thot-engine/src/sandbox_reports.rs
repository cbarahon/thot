//! Explicit report views for native sandbox evaluations.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReportProjection {
    /// Full operational and instructor evidence, including selected parameters.
    #[default]
    Instructor,
    /// Grade and test outcomes suitable for a student to view.
    Student,
    /// Portable result data with URLs, credentials, operational logs and raw contexts redacted.
    Export,
}

pub fn project_report(report: &Value, projection: ReportProjection) -> Value {
    let mut result = report.clone();
    match projection {
        ReportProjection::Instructor => {}
        ReportProjection::Student => {
            redact_student_view(&mut result);
        }
        ReportProjection::Export => {
            redact_export_view(&mut result);
        }
    }
    result
}

pub fn project_reports(reports: &[Value], projection: ReportProjection) -> Vec<Value> {
    reports
        .iter()
        .map(|report| project_report(report, projection))
        .collect()
}

fn redact_student_view(report: &mut Value) {
    if let Some(object) = report.as_object_mut() {
        object.remove("instructor_evidence");
        object.remove("checks");
        object.remove("execution_context");
        object.remove("source");
        for field in ["deliverable", "deliverables"] {
            if let Some(deliveries) = object.get_mut(field) {
                redact_delivery_metadata(deliveries);
            }
        }
    }
    if let Some(tests) = report.get_mut("tests").and_then(Value::as_array_mut) {
        for test in tests {
            if let Some(result) = test.get_mut("result").and_then(Value::as_object_mut) {
                for key in [
                    "stdout",
                    "stderr",
                    "stdout_artifact",
                    "stderr_artifact",
                    "diagnostics",
                    "module",
                    "output_error",
                ] {
                    result.remove(key);
                }
            }
        }
    }
}

fn redact_export_view(report: &mut Value) {
    redact_sensitive_values(report, None);
    if let Some(object) = report.as_object_mut() {
        object.remove("execution_context");
        for field in ["deliverable", "deliverables"] {
            if let Some(deliveries) = object.get_mut(field) {
                redact_delivery_metadata(deliveries);
            }
        }
    }
    if let Some(tests) = report.get_mut("tests").and_then(Value::as_array_mut) {
        for test in tests {
            if let Some(result) = test.get_mut("result").and_then(Value::as_object_mut) {
                result.remove("stdout");
                result.remove("stderr");
                result.remove("diagnostics");
            }
        }
    }
}

fn redact_delivery_metadata(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(redact_delivery_metadata),
        Value::Object(object) => {
            for key in [
                "selector",
                "provider_id",
                "revision",
                "created_at",
                "modified_at",
            ] {
                object.remove(key);
            }
        }
        _ => {}
    }
}

fn redact_sensitive_values(value: &mut Value, key: Option<&str>) {
    let private_key = key.is_some_and(|key| {
        let key = key.to_ascii_lowercase();
        [
            "password",
            "secret",
            "token",
            "credential",
            "authorization",
            "cookie",
        ]
        .iter()
        .any(|marker| key.contains(marker))
    });
    if private_key {
        *value = Value::String("[redacted]".into());
        return;
    }
    match value {
        Value::String(text) if looks_like_url(text) => *text = "[redacted-url]".into(),
        Value::Array(values) => values
            .iter_mut()
            .for_each(|value| redact_sensitive_values(value, None)),
        Value::Object(object) => {
            for (key, value) in object.iter_mut() {
                redact_sensitive_values(value, Some(key));
            }
            object.remove("student_context");
        }
        _ => {}
    }
}

fn looks_like_url(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    value.starts_with("http://") || value.starts_with("https://")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructor_checks_are_hidden_from_student_projection() {
        let report = serde_json::json!({"checks":{"boot":{"assessment":"pending","diagnostic":"review frame"}},"grade":null});
        let instructor = project_report(&report, ReportProjection::Instructor);
        let student = project_report(&report, ReportProjection::Student);
        assert!(instructor.get("checks").is_some());
        assert!(student.get("checks").is_none());
    }
}
