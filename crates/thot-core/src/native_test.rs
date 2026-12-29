//! Process ABI shared by native test programs and sandbox agents.
//! Author: Carlos; created 2026-12-12; last edited 2026-12-13.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::Digest;

/// Version of the named argv and bounded stdin process interface.
pub const PROCESS_ABI: u32 = 3;
pub const VERSION: u32 = 1;
pub const OUTPUT_ABI_VERSION: u32 = 2;
pub const CAPABILITY: &str = "module.native-args-context";
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
pub const MAX_EVENTS: usize = 4096;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptKey {
    pub run_id: String,
    pub unit_id: String,
    pub platform_id: String,
    pub test_id: String,
    pub repetition: u32,
    pub attempt: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureOptions {
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
    pub timeout_ms: u64,
    pub directory: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaptureResult {
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub timed_out: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<CaptureOptions>,
    pub schema_version: u32,
    pub key: AttemptKey,
    pub operation: String,
    pub parameters: Map<String, Value>,
    /// Earlier observations selected by the engine from this unit and platform.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prior_results: Vec<Value>,
    /// Present only for ABI v2 operations declaring file outputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_specs: Vec<OutputSpec>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OutputSpec {
    pub role: String,
    pub path: String,
    pub required: bool,
    pub max_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OutputFile {
    pub role: String,
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OutputManifest {
    pub schema_version: u32,
    pub files: Vec<OutputFile>,
    pub sha256: String,
}

impl OutputManifest {
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_output_manifest(self)
    }
}

/// Validate output roles, paths, per-file limits, and the total transfer budget.
///
/// # Parameters
/// - `specs`: output declarations frozen into one native operation contract.
pub fn validate_output_specs(specs: &[OutputSpec]) -> Result<(), &'static str> {
    if specs.is_empty() || specs.len() > 64 {
        return Err("output declarations must contain 1..64 entries");
    }
    let mut roles = std::collections::BTreeSet::new();
    let mut paths = std::collections::BTreeSet::new();
    let mut total_bytes = 0u64;
    for output in specs {
        if output.role.is_empty()
            || output.role.len() > 128
            || output.role.bytes().any(|byte| byte.is_ascii_control())
            || output.max_bytes == 0
            || !safe_relative_path(&output.path)
            || !roles.insert(&output.role)
            || !paths.insert(&output.path)
        {
            return Err("invalid or duplicate output declaration");
        }
        total_bytes = total_bytes
            .checked_add(output.max_bytes)
            .ok_or("output transfer budget overflow")?;
        if total_bytes > 64 * 1024 * 1024 {
            return Err("aggregate output transfer budget exceeds 64 MiB");
        }
    }
    Ok(())
}

impl TestRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !matches!(self.schema_version, VERSION | OUTPUT_ABI_VERSION) {
            return Err("unsupported native test request version");
        }
        if self.schema_version == VERSION
            && (self.output_dir.is_some() || !self.output_specs.is_empty())
        {
            return Err("ABI v1 request cannot declare outputs");
        }
        if self.schema_version == OUTPUT_ABI_VERSION {
            let Some(directory) = self.output_dir.as_deref() else {
                return Err("ABI v2 request must declare its output directory");
            };
            // The agent checks that the folder is the one of its guest.
            let relative = directory
                .starts_with('/')
                .then(|| directory.rsplit_once("/outputs/attempts/"))
                .flatten()
                .map(|(_, task)| task);
            if !relative.is_some_and(|task| {
                !task.is_empty()
                    && task
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            }) || validate_output_specs(&self.output_specs).is_err()
            {
                return Err("invalid ABI v2 output directory or declarations");
            }
        }
        if let Some(capture) = &self.capture
            && (self.operation != "bash/run"
                || capture.stdout_bytes == 0
                || capture.stderr_bytes == 0
                || capture.stdout_bytes > 67108864
                || capture.stderr_bytes > 67108864
                || capture.timeout_ms == 0)
        {
            return Err("invalid binary capture options");
        }
        let key = &self.key;
        for value in [&key.run_id, &key.platform_id, &key.test_id, &self.operation] {
            if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
                return Err("invalid native test identity");
            }
        }
        if key.unit_id.is_empty() || key.unit_id.len() > 256 || key.unit_id.contains('\0') {
            return Err("invalid student identity");
        }
        if key.repetition == 0 || key.attempt == 0 {
            return Err("native test repetition and attempt must start at one");
        }
        Ok(())
    }
}

fn safe_relative_path(value: &str) -> bool {
    let path = std::path::Path::new(value);
    !value.is_empty()
        && !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "category", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModuleError {
    Infrastructure { message: String },
    InvalidRequest { message: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Progress {
        seq: u32,
        stage: String,
    },
    Result {
        schema_version: u32,
        observation: Observation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_manifest: Option<OutputManifest>,
    },
    Error {
        schema_version: u32,
        error: ModuleError,
    },
}

pub fn decode_output(output: &str) -> Result<Result<Observation, ModuleError>, &'static str> {
    decode_output_with_manifest(output)
        .map(|result| result.map(|(observation, _manifest)| observation))
}

pub fn decode_output_with_manifest(
    output: &str,
) -> Result<Result<(Observation, Option<OutputManifest>), ModuleError>, &'static str> {
    let mut expected = 1;
    let mut terminal = None;
    for line in output.lines() {
        if terminal.is_some() {
            return Err("native event after terminal result");
        }
        match serde_json::from_str(line).map_err(|_| "invalid native test event")? {
            Event::Progress { seq, stage }
                if seq == expected
                    && seq as usize <= MAX_EVENTS
                    && !stage.is_empty()
                    && stage.len() <= 256
                    && !stage.chars().any(char::is_control) =>
            {
                expected += 1;
            }
            Event::Result {
                schema_version,
                observation,
                output_manifest,
            } if matches!(schema_version, VERSION | OUTPUT_ABI_VERSION) => {
                if (schema_version == VERSION && output_manifest.is_some())
                    || (schema_version == OUTPUT_ABI_VERSION && output_manifest.is_none())
                {
                    return Err("native output manifest does not match ABI version");
                }
                if let Some(manifest) = &output_manifest {
                    manifest.validate()?;
                }
                terminal = Some(Ok((observation, output_manifest)));
            }
            Event::Error {
                schema_version: VERSION | OUTPUT_ABI_VERSION,
                error,
            } => {
                terminal = Some(Err(error));
            }
            _ => return Err("invalid native event sequence or version"),
        }
    }
    terminal.ok_or("missing native terminal result")
}

fn validate_output_manifest(manifest: &OutputManifest) -> Result<(), &'static str> {
    if manifest.schema_version != OUTPUT_ABI_VERSION || manifest.files.len() > 64 {
        return Err("invalid native output manifest version or file count");
    }
    let mut files = std::collections::BTreeSet::new();
    let mut roles = std::collections::BTreeSet::new();
    for file in &manifest.files {
        if file.role.is_empty()
            || !safe_relative_path(&file.path)
            || file.sha256.len() != 64
            || !file.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            || !files.insert(&file.path)
            || !roles.insert(&file.role)
        {
            return Err("invalid or duplicate native output manifest entry");
        }
    }
    let payload = serde_json::to_vec(&(manifest.schema_version, &manifest.files))
        .map_err(|_| "cannot encode native output manifest")?;
    let digest = format!("{:x}", sha2::Sha256::digest(payload));
    if digest != manifest.sha256 {
        return Err("native output manifest digest mismatch");
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StandaloneOutput {
    pub path: String,
    #[serde(default)]
    pub kind: StandaloneOutputKind,
    #[serde(default = "required_output")]
    pub required: bool,
    #[serde(default = "default_output_limit")]
    pub max_bytes: u64,
    pub max_files: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StandaloneOutputKind {
    #[default]
    File,
    Directory,
}

fn required_output() -> bool {
    true
}

fn default_output_limit() -> u64 {
    64 * 1024 * 1024
}

pub fn validate_standalone_outputs(
    outputs: &std::collections::BTreeMap<String, StandaloneOutput>,
) -> crate::on_demand::Result<()> {
    for (role, output) in outputs {
        crate::on_demand::validate_id(role, "output role")?;
        crate::on_demand::validate_local_path(&output.path, role)?;
        if !(1..=2_147_483_648).contains(&output.max_bytes)
            || match output.kind {
                StandaloneOutputKind::File => output.max_files.is_some(),
                StandaloneOutputKind::Directory => {
                    !(1..=100_000).contains(&output.max_files.unwrap_or(1024))
                }
            }
            || outputs.iter().any(|(other_role, other)| {
                other_role != role
                    && (other.path == output.path
                        || std::path::Path::new(&other.path).starts_with(&output.path))
            })
        {
            return Err(format!("{role}: invalid artifact declaration"));
        }
    }
    Ok(())
}

/// Transfer directory outputs as deterministic archives with one manifest entry per role.
pub fn standalone_transfer_specs(
    outputs: &std::collections::BTreeMap<String, StandaloneOutput>,
) -> crate::on_demand::Result<Vec<OutputSpec>> {
    validate_standalone_outputs(outputs)?;
    let specs: Vec<_> = outputs
        .iter()
        .map(|(role, output)| OutputSpec {
            role: role.clone(),
            path: match output.kind {
                StandaloneOutputKind::File => output.path.clone(),
                StandaloneOutputKind::Directory => format!("{}.tar", output.path),
            },
            required: output.required,
            max_bytes: output.max_bytes,
        })
        .collect();
    if !specs.is_empty() {
        validate_output_specs(&specs)?;
    }
    for (role, output) in outputs {
        let archive = format!("{}.tar", output.path);
        if output.kind == StandaloneOutputKind::Directory
            && outputs.values().any(|other| {
                std::path::Path::new(&archive).starts_with(&other.path)
                    || std::path::Path::new(&other.path).starts_with(&archive)
            })
        {
            return Err(format!(
                "{role}: directory archive conflicts with a declared path"
            ));
        }
    }
    Ok(specs)
}

impl OutputManifest {
    pub fn from_files(files: Vec<OutputFile>) -> crate::on_demand::Result<Self> {
        let schema_version = OUTPUT_ABI_VERSION;
        let payload =
            serde_json::to_vec(&(schema_version, &files)).map_err(|error| error.to_string())?;
        let manifest = Self {
            schema_version,
            files,
            sha256: format!("{:x}", sha2::Sha256::digest(payload)),
        };
        manifest.validate()?;
        Ok(manifest)
    }
}

pub const CHILD_RESULT_ROLE: &str = "child_result";
pub const CHILD_RESULT_PATH: &str = "child-result.json";
pub const CHILD_RESULT_FD: &str = "THOT_CHILD_RESULT_FD";
pub const CHILD_RESULT_MAX_BYTES: usize = 1024;

/// A finished submitted process, independent of the wrapper's execution status.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ChildResult {
    pub schema_version: u32,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
}

impl ChildResult {
    pub fn decode(bytes: &[u8]) -> crate::on_demand::Result<Self> {
        if bytes.len() > CHILD_RESULT_MAX_BYTES {
            return Err("child result exceeds its byte limit".into());
        }
        let result: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        if result.schema_version != 1
            || !matches!(
                (result.exit_code, result.signal),
                (Some(0..=255), None) | (None, Some(1..=64))
            )
        {
            return Err("invalid child result version or termination status".into());
        }
        Ok(result)
    }
}

/// Codes with which a test says that the infrastructure prevented its measurement.
pub const RESERVED_EXIT_CODES: std::ops::RangeInclusive<i32> = 101..=119;
/// Reserved code with which a test says that it crashed.
pub const TEST_CRASH_EXIT_CODE: i32 = 115;

/// Diagnostic meanings of the assigned exit codes.
///
/// Codes 1–10 apply only to internal tests. Codes from 101 apply to every test.
pub fn standalone_exit_meaning(code: i32) -> Option<&'static str> {
    Some(match code {
        0 => "measurement completed",
        1 => "measurement failed",
        2 => "invalid invocation",
        3 => "input could not be read",
        4 => "unsupported or malformed input",
        5 => "required dependency unavailable",
        6 => "measurement deadline expired",
        8 => "insufficient permissions",
        9 => "insufficient resources",
        10 => "output generation failed",
        101 => "required executable, interpreter or library missing",
        102 => "network unavailable or no route",
        103 => "DNS resolution failed",
        104 => "required service unavailable",
        105 => "authentication or authorization failed",
        106 => "sandbox permission or isolation restriction",
        107 => "storage exhausted or quota exceeded",
        108 => "memory or process capacity exhausted",
        109 => "required virtualization or hardware feature unavailable",
        110 => "incompatible runtime, tool version or platform",
        111 => "verified input missing or corrupted during staging",
        112 => "infrastructure I/O failure",
        113 => "required infrastructure operation timed out",
        114 => "required artifact storage unavailable",
        TEST_CRASH_EXIT_CODE => "the test crashed",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_v1_request_fixture_validates_and_round_trips() {
        let fixture = r#"{"schema_version":1,"key":{"run_id":"run-fixture","unit_id":"unit-fixture","platform_id":"alpine","test_id":"ova-import","repetition":1,"attempt":1},"operation":"libvirt/import_ova","parameters":{"ova":"/work/submission.ova"}}"#;
        let request: TestRequest = serde_json::from_str(fixture).unwrap();
        request.validate().unwrap();
        assert!(request.prior_results.is_empty());
        let encoded = serde_json::to_value(request).unwrap();
        let expected: Value = serde_json::from_str(fixture).unwrap();
        assert_eq!(encoded, expected);
    }

    #[test]
    fn abi_v1_terminal_event_fixture_decodes() {
        let output = r#"{"kind":"progress","seq":1,"stage":"import"}
{"kind":"result","schema_version":1,"observation":{"exit_code":0,"stdout":"imported","stderr":""}}"#;
        let observation = decode_output(output).unwrap().unwrap();
        assert_eq!(observation.exit_code, 0);
        assert_eq!(observation.stdout, "imported");
    }

    /// Validate typed parameters on a native request for a non-Bash operation.
    ///
    /// # Parameters
    /// This test takes no parameters.
    #[test]
    fn abi_v1_accepts_non_bash_typed_parameters() {
        let fixture = r#"{"schema_version":1,"key":{"run_id":"run","unit_id":"unit","platform_id":"debian","test_id":"probe","repetition":1,"attempt":1},"operation":"fixture/probe","parameters":{"partition_number":4,"read_only":true}}"#;
        let request: TestRequest = serde_json::from_str(fixture).unwrap();

        assert_eq!(request.validate(), Ok(()));
        assert_eq!(request.parameters["partition_number"], 4);
        assert_eq!(request.parameters["read_only"], true);
    }

    /// Ensure operation declarations cannot create an unbounded aggregate transfer.
    #[test]
    fn output_declarations_enforce_aggregate_transfer_limit() {
        let specs = (0..9)
            .map(|index| OutputSpec {
                role: format!("output-{index}"),
                path: format!("output-{index}.bin"),
                required: false,
                max_bytes: 8 * 1024 * 1024,
            })
            .collect::<Vec<_>>();
        assert!(validate_output_specs(&specs).is_err());
    }
}
