//! The YAML file of each student, written for people.
use super::*;

/// Name the output streams that were longer than their limit.
pub(super) fn output_cut(attempt: &Attempt) -> Vec<&'static str> {
    [("stdout", &attempt.stdout), ("stderr", &attempt.stderr)]
        .into_iter()
        .filter(|(_, stream)| stream.truncated)
        .map(|(name, _)| name)
        .collect()
}

/// Tell whether the saved error output is an explanation written by Thot, not by a test.
fn explained_by_thot(attempt: &Attempt) -> bool {
    attempt.outcome != "completed" && attempt.reason_code != Some(ReasonCode::TestTimeout)
}

/// Return the first line of a text, shortened if it is very long.
fn first_line(text: &str) -> String {
    const LIMIT: usize = 300;
    let line = text.trim().lines().next().unwrap_or_default().trim_end();
    let mut short: String = line.chars().take(LIMIT).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    short
}

/// Explain in one line why a test has an unusual result, if it has.
///
/// What the test wrote is not repeated here: the student file refers to it.
///
/// # Parameters
/// - `attempt`: last attempt of the test.
/// - `explanation`: error output written by Thot when it could not run the test.
pub(super) fn diagnosis(attempt: &Attempt, explanation: &str) -> Option<String> {
    let mut parts = [("stdout", &attempt.stdout), ("stderr", &attempt.stderr)]
        .into_iter()
        .filter(|(_, stream)| stream.truncated)
        .map(|(name, stream)| format!("{name} was cut at {} bytes", stream.bytes))
        .collect::<Vec<_>>();
    if let Some(diagnostic) = &attempt.process_diagnostic {
        parts.push(first_line(diagnostic));
    } else if attempt.outcome != "completed" || attempt.exit_code.is_some_and(|code| code != 0) {
        let detail = first_line(explanation);
        parts.push(if !detail.is_empty() {
            detail
        } else if let Some(code) = attempt
            .exit_code
            .filter(|code| *code != 0 && attempt.outcome != "timed_out")
        {
            format!("test exited with code {code}")
        } else {
            match attempt.outcome.as_str() {
                "blocked" => "a required test did not pass".to_owned(),
                "platform_error" | "infrastructure_error" => {
                    "infrastructure prevented execution".to_owned()
                }
                "timed_out" => "test timed out".to_owned(),
                "cancelled" => "test was cancelled".to_owned(),
                "interrupted" => "test was interrupted".to_owned(),
                "missing" => "required submission is missing".to_owned(),
                outcome => format!("test outcome: {outcome}"),
            }
        });
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// Produce the ordered instructor-facing expedient value from a complete engine state.
///
/// Test output is not copied: the summary names its files, relative to the run folder.
///
/// # Parameters
/// - `run`: run root containing raw evidence.
/// - `cache`: plans and roster of the run.
/// - `student`: runtime state for the student.
pub(super) fn expedient_summary(
    run: &Path,
    cache: &RunCache,
    student: &Expedient,
) -> Result<serde_yaml::Value> {
    use serde_yaml::{Mapping, Value};
    let evaluation_plan = &cache.evaluation_plan;
    let mut definition =
        serde_yaml::to_value(&evaluation_plan["definition"]).map_err(|error| error.to_string())?;
    let mut root = Mapping::new();
    let mut identity = Mapping::new();
    // Names and emails corrected before the last regrading replace those of the run.
    let corrected = cache
        .roster
        .iter()
        .find(|row| row["student_id"] == student.student_id);
    let (name, email) = match corrected {
        Some(row) => (
            row["name"].as_str().unwrap_or(&student.student_id),
            row["email"].as_str(),
        ),
        None => (student.name.as_str(), student.email.as_deref()),
    };
    identity.insert(
        Value::from("student_id"),
        Value::from(student.student_id.as_str()),
    );
    identity.insert(Value::from("name"), Value::from(name));
    if let Some(email) = email {
        identity.insert(Value::from("email"), Value::from(email));
    }
    root.insert(Value::from("student"), Value::Mapping(identity));
    root.insert(Value::from("deliveries"), student.assignment.clone());

    let mut tests = Vec::new();
    for node in &cache.plan.nodes {
        let id = node.id.as_str();
        let Some(attempt) = student
            .tests
            .get(id)
            .and_then(|items| crate::recovery::result_of(items))
        else {
            continue;
        };
        let explanation = if explained_by_thot(attempt) {
            String::from_utf8_lossy(&read_stream(run, &attempt.stderr)?).into_owned()
        } else {
            String::new()
        };
        let files = format!("{}/{}", encode_id(&student.student_id), encode_id(id));
        let mut record = Mapping::new();
        record.insert(Value::from("id"), Value::from(id));
        if let Some(name) = node.name.as_deref() {
            record.insert(Value::from("name"), Value::from(name));
        }
        if let Some(description) = node.description.as_deref() {
            record.insert(Value::from("description"), Value::from(description));
        }
        record.insert(
            Value::from("outcome"),
            Value::from(attempt.outcome.as_str()),
        );
        record.insert(
            Value::from("diagnosis"),
            diagnosis(attempt, &explanation).map_or(Value::Null, Value::from),
        );
        let cut = output_cut(attempt);
        if !cut.is_empty() {
            record.insert(
                Value::from("output_cut"),
                Value::Sequence(cut.into_iter().map(Value::from).collect()),
            );
        }
        record.insert(
            Value::from("exit_code"),
            serde_yaml::to_value(attempt.exit_code).map_err(|error| error.to_string())?,
        );
        if let Some(signal) = attempt.signal {
            record.insert(Value::from("signal"), Value::from(i64::from(signal)));
        }
        if attempt.runner_exit_code.is_some()
            || attempt.runner_signal.is_some()
            || attempt.process_diagnostic.is_some()
        {
            record.insert(
                Value::from("attempt"),
                Value::from(u64::from(attempt.number)),
            );
        }
        if let Some(code) = attempt.runner_exit_code {
            record.insert(
                Value::from("runner_exit_code"),
                Value::from(i64::from(code)),
            );
        }
        if let Some(signal) = attempt.runner_signal {
            record.insert(Value::from("runner_signal"), Value::from(i64::from(signal)));
        }
        record.insert(
            Value::from("stdout"),
            Value::from(format!("{files}/stdout")),
        );
        if has_filter(node) {
            record.insert(
                Value::from("stdout_filtered"),
                Value::from(format!("{files}/{FILTERED_STDOUT}")),
            );
        }
        record.insert(
            Value::from("stderr"),
            Value::from(format!("{files}/stderr")),
        );
        let artifacts = attempt
            .artifacts
            .iter()
            .map(|artifact| Value::from(artifact.stream.path.as_str()))
            .collect();
        record.insert(Value::from("artifacts"), Value::Sequence(artifacts));
        tests.push(Value::Mapping(record));
    }
    root.insert(Value::from("tests"), Value::Sequence(tests));
    let mut evaluation = Mapping::new();
    for (section, operation) in [
        ("checks", "exit_code"),
        ("marks", ""),
        ("rubrics", "weighted_sum"),
        ("grades", "weighted_avg"),
    ] {
        if let Some(order) = evaluation_plan["rules"]["display_order"][section].as_array()
            && let Some(rules) = definition[section].as_mapping_mut()
        {
            let mut ordered = Mapping::new();
            for id in order.iter().filter_map(serde_json::Value::as_str) {
                if let Some(rule) = rules.shift_remove(id) {
                    ordered.insert(Value::from(id), rule);
                }
            }
            ordered.extend(std::mem::take(rules));
            *rules = ordered;
        }
        let value =
            evaluation_section_summary(section, operation, &definition, &student.evaluation);
        evaluation.insert(Value::from(section), value);
    }
    root.insert(Value::from("evaluation"), Value::Mapping(evaluation));
    Ok(Value::Mapping(root))
}

/// Name of the copy of the output that has only the part selected by the professor.
pub(super) const FILTERED_STDOUT: &str = "stdout.filtered";

pub(super) fn has_filter(node: &Node) -> bool {
    node.filter_grep.is_some() || node.filter_jsonpath.is_some()
}

/// Select the part of the output that the professor asked to see.
///
/// Raw bytes remain unchanged in the test evidence directory and attempt log.
/// Invalid JSON or a missing selected field falls back to the full captured text.
///
/// # Parameters
/// - `captured`: lossy UTF-8 view of the latest captured stdout bytes.
/// - `node`: frozen workflow node containing optional `filter_grep` or `filter_jsonpath`.
pub(super) fn filtered_stdout(captured: &str, node: &Node) -> String {
    let mut output = captured.to_owned();
    if let Some(pattern) = node.filter_grep.as_deref()
        && let Ok(regex) = regex::Regex::new(pattern)
    {
        output = output
            .lines()
            .filter(|line| regex.is_match(line))
            .collect::<Vec<_>>()
            .join("\n");
    }
    if let Some(path) = node.filter_jsonpath.as_deref()
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(&output)
    {
        let selected = path
            .strip_prefix("$.")
            .map(|path| path.split('.').fold(&value, |value, field| &value[field]));
        if let Some(selected) = selected.filter(|value| !value.is_null())
            && let Ok(rendered) = serde_json::to_string(selected)
        {
            output = rendered;
        }
    }
    output
}

/// Build one ordered evaluation section with plain operation, result, and test IDs.
///
/// # Parameters
/// - `section`: evaluation section to summarize.
/// - `default_operation`: operation name used when the rule omits an explicit operation.
/// - `definition`: frozen source assessment preserving instructor-authored order.
/// - `evaluation`: committed result sections for this student.
pub(super) fn evaluation_section_summary(
    section: &str,
    default_operation: &str,
    definition: &serde_yaml::Value,
    evaluation: &serde_yaml::Value,
) -> serde_yaml::Value {
    use serde_yaml::{Mapping, Value};
    let mut records = Vec::new();
    if let Some(rules) = definition[section].as_mapping() {
        for (key, rule) in rules {
            let Some(id) = key.as_str() else { continue };
            let mut record = Mapping::new();
            record.insert(Value::from("id"), Value::from(id));
            if let Some(name) = rule["name"].as_str() {
                record.insert(Value::from("name"), Value::from(name));
            }
            if let Some(description) = rule["description"].as_str() {
                record.insert(Value::from("description"), Value::from(description));
            }
            let operation = rule["operation"]
                .as_str()
                .or_else(|| rule["calculation"].as_str())
                .unwrap_or(default_operation);
            record.insert(Value::from("operation"), Value::from(operation));
            record.insert(
                Value::from("result"),
                evaluation[section]
                    .get(id)
                    .and_then(|value| value.get("value"))
                    .filter(|value| value.is_number())
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            let mut tests = Vec::new();
            match section {
                "checks" => tests.extend(
                    rule["tests"]
                        .as_sequence()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(Value::from),
                ),
                "marks" => {
                    tests.extend(
                        rule["tests"]
                            .as_sequence()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(Value::from),
                    );
                    for (_, binding) in rule["values"].as_mapping().into_iter().flatten() {
                        if let Some(test) = binding["test"].as_str() {
                            tests.push(Value::from(test));
                        }
                    }
                }
                "rubrics" => {
                    for criterion in rule["criteria"].as_sequence().into_iter().flatten() {
                        if let Some(check) = criterion["input"].as_str() {
                            tests.extend(
                                definition["checks"][check]["tests"]
                                    .as_sequence()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(Value::as_str)
                                    .map(Value::from),
                            );
                        }
                    }
                }
                "grades" => {
                    for rubric in rule["rubrics"]
                        .as_sequence()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        if let Some(criteria) =
                            definition["rubrics"][rubric]["criteria"].as_sequence()
                        {
                            for criterion in criteria {
                                if let Some(check) = criterion["input"].as_str() {
                                    tests.extend(
                                        definition["checks"][check]["tests"]
                                            .as_sequence()
                                            .into_iter()
                                            .flatten()
                                            .filter_map(Value::as_str)
                                            .map(Value::from),
                                    );
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            tests.dedup();
            record.insert(Value::from("tests"), Value::Sequence(tests));
            records.push(Value::Mapping(record));
        }
    }
    Value::Sequence(records)
}
