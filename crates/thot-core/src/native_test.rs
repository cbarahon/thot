//! Process ABI shared by native test programs and sandbox agents.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const VERSION: u32 = 1;
pub const CAPABILITY: &str = "module.native-json";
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
pub struct TestRequest {
    pub schema_version: u32,
    pub key: AttemptKey,
    pub operation: String,
    pub parameters: Map<String, Value>,
    /// Earlier observations selected by the engine from this unit and platform.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prior_results: Vec<Value>,
}

impl TestRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != VERSION {
            return Err("unsupported native test request version");
        }
        let key = &self.key;
        for value in [
            &key.run_id,
            &key.unit_id,
            &key.platform_id,
            &key.test_id,
            &self.operation,
        ] {
            if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
                return Err("invalid native test identity");
            }
        }
        if key.repetition == 0 || key.attempt == 0 {
            return Err("native test repetition and attempt must start at one");
        }
        Ok(())
    }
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
    },
    Error {
        schema_version: u32,
        error: ModuleError,
    },
}

pub fn decode_output(output: &str) -> Result<Result<Observation, ModuleError>, &'static str> {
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
                schema_version: VERSION,
                observation,
            } => {
                terminal = Some(Ok(observation));
            }
            Event::Error {
                schema_version: VERSION,
                error,
            } => {
                terminal = Some(Err(error));
            }
            _ => return Err("invalid native event sequence or version"),
        }
    }
    terminal.ok_or("missing native terminal result")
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
}
