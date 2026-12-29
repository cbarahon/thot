//! Tests done by a program in the guest: those of the project and those included with Thot.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use serde_json::Value;
use sha2::{Digest, Sha256};
use thot_core::{
    guest_folders::GuestFolders,
    native_test::{
        AttemptKey, OUTPUT_ABI_VERSION, TestRequest, VERSION, standalone_exit_meaning,
        standalone_transfer_specs,
    },
    on_demand::frozen::{Binding, Node, Requirement},
    run_files::ReasonCode,
    sandbox_contracts::planning::{Cardinality, Operation, ParameterKind},
    sandbox_protocol::*,
};

use super::{Observation, OperationHandler, StepContext, bash};
use crate::{
    execution::{
        Result, StepResult,
        observation::{
            INTERNAL_TIMEOUT_EXIT_CODE, pull_capture, pull_native_outputs, standalone_outcome,
        },
        session::wait_until,
        transfer::guest_path,
    },
    sandbox_repository::on_demand::encode_id,
};

type Parameters = serde_json::Map<String, Value>;

/// A test program, with the little that some of them need apart from the rest.
pub(super) struct Program {
    needs: Needs,
}

#[derive(PartialEq, Eq)]
enum Needs {
    Nothing,
    /// It runs a script of the student, and saves how the script ended in a file.
    Script,
    /// It reads the results of other tests, even those that failed.
    Results,
    /// Its idempotency key has to be different for each student.
    OwnKey,
}

pub(super) static PROGRAM: Program = Program {
    needs: Needs::Nothing,
};
pub(super) static BASH: Program = Program {
    needs: Needs::Script,
};
pub(super) static RESULTS: Program = Program {
    needs: Needs::Results,
};
pub(super) static REST: Program = Program {
    needs: Needs::OwnKey,
};

impl OperationHandler for Program {
    fn accepts_failed_sources(&self) -> bool {
        self.needs == Needs::Results
    }

    fn run(
        &self,
        context: &mut StepContext<'_, '_>,
        observation: &mut Observation,
    ) -> StepResult<()> {
        let step = context.step;
        let (node, operation) = (step.node, step.operation);
        let offered = context.session.program(&node.id, context.deadline)?;
        let mut parameters = native_parameters(context)?;
        match self.needs {
            Needs::OwnKey => own_key(context, &mut parameters),
            Needs::Results => send_results(context, &mut parameters)?,
            Needs::Nothing | Needs::Script => {}
        }
        let output_id = output_attempt_id(
            &context.run.active.run_id,
            &context.student.student_id,
            &node.id,
            step.attempt,
        );
        let folders = context.session.folders()?;
        let output_dir = produces_files(operation)
            .then(|| guest_path(&folders.outputs().join(&output_id)))
            .transpose()?;
        let limits = context.limits();
        let argv = if operation.interface.is_some() {
            standalone_arguments(
                operation,
                &node.flags,
                &parameters,
                &context.values.repeated,
                output_dir.as_deref(),
                &folders,
            )?
        } else {
            let mut request = context.request(parameters);
            if !offered.output_specs.is_empty() {
                request.schema_version = OUTPUT_ABI_VERSION;
            }
            request.output_dir = output_dir;
            request.output_specs = offered.output_specs.clone();
            vec![serde_json::to_string(&request).map_err(|error| error.to_string())?]
        };
        let standalone = offered.interface.map(|interface| StandaloneLaunch {
            timeout_ms: limits.wall.as_millis() as u64,
            interface,
            operation: node.operation.clone(),
            attempt: step.attempt,
        });
        let result = context.execute(
            &offered,
            argv,
            &limits,
            limits.agent_seconds(),
            standalone,
            "native operation",
        )?;
        context.deadline = output_collection_deadline();
        self.judge(&result, operation, observation);
        if let Some(capture) = &result.capture {
            context.read_streams(capture, observation)?;
        } else if operation.interface.is_some() && result.status == ExecutionStatus::Completed {
            return Err("standalone result omitted its raw streams".into());
        } else {
            let errors = if result.platform_error {
                &result.diagnostics
            } else {
                &result.stderr
            };
            observation.stdout = result.stdout.clone().into_bytes();
            observation.stderr = errors.clone().into_bytes();
            observation.stdout_truncated = result.truncated;
            observation.stderr_truncated = result.truncated;
        }
        context.read_files(&output_id, &result, observation)?;
        if self.needs == Needs::Script && observation.outcome() == "completed" {
            bash::read_script_result(observation)?;
        }
        Ok(())
    }
}

impl Program {
    /// Write how the program ended, before its output is read.
    fn judge(
        &self,
        result: &ExecuteTaskResult,
        operation: &Operation,
        observation: &mut Observation,
    ) {
        let standalone = operation.interface.is_some();
        let (mut outcome, mut diagnostic, mut reason_code) = standalone_outcome(result, standalone);
        if standalone
            && outcome == "completed"
            && operation.implementation != "external"
            && let Some(code) = result.exit_code
            && code != 0
            && let Some(meaning) = standalone_exit_meaning(code)
        {
            diagnostic = Some(format!("test exit {code}: {meaning}"));
            if code == INTERNAL_TIMEOUT_EXIT_CODE {
                outcome = "timed_out";
                reason_code = Some(ReasonCode::TestTimeout);
            }
        }
        observation.outcome = Some(outcome.into());
        observation.process_diagnostic = diagnostic;
        observation.reason_code = reason_code;
        observation.retryable =
            result.platform_error && result.failure == Some(FailureKind::Transport);
        if observation.retryable {
            observation.reason_code = Some(ReasonCode::RetryableTransport);
        }
        observation.exit_code = result.exit_code;
        if standalone {
            observation.signal = result.signal;
            observation.runner_exit_code = result.exit_code;
            observation.runner_signal = result.signal;
            if self.needs == Needs::Script {
                // The result of the script is in its file.
                observation.exit_code = None;
                observation.signal = None;
            }
        }
    }
}

impl StepContext<'_, '_> {
    /// Limits of the program of the test.
    pub(super) fn limits(&self) -> TestLimits {
        test_limits(
            self.step.node.settings.timeout_seconds,
            self.run.configuration.cpus,
        )
    }

    /// Describe the test for a program that reads a request instead of a command line.
    pub(super) fn request(&self, parameters: Parameters) -> TestRequest {
        TestRequest {
            capture: None,
            schema_version: VERSION,
            key: AttemptKey {
                run_id: self.run.active.run_id.clone(),
                unit_id: self.student.student_id.clone(),
                platform_id: self.run.plan.platform_id.clone(),
                test_id: self.step.node.id.clone(),
                repetition: 1,
                attempt: self.step.attempt,
            },
            operation: self.step.node.operation.clone(),
            parameters,
            prior_results: vec![],
            output_dir: None,
            output_specs: vec![],
        }
    }

    /// Run a program in the guest and wait for its result.
    ///
    /// # Parameters
    /// - `offered`: program, already in the guest.
    /// - `argv`: its command line.
    /// - `limits`: time and processor limits of the test.
    /// - `timeout`: seconds after which the guest agent stops the program.
    /// - `standalone`: how to run a program that has its own command line.
    /// - `name`: what is executed, for the errors.
    pub(super) fn execute(
        &mut self,
        offered: &OfferedOperation,
        argv: Vec<String>,
        limits: &TestLimits,
        timeout: u32,
        standalone: Option<StandaloneLaunch>,
        name: &str,
    ) -> StepResult<ExecuteTaskResult> {
        let node = self.step.node;
        let configuration = &self.run.configuration;
        let (run_id, student_id) = (&self.run.active.run_id, &self.student.student_id);
        let folders = self.session.folders()?;
        let task = ExecuteTaskRequest {
            task_id: node.id.clone(),
            run_id: run_id.clone(),
            student_unit_id: student_id.clone(),
            working_dir: folders.student(),
            argv,
            limits: ExecutionLimits {
                cpu_time_limit: limits.cpu_seconds,
                memory_limit: u64::from(configuration.memory_mib) * 1024 * 1024,
                output_limits: StreamOutputLimits {
                    stdout: node.settings.stdout_bytes,
                    stderr: node.settings.stderr_bytes,
                },
            },
            timeout,
            stdout_limit: node.settings.stdout_bytes,
            stderr_limit: node.settings.stderr_bytes,
            is_preparation: false,
            standalone,
            module: Some(ModuleLaunch {
                module_id: offered.module_id.clone(),
                version: offered.version.clone(),
                package_sha256: offered.executable_sha256.clone(),
                package_path: offered.guest_path(&folders),
                capabilities: offered.capabilities.clone(),
            }),
        };
        let channel = self.session.channel()?;
        write_frame(channel, &AgentRequest::ExecuteTaskWithProgress(task))?;
        self.deadline = answer_deadline(limits);
        let result = loop {
            wait_until(channel, self.deadline)?;
            match read_frame::<_, AgentResponse>(channel)? {
                AgentResponse::TaskProgress { task_id, .. } if task_id == node.id => {}
                AgentResponse::ExecuteTaskResult(result) => break result,
                _ => return Err(format!("unexpected {name} result").into()),
            }
        };
        if result.run_id != *run_id
            || result.student_unit_id != *student_id
            || result.task_id != node.id
        {
            return Err(format!("{name} result identity mismatch").into());
        }
        Ok(result)
    }

    /// Read the output and the error output that the guest kept.
    pub(super) fn read_streams(
        &mut self,
        capture: &CaptureReference,
        observation: &mut Observation,
    ) -> StepResult<()> {
        let settings = &self.step.node.settings;
        if capture.stdout_bytes > settings.stdout_bytes as u64
            || capture.stderr_bytes > settings.stderr_bytes as u64
        {
            return Err("raw capture exceeds frozen stream limits".into());
        }
        let guest = self.session.guest()?;
        observation.stdout = pull_capture(guest, capture, false, self.deadline)?;
        observation.stderr = pull_capture(guest, capture, true, self.deadline)?;
        observation.stdout_truncated = capture.stdout_truncated;
        observation.stderr_truncated = capture.stderr_truncated;
        Ok(())
    }

    /// Read the files that the test produced.
    fn read_files(
        &mut self,
        output_id: &str,
        result: &ExecuteTaskResult,
        observation: &mut Observation,
    ) -> StepResult<()> {
        let operation = self.step.operation;
        let standalone = operation.interface.is_some();
        let specs = if operation.standalone_outputs.is_empty() {
            operation.output_specs.clone()
        } else {
            standalone_transfer_specs(&operation.standalone_outputs)?
        };
        if let Some(manifest) = &result.output_manifest {
            observation.artifacts = pull_native_outputs(
                self.session.guest()?,
                output_id,
                manifest,
                &specs,
                self.deadline,
                standalone,
            )?;
        } else if specs.iter().any(|spec| spec.required)
            && result.status == ExecutionStatus::Completed
            && (!standalone || result.exit_code == Some(0))
        {
            return Err("native result omitted its required output manifest".into());
        }
        Ok(())
    }
}

/// Tell whether a test can produce files.
fn produces_files(operation: &Operation) -> bool {
    !operation.output_specs.is_empty() || !operation.standalone_outputs.is_empty()
}

/// Write the parameters as the test receives them, after sending the files that they name.
pub(in crate::execution) fn native_parameters(
    context: &mut StepContext<'_, '_>,
) -> StepResult<Parameters> {
    let operation = context.step.operation;
    let mut parameters = Parameters::new();
    for (name, binding) in context.values.parameters.clone() {
        let spec = operation
            .parameters
            .get(&name)
            .ok_or_else(|| format!("unknown parameter {name}"))?;
        let value = match binding {
            // Several values of a single parameter are passed too: the test decides.
            Binding::Text(values) if values.len() == 1 && spec.cardinality != Cardinality::Many => {
                values.into_iter().next().into()
            }
            Binding::Text(values) => values.into(),
            Binding::Integer(value) => value.into(),
            Binding::Boolean(value) => value.into(),
            Binding::Scalar(value) | Binding::Json(value) => value,
            Binding::List(values) => values.into(),
            Binding::FileDelivery(delivery) => {
                file_parameter(context, &name, &delivery, spec.max_bytes)?.into()
            }
            Binding::DirectoryDelivery(delivery) => {
                directory_parameter(context, &delivery, spec.max_bytes)?.into()
            }
            Binding::DeliveryId(_) | Binding::FromResult(_) | Binding::StudentProperty(_) => {
                return Err(format!("parameter {name} has no value for the test").into());
            }
        };
        parameters.insert(name, value);
    }
    Ok(parameters)
}

/// Return the location in the guest of a delivered file, and send it if it is not there.
fn file_parameter(
    context: &mut StepContext<'_, '_>,
    name: &str,
    delivery: &str,
    max_bytes: Option<u64>,
) -> StepResult<String> {
    let acquired = context
        .evidence
        .acquired(delivery)
        .ok()
        .filter(|answer| answer["available"] == true)
        .ok_or_else(|| format!("file delivery {delivery} is unavailable"))?;
    if let Some(limit) = max_bytes
        && acquired["bytes"].as_u64().is_some_and(|size| size > limit)
    {
        return Err(format!("file delivery {delivery} exceeds the limit for {name}").into());
    }
    if let Some(path) = context.session.location(delivery) {
        if context.step.node.operation == "bash/run" {
            context.check_delivery(acquired)?;
        }
        return Ok(path.clone());
    }
    context.send_delivery(delivery, context.run.plan.settings.delivery.max_bytes)
}

/// Return the location in the guest of a delivered folder, and send it if it is not there.
fn directory_parameter(
    context: &mut StepContext<'_, '_>,
    delivery: &str,
    max_bytes: Option<u64>,
) -> StepResult<String> {
    if context.run.shares_inputs() {
        return Err("directory deliveries require transfer input mode".into());
    }
    let acquired = context
        .evidence
        .acquired(delivery)
        .ok()
        .filter(|answer| answer["available"] == true)
        .ok_or_else(|| format!("directory delivery {delivery} is unavailable"))?;
    context.check_delivery(acquired)?;
    if let Some(path) = context.session.location(delivery) {
        return Ok(path.clone());
    }
    let largest = context.run.plan.settings.delivery.max_bytes;
    context.send_delivery(delivery, max_bytes.unwrap_or(largest).min(largest))
}

/// Make the idempotency key of a request different for each student and platform.
fn own_key(context: &StepContext<'_, '_>, parameters: &mut Parameters) {
    if let Some(key) = parameters.get("idempotency_key").and_then(Value::as_str) {
        let key = scope_idempotency_key(
            key,
            &context.run.plan.project_id,
            &context.student.student_id,
            &context.run.plan.platform_id,
        );
        parameters.insert("idempotency_key".into(), key.into());
    }
}

/// Send the results that the test reads, in one file.
fn send_results(context: &mut StepContext<'_, '_>, parameters: &mut Parameters) -> StepResult<()> {
    let node = context.step.node;
    let fixture = selected_results_fixture(
        &context.run.plan.nodes,
        node,
        parameters,
        &context.evidence.results,
    )?;
    let path = guest_path(&context.session.folders()?.results().join(format!(
        "{}-{}.json",
        encode_id(&node.id),
        context.step.attempt
    )))?;
    let digest = format!("{:x}", Sha256::digest(&fixture));
    thot_core::sandbox_transfer::stage_stream(
        context.session.channel()?,
        fixture.as_slice(),
        &path,
        fixture.len() as u64,
        &digest,
        context.deadline,
    )?;
    parameters.insert("results_file".into(), path.into());
    Ok(())
}

fn scope_idempotency_key(key: &str, project: &str, student: &str, platform: &str) -> String {
    let scope = format!("{project}:{student}:{platform}");
    let digest = format!("{:x}", Sha256::digest(scope.as_bytes()));
    format!("{key}-{}", &digest[..16])
}

/// Write the command line of a test, once its files have a location in the guest.
///
/// # Parameters
/// - `operation`: contract of the operation.
/// - `flags`: switches of the test.
/// - `parameters`: values to pass.
/// - `repeated`: parameters that accept one value but received several.
/// - `output_dir`: folder for the files that the test produces.
/// - `folders`: folders of the guest.
pub(crate) fn standalone_arguments(
    operation: &Operation,
    flags: &[String],
    parameters: &Parameters,
    repeated: &BTreeSet<String>,
    output_dir: Option<&str>,
    folders: &GuestFolders,
) -> Result<Vec<String>> {
    let many = |name: &str| {
        repeated.contains(name)
            || operation
                .parameters
                .get(name)
                .is_some_and(|spec| spec.cardinality == Cardinality::Many)
    };
    let interface = operation.interface.ok_or("the test has no command line")?;
    for flag in flags {
        if !operation.flags.contains(flag) {
            return Err(format!("undeclared standalone switch {flag:?}"));
        }
    }
    for (name, value) in parameters {
        let spec = operation
            .parameters
            .get(name)
            .ok_or_else(|| format!("unknown standalone parameter {name:?}"))?;
        let runtime_limit = if name == "idempotency_key"
            && matches!(
                operation.id.as_str(),
                "rest/request" | "rest/collect" | "rest/request_from_result"
            ) {
            Some(127)
        } else {
            spec.max_bytes
        };
        if let Some(limit) = runtime_limit
            && !matches!(spec.kind, ParameterKind::File | ParameterKind::Directory)
        {
            let exceeds = |value: &Value| {
                value
                    .as_str()
                    .map_or_else(|| value.to_string().len(), str::len) as u64
                    > limit
            };
            let too_large = if many(name) {
                value
                    .as_array()
                    .is_some_and(|values| values.iter().any(exceeds))
            } else {
                exceeds(value)
            };
            if too_large {
                return Err(format!(
                    "{name}: standalone value exceeds declared byte limit"
                ));
            }
        }
    }
    let artifacts = produces_files(operation);
    let mut argv = thot_core::on_demand::standalone::argv(
        interface,
        &operation.id,
        flags,
        parameters
            .iter()
            .map(|(name, value)| (name.as_str(), (value, many(name))))
            .collect(),
        if artifacts {
            Some(output_dir.ok_or("attempt output directory missing")?)
        } else {
            None
        },
    )?;
    if matches!(
        operation.id.as_str(),
        "http/request"
            | "http/collect"
            | "rest/request"
            | "rest/collect"
            | "rest/request_from_result"
    ) && parameters.contains_key("session")
    {
        // The guest clone is private to one student and platform. Keep cookie
        // state in its workspace, outside attempt artifacts, so named sessions
        // can be shared by later HTTP nodes and disappear with the clone.
        let insertion = if artifacts {
            argv.len().saturating_sub(2)
        } else {
            argv.len()
        };
        argv.splice(
            insertion..insertion,
            [
                "--session_dir".to_owned(),
                guest_path(&folders.student().join(".thot/http-sessions"))?,
            ],
        );
    }
    Ok(argv)
}

/// Largest file with the results that a test asks for.
const MAX_RESULTS_FIXTURE_BYTES: usize = 16 * 1024 * 1024;

/// Write the results of the tests that the parameter `tests` selects, in the order of the plan.
///
/// # Parameters
/// - `nodes`: tests of the plan.
/// - `node`: test that reads the results. It has to require all of them.
/// - `parameters`: parameters of that test.
/// - `committed`: results of the earlier tests.
fn selected_results_fixture(
    nodes: &[Node],
    node: &Node,
    parameters: &Parameters,
    committed: &BTreeMap<String, Value>,
) -> Result<Vec<u8>> {
    let selectors = parameters
        .get("tests")
        .and_then(Value::as_array)
        .ok_or("data operation requires repeated --tests selectors")?;
    if selectors.is_empty()
        || selectors
            .iter()
            .any(|value| value.as_str().is_none_or(str::is_empty))
    {
        return Err("data operation requires nonempty test selectors".into());
    }
    let selects = |selector: &str, test: &str| {
        test == selector
            || test
                .strip_prefix(selector)
                .and_then(|tail| tail.strip_prefix('_'))
                .is_some_and(|digits| {
                    digits.len() >= 2 && digits.bytes().all(|byte| byte.is_ascii_digit())
                })
    };
    let selectors: Vec<&str> = selectors.iter().filter_map(Value::as_str).collect();
    let current = nodes
        .iter()
        .position(|candidate| candidate.id == node.id)
        .ok_or("current data operation is not in the frozen plan")?;
    let mut rows = Vec::new();
    for source in &nodes[..current] {
        if !selectors
            .iter()
            .any(|selector| selects(selector, &source.id))
        {
            continue;
        }
        if !node
            .requires
            .contains(&Requirement::Test(source.id.clone()))
        {
            return Err(format!(
                "selected source {} must be a declared predecessor",
                source.id
            ));
        }
        rows.push(committed.get(&source.id).ok_or_else(|| {
            format!("selected source {} has no committed observation", source.id)
        })?);
    }
    for selector in selectors {
        if !rows
            .iter()
            .any(|row| selects(selector, row["test_id"].as_str().unwrap_or_default()))
        {
            return Err(format!(
                "selected source {selector} is missing, future, or uncommitted"
            ));
        }
    }
    let bytes = serde_json::to_vec(&serde_json::json!({"schema_version":1,"observations":rows}))
        .map_err(|error| error.to_string())?;
    if bytes.len() > MAX_RESULTS_FIXTURE_BYTES {
        return Err("selected results exceed the 16 MiB fixture limit".into());
    }
    Ok(bytes)
}

/// Limits of one attempt of a test.
pub(in crate::execution) struct TestLimits {
    pub(in crate::execution) wall: Duration,
    pub(in crate::execution) cpu_seconds: u64,
}

impl TestLimits {
    pub(in crate::execution) fn agent_seconds(&self) -> u32 {
        u32::try_from(self.wall.as_secs()).unwrap_or(u32::MAX)
    }
}

/// Full limits for one attempt. Elapsed time always ends first.
///
/// # Parameters
/// - `timeout_seconds`: configured time of the test, in full for each attempt.
/// - `cpus`: virtual processors, which a program may use at the same time.
pub(in crate::execution) fn test_limits(timeout_seconds: u64, cpus: u32) -> TestLimits {
    TestLimits {
        wall: Duration::from_secs(timeout_seconds),
        cpu_seconds: timeout_seconds
            .saturating_mul(u64::from(cpus.max(1)))
            .saturating_add(10),
    }
}

/// When to stop waiting for the guest, whose own clock stops the test before.
///
/// The margin covers the start of the process and the sealing of its files.
fn answer_deadline(limits: &TestLimits) -> Instant {
    Instant::now() + limits.wall + Duration::from_secs(10)
}

/// Limit the copy of the output and files of a test that has ended.
pub(in crate::execution) fn output_collection_deadline() -> Instant {
    // The catalog caps one attempt's declared transfer at 64 MiB.
    Instant::now() + Duration::from_secs(120)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_plan::{node, nodes, operation};
    use serde_json::json;

    #[test]
    fn idempotency_keys_are_stable_but_scoped_to_student_and_platform() {
        let first = scope_idempotency_key("order", "handtime", "student-01", "alpine");
        assert_eq!(
            first,
            scope_idempotency_key("order", "handtime", "student-01", "alpine")
        );
        assert_ne!(
            first,
            scope_idempotency_key("order", "handtime", "student-02", "alpine")
        );
        assert_ne!(
            first,
            scope_idempotency_key("order", "handtime", "student-01", "debian")
        );
        assert!(first.len() <= 127);
    }

    #[test]
    fn http_named_sessions_receive_a_private_workspace_path_before_artifact_output() {
        let operation = operation(
            "http/collect",
            json!({
                "interface":"multi_v1", "flags":[],
                "parameters":{"session":{"kind":"text","cardinality":"one"}},
                "output_specs":[{"role":"body","path":"response.body","required":true,"max_bytes":1024}], "standalone_outputs":{}
            }),
        );
        let parameters =
            serde_json::Map::from_iter([("session".into(), Value::String("shopping".into()))]);
        let argv = standalone_arguments(
            &operation,
            &[],
            &parameters,
            &BTreeSet::new(),
            Some("/run/thot/outputs/attempts/abc"),
            &thot_core::guest_folders::GuestFolders::default(),
        )
        .unwrap();
        let session = argv
            .windows(2)
            .position(|pair| pair == ["--session_dir", "/work/student/.thot/http-sessions"])
            .unwrap();
        let output = argv
            .windows(2)
            .position(|pair| pair == ["--output_dir", "/run/thot/outputs/attempts/abc"])
            .unwrap();
        assert!(session < output);

        let parameters = serde_json::Map::new();
        let argv = standalone_arguments(
            &operation,
            &[],
            &parameters,
            &BTreeSet::new(),
            Some("/run/thot/outputs/attempts/abc"),
            &thot_core::guest_folders::GuestFolders::default(),
        )
        .unwrap();
        assert!(!argv.iter().any(|arg| arg == "--session_dir"));
    }

    #[test]
    fn selected_fixture_is_ordered_limited_and_versioned() {
        let plan = nodes(json!([{"id":"first"},{"id":"other"},{"id":"second"},{"id":"aggregate"}]));
        let aggregate =
            node(json!({"id":"aggregate","requires":[{"test":"second"},{"test":"first"}]}));
        let parameters = json!({"tests":["second","first"]});
        let committed = BTreeMap::from([
            (
                "first".into(),
                json!({"test_id":"first","status":"completed","exit_code":101,"stdout":"observed","stderr":"","stdout_truncated":false,"stderr_truncated":false}),
            ),
            (
                "other".into(),
                json!({"test_id":"other","status":"completed","exit_code":0,"stdout":"unrelated","stderr":"","stdout_truncated":false,"stderr_truncated":false}),
            ),
            (
                "second".into(),
                json!({"test_id":"second","status":"completed","exit_code":0,"stdout":"later","stderr":"","stdout_truncated":false,"stderr_truncated":false}),
            ),
        ]);
        let result = selected_results_fixture(
            &plan,
            &aggregate,
            parameters.as_object().unwrap(),
            &committed,
        )
        .unwrap();
        let fixture: Value = serde_json::from_slice(&result).unwrap();
        assert_eq!(fixture["schema_version"], 1);
        assert_eq!(fixture["observations"][0]["test_id"], "first");
        assert_eq!(fixture["observations"][0]["exit_code"], 101);
        assert_eq!(fixture["observations"][1]["test_id"], "second");
        assert_eq!(fixture["observations"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn selected_fixture_rejects_missing_future_and_unrequired_sources() {
        let plan = nodes(json!([{"id":"first"},{"id":"aggregate"},{"id":"future"}]));
        let parameters = json!({"tests":["future"]});
        let aggregate = node(json!({"id":"aggregate","requires":[{"test":"future"}]}));
        assert!(
            selected_results_fixture(
                &plan,
                &aggregate,
                parameters.as_object().unwrap(),
                &BTreeMap::new()
            )
            .unwrap_err()
            .contains("missing, future, or uncommitted")
        );
        let parameters = json!({"tests":["first"]});
        let aggregate = node(json!({"id":"aggregate","requires":[]}));
        let committed = BTreeMap::from([("first".into(), json!({"test_id":"first"}))]);
        assert!(
            selected_results_fixture(
                &plan,
                &aggregate,
                parameters.as_object().unwrap(),
                &committed
            )
            .unwrap_err()
            .contains("declared predecessor")
        );
    }
}
