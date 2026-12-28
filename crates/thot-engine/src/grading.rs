//! Purpose: Evaluate frozen checks, reviews, rubrics, and grades from committed Thot evidence.
//! Author: Carlos; created 2026-12-13; last edited 2026-12-15.

use crate::{
    planning::evaluation::{Check, Evaluation, Mark, Predicate},
    sandbox_repository::on_demand::{self as repository, Attempt, Expedient, Stream},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use thot_core::native_test::RESERVED_EXIT_CODES;
type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Resolved,
    MissingSubmission,
    Pending,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub test: String,
    pub attempt: u32,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<thot_core::run_files::ReasonCode>,
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    pub stream: Option<Stream>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValueResult {
    pub state: State,
    pub value: Option<f64>,
    pub scale: Option<f64>,
    pub reasons: Vec<String>,
    pub evidence: Vec<Evidence>,
}
impl ValueResult {
    fn resolved(value: f64) -> Self {
        Self {
            state: State::Resolved,
            value: Some(value),
            scale: None,
            reasons: vec![],
            evidence: vec![],
        }
    }
    fn unresolved(state: State, reason: impl Into<String>) -> Self {
        Self {
            state,
            value: None,
            scale: None,
            reasons: vec![reason.into()],
            evidence: vec![],
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudentEvaluation {
    pub schema_version: String,
    #[serde(alias = "plan_digest")]
    pub execution_plan_digest: String,
    #[serde(default)]
    pub evaluation_plan_digest: String,
    pub student_id: String,
    pub missing_deliveries: Vec<String>,
    #[serde(default)]
    pub reviews: BTreeMap<String, ReviewRecord>,
    pub checks: BTreeMap<String, ValueResult>,
    #[serde(default)]
    pub marks: BTreeMap<String, ValueResult>,
    pub rubrics: BTreeMap<String, ValueResult>,
    pub grades: BTreeMap<String, ValueResult>,
}

/// One immutable instructor decision for a frozen review check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewRecord {
    pub decision: bool,
    pub reviewer: String,
    pub reviewed_at: DateTime<Utc>,
    pub comment: Option<String>,
}

/// Read and validate this run's separate evaluation rules and authored labels.
///
/// The rules frozen with the run are used until `thot run checks` replaces them.
///
/// # Parameters
/// - `run`: durable assessment run directory.
pub fn evaluation_plan(run: &Path) -> Result<Value> {
    let active = repository::active_evaluation_revision(run)?;
    evaluation_plan_at_revision(run, active.as_ref())
}

fn evaluation_plan_at_revision(
    run: &Path,
    active: Option<&repository::ActiveEvaluationRevision>,
) -> Result<Value> {
    let snapshot = if let Some(active) = active {
        serde_json::to_value(repository::evaluation_revision_plan(
            run,
            &active.revision_id,
        )?)
        .map_err(|error| error.to_string())?
    } else {
        let snapshot_path = run.join("snapshots/evaluation-plan.yaml");
        serde_yaml::from_slice::<Value>(
            &fs::read(&snapshot_path)
                .map_err(|error| format!("{}: {error}", snapshot_path.display()))?,
        )
        .map_err(|error| error.to_string())?
    };
    let payload = serde_json::json!({
        "definition": snapshot["definition"],
        "rules": snapshot["rules"],
    });
    let digest = format!(
        "{:x}",
        sha2::Sha256::digest(serde_json::to_vec(&payload).map_err(|error| error.to_string())?)
    );
    if snapshot["schema_version"] != "thot.evaluation-plan/v1"
        || snapshot["digest"].as_str() != Some(&digest)
        || active
            .as_ref()
            .is_some_and(|active| snapshot["digest"] != active.evaluation_plan_digest)
    {
        return Err("evaluation plan identity or digest mismatch".into());
    }
    Ok(snapshot)
}

/// Return the normalized execution and current evaluation digests for a run.
///
/// # Parameters
/// - `run`: durable assessment run directory.
pub fn plan_digests(run: &Path) -> Result<(String, String)> {
    let frozen = crate::recovery::frozen(run)?;
    let evaluation = evaluation_plan(run)?;
    Ok((
        crate::recovery::execution_digest(&frozen)?,
        evaluation["digest"]
            .as_str()
            .ok_or("evaluation plan digest missing")?
            .to_owned(),
    ))
}

/// Return the manual reviews saved for a student.
pub(crate) fn reviews(student: &Expedient) -> Result<BTreeMap<String, ReviewRecord>> {
    if student.evaluation.is_null() {
        return Ok(BTreeMap::new());
    }
    serde_yaml::from_value::<StudentEvaluation>(student.evaluation.clone())
        .map(|evaluation| evaluation.reviews)
        .map_err(|error| error.to_string())
}

/// Start a new evaluation that keeps only the manual reviews.
///
/// # Parameters
/// - `student`: student to evaluate.
/// - `digests`: digests of the execution plan and of the evaluation rules.
/// - `reviews`: reviews that are still valid.
pub(crate) fn only_reviews(
    student: &str,
    digests: (&str, &str),
    reviews: BTreeMap<String, ReviewRecord>,
) -> StudentEvaluation {
    StudentEvaluation {
        schema_version: "thot.evaluation/v1".into(),
        execution_plan_digest: digests.0.into(),
        evaluation_plan_digest: digests.1.into(),
        student_id: student.into(),
        missing_deliveries: Vec::new(),
        reviews,
        checks: BTreeMap::new(),
        marks: BTreeMap::new(),
        rubrics: BTreeMap::new(),
        grades: BTreeMap::new(),
    }
}

/// Tell whether a review was made after every result that it uses.
pub(crate) fn review_is_current(
    student: &Expedient,
    tests: &[String],
    review: &ReviewRecord,
) -> bool {
    tests
        .iter()
        .filter_map(|test| latest(student, test))
        .all(|attempt| attempt.finished_at <= review.reviewed_at)
}

/// Only complete expedient references participate. Orphan stream files are ignored.
pub fn evaluate_run(run: &Path) -> Result<Vec<StudentEvaluation>> {
    evaluate_run_mode(run, true, None)
}

/// Recompute all checks, marks, rubrics, and grades from the run's current rules and evidence.
///
/// # Parameters
/// - `run`: terminal assessment run directory.
pub fn evaluate_run_fresh(run: &Path) -> Result<Vec<StudentEvaluation>> {
    evaluate_run_mode(run, false, None)
}

/// Grade the saved results with new rules and the current roster, without saving anything.
///
/// # Parameters
/// - `run`: terminal assessment run directory.
/// - `evaluation_plan`: new rules.
/// - `roster`: current students. A student without results is included and stays pending.
pub(crate) fn evaluate_run_fresh_with_plan(
    run: &Path,
    evaluation_plan: &Value,
    roster: &[Value],
) -> Result<Vec<StudentEvaluation>> {
    evaluate_run_mode(run, false, Some((evaluation_plan, roster)))
}

/// Evaluate each student, optionally preserving resolved values from the same evaluation plan.
///
/// # Parameters
/// - `run`: durable assessment run directory.
/// - `reuse_results`: preserve resolved values when the current evaluation digest is unchanged.
/// - `replacement`: rules and students of a new regrading, instead of the active ones.
fn evaluate_run_mode(
    run: &Path,
    reuse_results: bool,
    replacement: Option<(&Value, &[Value])>,
) -> Result<Vec<StudentEvaluation>> {
    let frozen = crate::recovery::frozen(run)?;
    let active = repository::active_evaluation_revision(run)?;
    let evaluation = match replacement {
        Some((evaluation, _)) => evaluation.clone(),
        None => evaluation_plan_at_revision(run, active.as_ref())?,
    };
    let rules: Evaluation = serde_json::from_value(evaluation["rules"].clone())
        .map_err(|e| format!("frozen evaluation: {e}"))?;
    let execution_digest = crate::recovery::execution_digest(&frozen)?;
    let evaluation_digest = evaluation["digest"]
        .as_str()
        .ok_or("evaluation plan digest missing")?;
    let mut expedients = repository::expedients_at_revision(run, active.as_ref())?;
    let roster = match replacement {
        Some((_, roster)) => {
            let known: BTreeSet<_> = expedients
                .iter()
                .map(|student| student.student_id.clone())
                .collect();
            for row in roster {
                let id = row["student_id"].as_str().ok_or("student ID missing")?;
                if !known.contains(id) {
                    expedients.push(Expedient::without_results(id));
                }
            }
            roster.to_vec()
        }
        None => match repository::revision_roster(run, active.as_ref())? {
            Some(roster) => roster,
            None => serde_json::from_value(frozen["plan"]["students"].clone())
                .map_err(|error| format!("frozen students: {error}"))?,
        },
    };
    // The active roster decides who is graded and with which properties.
    expedients
        .iter()
        .filter_map(|student| {
            let row = roster
                .iter()
                .find(|row| row["student_id"] == student.student_id)?;
            Some((student, row))
        })
        .map(|(student, row)| {
            evaluate(
                run,
                &frozen["plan"],
                &execution_digest,
                evaluation_digest,
                &rules,
                student,
                &row["properties"],
                reuse_results,
            )
        })
        .collect()
}
#[allow(clippy::too_many_arguments)]
fn evaluate(
    run: &Path,
    plan: &Value,
    execution_digest: &str,
    evaluation_digest: &str,
    rules: &Evaluation,
    student: &Expedient,
    student_properties: &Value,
    reuse_results: bool,
) -> Result<StudentEvaluation> {
    let previous = if student.evaluation.is_null() {
        None
    } else {
        Some(
            serde_yaml::from_value::<StudentEvaluation>(student.evaluation.clone())
                .map_err(|e| e.to_string())?,
        )
    };
    let mut reviews = previous
        .as_ref()
        .map(|evaluation| evaluation.reviews.clone())
        .unwrap_or_default();
    // A retry can give new results after the review, which then has to be made again.
    reviews.retain(|id, review| {
        rules
            .checks
            .get(id)
            .is_none_or(|rule| review_is_current(student, &rule.tests, review))
    });
    let same_evaluation_plan = previous
        .as_ref()
        .is_some_and(|evaluation| evaluation.evaluation_plan_digest == evaluation_digest);
    let mut checks = BTreeMap::new();
    for (id, rule) in &rules.checks {
        let result = previous
            .as_ref()
            .filter(|_| reuse_results && same_evaluation_plan)
            .and_then(|evaluation| evaluation.checks.get(id))
            .filter(|result| result.state == State::Resolved)
            .cloned()
            .unwrap_or_else(|| {
                check(
                    run,
                    plan,
                    student,
                    student_properties,
                    rule,
                    reviews.get(id),
                )
            });
        checks.insert(id.clone(), result);
    }
    let mut rubrics = BTreeMap::new();
    let mut marks = BTreeMap::new();
    for (id, rule) in &rules.marks {
        let result = formula_mark(run, plan, student, student_properties, rule);
        marks.insert(id.clone(), result);
    }
    for (id, rule) in &rules.rubrics {
        if reuse_results
            && same_evaluation_plan
            && let Some(result) = previous
                .as_ref()
                .and_then(|evaluation| evaluation.rubrics.get(id))
                .filter(|result| result.state == State::Resolved)
        {
            rubrics.insert(id.clone(), result.clone());
            continue;
        }
        let inputs = rule
            .criteria
            .iter()
            .map(|c| {
                checks
                    .get(&c.input)
                    .or_else(|| marks.get(&c.input))
                    .ok_or_else(|| format!("unknown check {}", c.input))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut result = combine(&inputs);
        if result.state == State::Resolved {
            let values = inputs.iter().map(|r| r.value.unwrap()).collect::<Vec<_>>();
            let weights = rule.criteria.iter().map(|c| c.weight).collect::<Vec<_>>();
            let value = match rule.calculation.as_str() {
                "weighted_sum" => values
                    .iter()
                    .zip(&weights)
                    .map(|(value, weight)| value * weight)
                    .sum(),
                "weighted_avg" => {
                    crate::rubrics::calculate(&values, "weighted_avg", Some(&weights))? * rule.scale
                }
                "min" => crate::rubrics::calculate(&values, "min", None)? * rule.scale,
                _ => return Err("unsupported frozen rubric calculation".into()),
            };
            numeric(&mut result, Ok(value));
        }
        result.scale = Some(rule.scale);
        rubrics.insert(id.clone(), result);
    }
    let mut grades = BTreeMap::new();
    for (id, rule) in &rules.grades {
        if reuse_results
            && same_evaluation_plan
            && let Some(result) = previous
                .as_ref()
                .and_then(|evaluation| evaluation.grades.get(id))
                .filter(|result| result.state == State::Resolved)
        {
            grades.insert(id.clone(), result.clone());
            continue;
        }
        let inputs = rule
            .rubrics
            .iter()
            .map(|id| {
                rubrics
                    .get(id)
                    .ok_or_else(|| format!("unknown rubric {id}"))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut result = combine(&inputs);
        // Operational pending wins over missing-work policy. The compiler supports null only.
        if rule.not_delivered_mark.is_some() {
            return Err("unsupported frozen missing-work policy".into());
        }
        if result.state == State::Resolved {
            if rule.calculation != "weighted_avg" {
                return Err("unsupported frozen grade calculation".into());
            }
            let normalized = inputs
                .iter()
                .map(|r| r.value.unwrap() / r.scale.unwrap())
                .collect::<Vec<_>>();
            numeric(
                &mut result,
                crate::rubrics::calculate(&normalized, "weighted_avg", Some(&rule.weights))
                    .map(|n| n * rule.scale),
            );
        }
        result.scale = Some(rule.scale);
        grades.insert(id.clone(), result);
    }
    let mut missing_deliveries = BTreeSet::new();
    for node in plan["nodes"].as_array().ok_or("frozen nodes missing")? {
        let Some(id) = node["id"].as_str() else {
            continue;
        };
        if node["operation"] == "delivery/acquire"
            && latest(student, id).is_some_and(|a| a.outcome == "missing")
            && let Some(delivery) = node["parameters"]["delivery"]["delivery_id"].as_str()
        {
            missing_deliveries.insert(delivery.into());
        }
    }
    Ok(StudentEvaluation {
        schema_version: "thot.evaluation/v1".into(),
        execution_plan_digest: execution_digest.into(),
        evaluation_plan_digest: evaluation_digest.into(),
        student_id: student.student_id.clone(),
        missing_deliveries: missing_deliveries.into_iter().collect(),
        reviews,
        checks,
        marks,
        rubrics,
        grades,
    })
}

/// Evaluate one formula mark from numeric constants and numeric fields in test JSON stdout.
///
/// Output that cannot be read gives 0. The mark is pending only without a usable result.
fn formula_mark(
    run: &Path,
    plan: &Value,
    student: &Expedient,
    properties: &Value,
    rule: &Mark,
) -> ValueResult {
    let mut values = BTreeMap::new();
    let mut evidence = Vec::new();
    let mut unreadable = Vec::new();
    for (name, binding) in &rule.values {
        let value = if let Some(literal) = binding.literal {
            Ok(literal)
        } else if let Some(key) = &binding.student_property {
            properties
                .get(key)
                .and_then(|value| value.as_str())
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
                .ok_or_else(|| format!("missing or invalid student input {key:?} for numeric mark"))
        } else {
            let test = binding.test.as_deref().unwrap_or_default();
            let cause = blocking_cause(plan, student, test, &mut BTreeSet::new());
            match latest(student, test) {
                Some(attempt) if has_result(attempt) => {
                    evidence.push(reference(test, attempt, Some(attempt.stdout.clone())));
                    match repository::read_stream(run, &attempt.stdout) {
                        Err(error) => Err(format!("{test}: stdout evidence: {error}")),
                        Ok(bytes) => {
                            match observed_number(
                                &bytes,
                                attempt.stdout.truncated,
                                binding.jsonpath.as_deref().unwrap_or_default(),
                            ) {
                                Ok(number) => Ok(number),
                                Err(reason) => {
                                    unreadable.push(format!("{test}: {reason}"));
                                    continue;
                                }
                            }
                        }
                    }
                }
                _ => match cause {
                    Some((Cause::TestResult, reason)) => {
                        unreadable.push(reason);
                        continue;
                    }
                    Some((_, reason)) => Err(reason),
                    None => Err(format!("{test}: no result")),
                },
            }
        };
        match value {
            Ok(value) if value.is_finite() => {
                values.insert(name.clone(), value);
            }
            Ok(_) => {
                return ValueResult::unresolved(
                    State::Pending,
                    format!("{name}: value is not finite"),
                );
            }
            Err(reason) => return ValueResult::unresolved(State::Pending, reason),
        }
    }
    if !unreadable.is_empty() {
        let mut result = not_met(unreadable.join("; "));
        result.scale = Some(1.0);
        result.evidence = evidence;
        return result;
    }
    let mut result = match rule.formula.as_deref() {
        Some(formula) => match crate::formula::evaluate(formula, &values) {
            Ok(value) if (0.0..=1.0).contains(&value) => ValueResult::resolved(value),
            Ok(_) => ValueResult::unresolved(State::Pending, "mark result is outside 0..=1"),
            Err(error) => ValueResult::unresolved(State::Pending, error),
        },
        None => ValueResult::unresolved(State::Pending, "formula is missing"),
    };
    result.scale = Some(1.0);
    result.evidence = evidence;
    result
}

/// Read one number from saved JSON output.
fn observed_number(bytes: &[u8], cut: bool, path: &str) -> Result<f64> {
    let document = saved_json(bytes, cut).map_err(|error| format!("stdout {error}"))?;
    numeric_json_path(&document, path).ok_or_else(|| "JSONPath did not select a number".into())
}

/// Read saved output as text.
///
/// A cut may fall inside the last character. That incomplete character is dropped.
///
/// # Parameters
/// - `bytes`: saved part of the output.
/// - `cut`: whether the output was longer than its limit.
pub(crate) fn saved_text(bytes: &[u8], cut: bool) -> Result<&str> {
    std::str::from_utf8(bytes).or_else(|error| {
        // `error_len` is empty only when the text ends in the middle of a character.
        if cut && error.error_len().is_none() {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).map_err(|error| error.to_string())
        } else {
            Err("is not valid UTF-8".into())
        }
    })
}

/// Read saved output as JSON, and say when the reason may be that it was cut.
fn saved_json(bytes: &[u8], cut: bool) -> Result<Value> {
    serde_json::from_str(saved_text(bytes, cut)?).map_err(|_| {
        if cut {
            "was cut, and the saved part is not valid JSON".into()
        } else {
            "is not valid JSON".into()
        }
    })
}

fn student_scalar_matches(actual: &Value, expected: &Value) -> Option<bool> {
    let text = expected.as_str()?;
    match actual {
        Value::String(value) => Some(value == text),
        Value::Number(value) if value.is_u64() => {
            Some(value.as_u64()? == text.parse::<u64>().ok()?)
        }
        Value::Number(value) if value.is_i64() => {
            Some(value.as_i64()? == text.parse::<i64>().ok()?)
        }
        Value::Number(value) => {
            Some(value.as_f64()? == text.parse::<f64>().ok().filter(|n| n.is_finite())?)
        }
        Value::Bool(value) => Some(*value == text.parse::<bool>().ok()?),
        _ => None,
    }
}

fn simple_json_value<'a>(document: &'a Value, path: &str) -> Option<&'a Value> {
    path.strip_prefix("$.")?
        .split('.')
        .try_fold(document, |value, key| value.get(key))
}

/// Select a finite numeric value from an object using a restricted `$.field.path` JSONPath.
fn numeric_json_path(document: &Value, path: &str) -> Option<f64> {
    let mut value = document;
    for field in path.strip_prefix("$.")?.split('.') {
        if field.is_empty() || field.contains(['[', ']']) {
            return None;
        }
        value = value.get(field)?;
    }
    value.as_f64().filter(|number| number.is_finite())
}
fn numeric(result: &mut ValueResult, value: Result<f64>) {
    match value {
        Ok(n) if n.is_finite() => result.value = Some(n),
        error => {
            result.state = State::Pending;
            result.value = None;
            result.reasons.push(format!(
                "non-finite or invalid scoring arithmetic: {error:?}"
            ));
        }
    }
}
fn combine(inputs: &[&ValueResult]) -> ValueResult {
    let mut result = ValueResult::resolved(1.0);
    for input in inputs {
        result.evidence.extend(input.evidence.clone());
        result.reasons.extend(input.reasons.clone());
        if input.state == State::Pending
            || (input.state == State::MissingSubmission && result.state == State::Resolved)
        {
            result.state = input.state;
        }
        if input.value == Some(0.0) {
            result.value = Some(0.0);
        }
    }
    if result.state != State::Resolved {
        result.value = None;
    }
    result.reasons.sort();
    result.reasons.dedup();
    result
}
/// A resolved result of zero, with the reason for the professor.
fn not_met(reason: impl Into<String>) -> ValueResult {
    let mut result = ValueResult::resolved(0.0);
    result.reasons.push(reason.into());
    result
}
fn latest<'a>(student: &'a Expedient, test: &str) -> Option<&'a Attempt> {
    crate::recovery::latest_attempt(student, test)
}
fn reference(test: &str, attempt: &Attempt, stream: Option<Stream>) -> Evidence {
    Evidence {
        test: test.into(),
        attempt: attempt.number,
        outcome: attempt.outcome.clone(),
        reason_code: attempt.reason_code,
        exit_code: attempt.exit_code,
        runner_exit_code: attempt.runner_exit_code,
        signal: attempt.signal,
        stream,
    }
}
/// Evaluate one frozen check against committed observations and any saved review decision.
///
/// # Parameters
/// - `run`: private run directory holding committed evidence streams.
/// - `plan`: immutable frozen plan containing node and operation declarations.
/// - `student`: committed observations and prior evaluation for one student.
/// - `rule`: frozen check predicate and its input node references.
/// - `review`: saved instructor decision for this check, if one exists.
fn check(
    run: &Path,
    plan: &Value,
    student: &Expedient,
    properties: &Value,
    rule: &Check,
    review: Option<&ReviewRecord>,
) -> ValueResult {
    if let Predicate::Review { prompt } = &rule.predicate {
        return match review {
            Some(review) => {
                let decision = if review.decision { "pass" } else { "fail" };
                let mut result = ValueResult::resolved(f64::from(review.decision));
                result.reasons.push(format!(
                    "instructor review {decision} by {} at {}: {prompt}",
                    review.reviewer,
                    review.reviewed_at.to_rfc3339()
                ));
                if let Some(comment) = &review.comment {
                    result.reasons.push(format!("instructor note: {comment}"));
                }
                result
            }
            None => ValueResult::unresolved(
                State::Pending,
                format!("instructor review required: {prompt}"),
            ),
        };
    }
    let values = rule
        .tests
        .iter()
        .map(|test| {
            let Some(attempt) = latest(student, test) else {
                return ValueResult::unresolved(
                    State::Pending,
                    format!("{test}: committed observation missing"),
                );
            };
            let mut result = if expects_code(&rule.predicate, properties, attempt) {
                ValueResult::resolved(1.0)
            } else if has_result(attempt) {
                judge(run, test, attempt, properties, &rule.predicate)
            } else {
                causes(plan, student, test, &mut BTreeSet::new())
            };
            let evidence = match &rule.predicate {
                Predicate::Regex { field, .. }
                | Predicate::JsonPath { field, .. }
                | Predicate::OutputCut { field, .. } => Some(stream(attempt, field).clone()),
                _ => None,
            };
            result.evidence.push(reference(test, attempt, evidence));
            result
        })
        .collect::<Vec<_>>();
    combine(&values.iter().collect::<Vec<_>>())
}

fn stream<'a>(attempt: &'a Attempt, field: &str) -> &'a Stream {
    if field == "stdout" {
        &attempt.stdout
    } else {
        &attempt.stderr
    }
}

/// Return the exit code that a check compares.
///
/// Old records save 124 for a program stopped at its time limit, which never returned a code.
fn observed_exit_code(attempt: &Attempt) -> Option<i32> {
    attempt
        .exit_code
        .filter(|code| attempt.outcome != "timed_out" || *code != 124)
}

/// Tell whether the check asks for exactly the reserved code with which the test ended.
/// Then that code is the expected result, not an infrastructure problem.
fn expects_code(predicate: &Predicate, properties: &Value, attempt: &Attempt) -> bool {
    let expected = match predicate {
        Predicate::ExitCode { equals } => Some(i32::from(*equals)),
        Predicate::StudentExitCode { student_property } => properties[student_property]
            .as_str()
            .and_then(|value| value.parse::<u8>().ok())
            .map(i32::from),
        _ => None,
    };
    expected.is_some_and(|code| {
        RESERVED_EXIT_CODES.contains(&code)
            && attempt.exit_code == Some(code)
            && attempt.runner_exit_code == Some(code)
    })
}

/// Judge one test that has a result.
///
/// # Parameters
/// - `run`: private run directory holding the saved output.
/// - `test`: name of the test, for the reasons.
/// - `attempt`: last attempt of the test.
/// - `properties`: frozen properties of the student.
/// - `predicate`: condition of the check.
fn judge(
    run: &Path,
    test: &str,
    attempt: &Attempt,
    properties: &Value,
    predicate: &Predicate,
) -> ValueResult {
    let pending = |reason: String| ValueResult::unresolved(State::Pending, reason);
    let met = |met: bool| ValueResult::resolved(f64::from(met));
    let code_is = |expected: i32| match observed_exit_code(attempt) {
        Some(code) => met(code == expected),
        None if attempt.outcome == "timed_out" => {
            not_met(format!("{test}: stopped at its time limit"))
        }
        None if attempt.signal.is_some() => {
            not_met(format!("{test}: the program was stopped by a signal"))
        }
        None => pending(format!("{test}: exit status missing or invalid")),
    };
    match predicate {
        Predicate::StudentExitCode {
            student_property: key,
        } => match properties[key].as_str().and_then(|v| v.parse::<u8>().ok()) {
            Some(expected) => code_is(i32::from(expected)),
            None => pending(format!(
                "missing or invalid student input for exit code {key:?}"
            )),
        },
        Predicate::ExitCode { equals } => code_is(i32::from(*equals)),
        Predicate::TimedOut { equals } => met((attempt.outcome == "timed_out") == *equals),
        Predicate::OutputCut { field, equals } => met(stream(attempt, field).truncated == *equals),
        Predicate::Regex { field, pattern } => {
            let stream = stream(attempt, field);
            match repository::read_stream(run, stream) {
                Err(error) => pending(format!("{test}: {field} evidence: {error}")),
                Ok(bytes) => match saved_text(&bytes, stream.truncated) {
                    Err(error) => not_met(format!("{test}: {field} {error}")),
                    Ok(text) => met(pattern.is_match(text)),
                },
            }
        }
        Predicate::JsonPath {
            field,
            path,
            student_property,
        } => {
            let expected = match student_property {
                None => None,
                Some(key) => match properties.get(key) {
                    Some(expected) => Some((key, expected)),
                    None => return pending(format!("missing student input {key:?}")),
                },
            };
            let stream = stream(attempt, field);
            let bytes = match repository::read_stream(run, stream) {
                Err(error) => return pending(format!("{test}: {field} evidence: {error}")),
                Ok(bytes) => bytes,
            };
            let document = match saved_json(&bytes, stream.truncated) {
                Err(error) => return not_met(format!("{test}: {field} {error}")),
                Ok(document) => document,
            };
            let Some((key, expected)) = expected else {
                return match jsonpath_matches(&document, path) {
                    Ok(matched) => met(matched),
                    Err(error) => not_met(format!("{test}: {field} JSONPath: {error}")),
                };
            };
            match simple_json_value(&document, path) {
                None | Some(Value::Null | Value::Array(_) | Value::Object(_)) => {
                    not_met(format!("{test}: JSONPath selected no value to compare"))
                }
                Some(actual) => match student_scalar_matches(actual, expected) {
                    Some(matches) => met(matches),
                    None => pending(format!("invalid student input {key:?} for comparison")),
                },
            }
        }
        Predicate::Review { .. } => unreachable!("review handled before test lookup"),
    }
}

/// Evaluate a JSONPath filter expression as a Boolean check.
///
/// # Parameters
/// - `document`: parsed structured test output.
/// - `path`: frozen JSONPath filter expression.
fn jsonpath_matches(document: &Value, path: &str) -> Result<bool> {
    let (root, suffix) = path
        .strip_prefix("$.")
        .and_then(|path| path.split_once("[?(@."))
        .ok_or("unsupported JSONPath root")?;
    let (filter, suffix) = suffix.split_once(")]").ok_or("malformed JSONPath filter")?;
    let property = if suffix.is_empty() {
        None
    } else {
        Some(
            suffix
                .strip_prefix('.')
                .filter(|property| !property.is_empty())
                .ok_or("malformed JSONPath property")?,
        )
    };
    let rows = document[root]
        .as_array()
        .ok_or_else(|| format!("JSONPath root {root} is not an array"))?;
    for row in rows {
        let matches = filter.split(" && ").all(|condition| {
            let condition = condition.strip_prefix("@.").unwrap_or(condition);
            let Some((key, operator, literal)) =
                crate::planning::evaluation::jsonpath_comparison(condition)
            else {
                return false;
            };
            let Some(actual) = row.get(key) else {
                return false;
            };
            let Ok(expected) = serde_json::from_str::<Value>(literal) else {
                return false;
            };
            match operator {
                "==" => *actual == expected,
                "!=" => *actual != expected,
                ">" | ">=" | "<" | "<=" => {
                    let (Some(actual), Some(expected)) = (actual.as_f64(), expected.as_f64())
                    else {
                        return false;
                    };
                    match operator {
                        ">" => actual > expected,
                        ">=" => actual >= expected,
                        "<" => actual < expected,
                        "<=" => actual <= expected,
                        _ => unreachable!(),
                    }
                }
                _ => false,
            }
        });
        if matches && property.is_none_or(|property| row.get(property).is_some()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Why a test did not run or has no result. Later values take priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Cause {
    /// A required test ended with a failure of the student.
    TestResult,
    MissingSubmission,
    /// The result may still be repaired, so the check stays pending.
    Infrastructure,
}

/// Tell whether the infrastructure prevented this result.
///
/// Uses how the test itself ended, never the code of a program that the test executed.
pub(crate) fn reports_infrastructure(attempt: &Attempt) -> bool {
    attempt.outcome != "blocked" && crate::retry::no_result(attempt)
}

/// Tell whether the test produced a result that checks can judge.
fn has_result(attempt: &Attempt) -> bool {
    matches!(
        attempt.outcome.as_str(),
        "completed" | "test_error" | "timed_out"
    ) && !reports_infrastructure(attempt)
}

/// Follow dependencies until the result that stopped the test is found.
///
/// Return nothing when the test ended successfully. If there are several causes, return the
/// one with the highest priority.
///
/// # Parameters
/// - `plan`: frozen plan containing the ordered tests.
/// - `student`: saved results of the student.
/// - `test`: test whose missing success must be explained.
/// - `seen`: tests already being followed, to detect a cycle.
fn blocking_cause(
    plan: &Value,
    student: &Expedient,
    test: &str,
    seen: &mut BTreeSet<String>,
) -> Option<(Cause, String)> {
    let infrastructure = |reason: String| Some((Cause::Infrastructure, reason));
    if !seen.insert(test.into()) {
        return infrastructure(format!("{test}: invalid frozen dependency cycle"));
    }
    let nodes = plan["nodes"].as_array().map_or(&[][..], Vec::as_slice);
    let node = nodes.iter().find(|node| node["id"] == test);
    let cause = match latest(student, test) {
        None => infrastructure(format!("{test}: committed observation missing")),
        Some(attempt) if attempt.outcome == "missing" => Some((
            Cause::MissingSubmission,
            format!("{test}: confirmed missing submission"),
        )),
        Some(attempt) if attempt.outcome == "blocked" => {
            let mut cause: Option<(Cause, String)> = None;
            let mut consider = |found: Option<(Cause, String)>| {
                if let Some(found) = found
                    && cause.as_ref().is_none_or(|(cause, _)| found.0 > *cause)
                {
                    cause = Some(found);
                }
            };
            if let Some(node) = node {
                for dependency in crate::execution::required_tests(nodes, node) {
                    consider(blocking_cause(plan, student, dependency, seen));
                }
                // A source of values blocks a test only when the infrastructure lost it.
                for source in crate::execution::value_sources(node) {
                    consider(
                        blocking_cause(plan, student, source, seen)
                            .filter(|(cause, _)| *cause == Cause::Infrastructure),
                    );
                }
            }
            cause.or_else(|| infrastructure(format!("{test}: blocked prerequisite unavailable")))
        }
        Some(attempt) if has_result(attempt) => {
            let ending = match observed_exit_code(attempt) {
                _ if attempt.outcome == "timed_out" => Some("reached its time limit".to_owned()),
                Some(0) => None,
                Some(code) => Some(format!("ended with code {code}")),
                None => attempt
                    .signal
                    .map(|signal| format!("was stopped by signal {signal}")),
            };
            ending.map(|ending| {
                (
                    Cause::TestResult,
                    format!("not run, because required test {test} {ending}"),
                )
            })
        }
        Some(attempt) => {
            let acquisition_reason = node
                .filter(|node| node["operation"] == "delivery/acquire")
                .and_then(|node| node["parameters"]["delivery"]["delivery_id"].as_str())
                .and_then(|delivery| student.availability.get(delivery))
                .and_then(|availability| availability.reason.as_deref());
            let reason = acquisition_reason
                .or(attempt.process_diagnostic.as_deref())
                .unwrap_or(&attempt.outcome);
            infrastructure(format!(
                "{test}, attempt {}: {reason} (see {})",
                attempt.number, attempt.stderr.path
            ))
        }
    };
    seen.remove(test);
    cause
}

/// Give the result of a check on a test that has no result of its own.
fn causes(
    plan: &Value,
    student: &Expedient,
    test: &str,
    seen: &mut BTreeSet<String>,
) -> ValueResult {
    match blocking_cause(plan, student, test, seen) {
        Some((Cause::TestResult, reason)) => not_met(reason),
        Some((Cause::MissingSubmission, reason)) => {
            ValueResult::unresolved(State::MissingSubmission, reason)
        }
        Some((Cause::Infrastructure, reason)) => ValueResult::unresolved(State::Pending, reason),
        None => ValueResult::unresolved(State::Pending, format!("{test}: no result")),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod student_property_evaluation_tests {
    use super::*;
    #[test]
    fn student_check_operand_compares_scalar_types_and_missing_is_pending() {
        let doc = serde_json::json!({"status": 200, "nested": {"name": "ok"}});
        assert_eq!(
            simple_json_value(&doc, "$.nested.name"),
            Some(&Value::String("ok".into()))
        );
        assert_eq!(simple_json_value(&doc, "$.absent"), None);
        let expected = serde_json::json!(200);
        let observed = simple_json_value(&doc, "$.status").unwrap();
        assert_eq!(observed, &expected);
        assert_eq!(
            student_scalar_matches(observed, &serde_json::json!("200")),
            Some(true)
        );
        assert_eq!(
            student_scalar_matches(observed, &serde_json::json!("201")),
            Some(false)
        );
        assert_eq!(
            student_scalar_matches(observed, &serde_json::json!("oops")),
            None
        );
    }
}
