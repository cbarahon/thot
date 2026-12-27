//! Shared identities and digests for Thot's persisted run format.
//! Author: Carlos; extracted for independent reporting by Codex on 2026-12-15.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};

use crate::on_demand::Result;

/// Stable machine-readable reason attached to an observation or assessment evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    StudentInputUnavailable,
    RetryableTransport,
    ConfirmedNotDelivered,
    /// Only in old records: an external test ended with a reserved code.
    ExternalStatusReview,
    TestFailure,
    InfrastructureFailure,
    /// The test itself used all its time. This is a result, judged by the checks.
    TestTimeout,
    /// A VM start, a copy or an answer took too long. The result stays pending.
    /// Records written before the two kinds were separated say `timed_out`.
    #[serde(alias = "timed_out")]
    InfrastructureTimeout,
    Cancelled,
    Interrupted,
}

/// Interpret diagnostics from persisted records written before reason codes existed.
///
/// New records must set a reason code at the point where the outcome is known. This
/// adapter is only for legacy evidence that has no `reason_code` field.
pub fn legacy_reason_code(outcome: &str, diagnostic: Option<&str>) -> Option<ReasonCode> {
    match outcome {
        "missing" | "not_delivered" => Some(ReasonCode::ConfirmedNotDelivered),
        "timed_out" => Some(ReasonCode::InfrastructureTimeout),
        "cancelled" => Some(ReasonCode::Cancelled),
        "interrupted" => Some(ReasonCode::Interrupted),
        "invalid_input" if diagnostic.is_some_and(|message| message.contains("student input")) => {
            Some(ReasonCode::StudentInputUnavailable)
        }
        "completed"
            if diagnostic.is_some_and(|message| message.starts_with("external status ")) =>
        {
            Some(ReasonCode::ExternalStatusReview)
        }
        "test_error" => Some(ReasonCode::TestFailure),
        "platform_error"
            if diagnostic.is_some_and(|message| {
                [
                    "agent transport:",
                    "Resource temporarily unavailable",
                    "Connection reset",
                    "Connection refused",
                    "Broken pipe",
                    "frame I/O error: failed to fill whole buffer",
                    "Input/output error",
                    "guest agent did not connect over VSOCK",
                    "502 Bad Gateway",
                    "503 Service Unavailable",
                ]
                .iter()
                .any(|marker| message.contains(marker))
            }) =>
        {
            Some(ReasonCode::RetryableTransport)
        }
        "platform_error" | "inaccessible" | "contract_error" => {
            Some(ReasonCode::InfrastructureFailure)
        }
        _ => None,
    }
}

/// Format of `status.yaml`. Version 2 saves no location of the project.
pub const STATUS_SCHEMA: &str = "thot.status/v2";
/// Format of `snapshots/effective-plan.yaml`. Version 3 saves no location of the project.
pub const RUN_PLAN_SCHEMA: &str = "thot.run-plan/v3";

/// Refuse a run saved in the format of another version of Thot.
///
/// # Parameters
/// - `found`: format read from the saved file.
/// - `supported`: format that this version writes.
/// - `run`: run folder, named in the message.
pub fn require_supported_schema(found: &str, supported: &str, run: &Path) -> Result<()> {
    if found == supported {
        return Ok(());
    }
    Err(format!(
        "run {} was saved by another version of Thot ({found:?}; this version reads \
         {supported:?}). Its files were not changed. Use the version of Thot that created it \
         to see or export its results, or start a new run",
        run.file_name().unwrap_or(run.as_os_str()).to_string_lossy()
    ))
}

/// Hash the executable part of a compiled plan, excluding evaluation rules.
///
/// The source assessment remains available for provenance, while changes to its checks,
/// marks, rubrics, grades, labels, or report presentation do not change the execution digest.
///
/// # Parameters
/// - `compiled`: serialized compiled plan envelope containing `plan`.
pub fn execution_plan_digest(compiled: &JsonValue) -> Result<String> {
    let mut plan = compiled
        .get("plan")
        .cloned()
        .unwrap_or_else(|| compiled.clone());
    let object = plan
        .as_object_mut()
        .ok_or("compiled plan data must be an object")?;
    object.remove("evaluation");
    if let Some(assessment) = object
        .get_mut("snapshots")
        .and_then(JsonValue::as_object_mut)
        .and_then(|snapshots| snapshots.get_mut("assessment"))
        .and_then(JsonValue::as_object_mut)
    {
        for field in [
            "checks",
            "marks",
            "rubrics",
            "grades",
            "reports",
            "name",
            "description",
        ] {
            assessment.remove(field);
        }
    }
    if let Some(assessment_origins) = object
        .get_mut("origins")
        .and_then(JsonValue::as_object_mut)
        .and_then(|origins| origins.get_mut("assessment"))
        .and_then(JsonValue::as_object_mut)
    {
        assessment_origins.retain(|field, _| {
            ![
                "checks.",
                "marks.",
                "rubrics.",
                "grades.",
                "reports.",
                "name",
                "description",
            ]
            .iter()
            .any(|prefix| field == prefix || field.starts_with(prefix))
        });
    }
    let bytes = serde_json::to_vec(&plan).map_err(|error| error.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// Compile the mutable evaluation snapshot and digest from a full compiled plan.
///
/// # Parameters
/// - `compiled`: serialized compiled plan envelope containing its source assessment.
pub fn evaluation_plan_snapshot(compiled: &JsonValue) -> Result<EvaluationPlanSnapshot> {
    let plan = compiled.get("plan").unwrap_or(compiled);
    let assessment = &plan["snapshots"]["assessment"];
    let mut definition = serde_json::Map::new();
    for field in ["checks", "marks", "rubrics", "grades", "reports"] {
        if let Some(value) = assessment.get(field) {
            definition.insert(field.to_owned(), value.clone());
        }
    }
    for field in ["name", "description"] {
        if let Some(value) = assessment.get(field) {
            definition.insert(field.to_owned(), value.clone());
        }
    }
    let rules = plan.get("evaluation").cloned().unwrap_or_else(
        || serde_json::json!({"checks": {}, "marks": {}, "rubrics": {}, "grades": {}}),
    );
    let payload = serde_json::json!({"definition": definition, "rules": rules});
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&payload).map_err(|error| error.to_string())?)
    );
    Ok(EvaluationPlanSnapshot {
        schema_version: "thot.evaluation-plan/v1",
        digest,
        definition: payload["definition"].clone(),
        rules: payload["rules"].clone(),
    })
}

/// Independently digested evaluation rules and their authored display order.
#[derive(Debug, Serialize)]
pub struct EvaluationPlanSnapshot {
    pub schema_version: &'static str,
    pub digest: String,
    pub definition: JsonValue,
    pub rules: JsonValue,
}

/// Encode an identifier as a single safe filename component.
///
/// `id` is the original student, test, or artifact identifier.
pub fn encode_id(id: &str) -> String {
    let mut output = String::from("id-");
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') {
            output.push(byte as char);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

/// Decode a canonical filename component from the run directory.
///
/// `encoded` is the filename component without any extension.
pub fn decode_id(encoded: &str) -> Result<String> {
    let mut bytes = Vec::new();
    let mut rest = encoded
        .strip_prefix("id-")
        .ok_or("invalid encoded ID prefix")?
        .as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            if tail.len() < 2 {
                return Err("invalid encoded ID".into());
            }
            let hex = std::str::from_utf8(&tail[..2]).map_err(|error| error.to_string())?;
            bytes.push(u8::from_str_radix(hex, 16).map_err(|error| error.to_string())?);
            rest = &tail[2..];
        } else if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') {
            bytes.push(byte);
            rest = tail;
        } else {
            return Err("invalid encoded ID".into());
        }
    }
    let id = String::from_utf8(bytes).map_err(|error| error.to_string())?;
    if id.is_empty() || encode_id(&id) != encoded {
        return Err("noncanonical encoded ID".into());
    }
    Ok(id)
}

/// Return the public student expedient filename component for an ID.
///
/// Simple IDs appear unchanged. IDs that cannot safely be used as YAML filenames,
/// and the run's reserved `status` name, use the canonical encoded representation.
pub fn student_expedient_filename(id: &str) -> String {
    if !id.is_empty()
        && id != "status"
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        id.to_owned()
    } else {
        encode_id(id)
    }
}

/// Check the syntax of a run directory name, including its optional collision suffix.
///
/// `id` is the proposed run identifier.
pub fn valid_run_id(id: &str) -> bool {
    if !id.is_ascii()
        || !id.starts_with("run_")
        || id.len() < 23
        || chrono::NaiveDateTime::parse_from_str(&id[4..23], "%Y%m%d_%H%M%S_%3f").is_err()
    {
        return false;
    }
    id.len() == 23
        || id.as_bytes().get(23) == Some(&b'_')
            && id[24..]
                .parse::<u64>()
                .is_ok_and(|suffix| suffix.to_string() == id[24..])
}

#[cfg(test)]
mod student_expedient_filename_tests {
    use super::student_expedient_filename;

    #[test]
    fn keeps_simple_student_ids_and_encodes_unsafe_or_reserved_names() {
        assert_eq!(student_expedient_filename("student-42"), "student-42");
        assert_eq!(student_expedient_filename("id-student-42"), "id-student-42");
        assert_eq!(student_expedient_filename("status"), "id-status");
        assert_eq!(
            student_expedient_filename("../student"),
            "id-%2E%2E%2Fstudent"
        );
    }
}
