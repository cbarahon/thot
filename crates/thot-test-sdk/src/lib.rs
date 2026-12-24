//! CLI and JSON event helpers for Thot's native test executables.
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::ExitCode,
};
use thot_core::native_test::{
    Event, MAX_EVENTS, MAX_REQUEST_BYTES, ModuleError, OUTPUT_ABI_VERSION, Observation, OutputFile,
    OutputManifest, TestRequest, VERSION,
};

pub struct TestContext<'a> {
    output: &'a mut dyn Write,
    sequence: u32,
}

impl TestContext<'_> {
    pub fn progress(&mut self, stage: &str) -> io::Result<()> {
        if self.sequence as usize >= MAX_EVENTS
            || stage.is_empty()
            || stage.len() > 256
            || stage.chars().any(char::is_control)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid progress event",
            ));
        }
        self.sequence += 1;
        write_event(
            self.output,
            &Event::Progress {
                seq: self.sequence,
                stage: stage.into(),
            },
        )
    }
}

pub fn serve(
    handler: fn(&TestRequest, &mut TestContext<'_>) -> Result<Observation, ModuleError>,
) -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let mut output = io::stdout().lock();
    let request = match args.as_slice() {
        [run] if run == "run" => decode_request(io::stdin().lock()),
        [
            run,
            context,
            path,
            operation,
            reference,
            params,
            params_path,
        ] if run == "run"
            && context == "--context"
            && operation == "--operation"
            && params == "--params-file" =>
        {
            (|| {
                let mut value: serde_json::Value = decode_json(File::open(path)?)?;
                let object = value.as_object_mut().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "context must be a JSON object")
                })?;
                let operation = reference.to_str().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "operation must be UTF-8")
                })?;
                if object.contains_key("operation") || object.contains_key("parameters") {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "context already contains operation or parameters",
                    ));
                }
                object.insert("operation".into(), operation.into());
                object.insert("parameters".into(), decode_json(File::open(params_path)?)?);
                validate_request(serde_json::from_value(value)?)
            })()
        }
        [operation, parameters @ ..] if operation != "run" => (|| {
            let invalid =
                || io::Error::new(io::ErrorKind::InvalidInput, "invalid native arguments");
            let mut context: serde_json::Map<String, serde_json::Value> =
                decode_json(io::stdin().lock())?;
            if context.contains_key("operation") || context.contains_key("parameters") {
                return Err(invalid());
            }
            let mut values = serde_json::Map::new();
            for argument in parameters {
                let (name, encoded) = argument
                    .to_str()
                    .and_then(|arg| arg.split_once('='))
                    .ok_or_else(invalid)?;
                if name.is_empty()
                    || values
                        .insert(name.to_owned(), serde_json::from_str(encoded)?)
                        .is_some()
                {
                    return Err(invalid());
                }
            }
            context.insert(
                "operation".into(),
                operation.to_str().ok_or_else(invalid)?.into(),
            );
            context.insert("parameters".into(), values.into());
            validate_request(serde_json::from_value(context.into())?)
        })(),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: MODULE run [--context FILE --operation REF --params-file FILE]",
        )),
    };
    let event = match request {
        Err(error) => Event::Error {
            schema_version: VERSION,
            error: ModuleError::InvalidRequest {
                message: error.to_string(),
            },
        },
        Ok(request) => match handler(
            &request,
            &mut TestContext {
                output: &mut output,
                sequence: 0,
            },
        ) {
            Ok(observation) => match collect_output_manifest(&request) {
                Ok(output_manifest) => Event::Result {
                    schema_version: request.schema_version,
                    observation,
                    output_manifest,
                },
                Err(error) => Event::Error {
                    schema_version: request.schema_version,
                    error,
                },
            },
            Err(error) => Event::Error {
                schema_version: request.schema_version,
                error,
            },
        },
    };
    if write_event(&mut output, &event).is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn collect_output_manifest(request: &TestRequest) -> Result<Option<OutputManifest>, ModuleError> {
    if request.schema_version != OUTPUT_ABI_VERSION {
        return Ok(None);
    }
    let root = PathBuf::from(request.output_dir.as_deref().ok_or_else(|| {
        ModuleError::InvalidRequest {
            message: "ABI v2 request has no output directory".into(),
        }
    })?);
    let canonical_root = root
        .canonicalize()
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("output directory is unavailable: {error}"),
        })?;
    let mut files = Vec::new();
    for spec in &request.output_specs {
        let relative = Path::new(&spec.path);
        let path = root.join(relative);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !spec.required => continue,
            Err(error) => {
                return Err(ModuleError::Infrastructure {
                    message: format!("declared output {:?} is unavailable: {error}", spec.role),
                });
            }
        };
        let canonical = path
            .canonicalize()
            .map_err(|error| ModuleError::Infrastructure {
                message: format!("cannot resolve declared output {:?}: {error}", spec.role),
            })?;
        if metadata.file_type().is_symlink()
            || !metadata.is_file()
            || metadata.nlink() != 1
            || !canonical.starts_with(&canonical_root)
            || metadata.len() > spec.max_bytes
        {
            return Err(ModuleError::Infrastructure {
                message: format!(
                    "declared output {:?} violates its file or size policy",
                    spec.role
                ),
            });
        }
        let mut file = File::open(&path).map_err(|error| ModuleError::Infrastructure {
            message: format!("cannot open declared output {:?}: {error}", spec.role),
        })?;
        let mut hasher = Sha256::new();
        let size =
            io::copy(&mut file, &mut hasher).map_err(|error| ModuleError::Infrastructure {
                message: format!("cannot hash declared output {:?}: {error}", spec.role),
            })?;
        if size != metadata.len() || size > spec.max_bytes {
            return Err(ModuleError::Infrastructure {
                message: format!("declared output {:?} changed while hashing", spec.role),
            });
        }
        files.push(OutputFile {
            role: spec.role.clone(),
            path: spec.path.clone(),
            size_bytes: size,
            sha256: format!("{:x}", hasher.finalize()),
        });
    }
    let payload = serde_json::to_vec(&(OUTPUT_ABI_VERSION, &files)).map_err(|error| {
        ModuleError::Infrastructure {
            message: format!("cannot encode output manifest: {error}"),
        }
    })?;
    Ok(Some(OutputManifest {
        schema_version: OUTPUT_ABI_VERSION,
        files,
        sha256: format!("{:x}", Sha256::digest(payload)),
    }))
}

pub fn decode_request(reader: impl Read) -> io::Result<TestRequest> {
    validate_request(decode_json(reader)?)
}

fn decode_json<T: serde::de::DeserializeOwned>(reader: impl Read) -> io::Result<T> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_REQUEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "native test request exceeds size limit",
        ));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn validate_request(request: TestRequest) -> io::Result<TestRequest> {
    request
        .validate()
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidData, message))?;
    Ok(request)
}

pub fn parameters<T: serde::de::DeserializeOwned>(request: &TestRequest) -> Result<T, ModuleError> {
    serde_json::from_value(serde_json::Value::Object(request.parameters.clone())).map_err(|error| {
        ModuleError::InvalidRequest {
            message: error.to_string(),
        }
    })
}

fn write_event(output: &mut dyn Write, event: &Event) -> io::Result<()> {
    serde_json::to_writer(&mut *output, event)?;
    output.write_all(b"\n")?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use thot_core::native_test::decode_output;

    #[test]
    fn bounded_request_accepts_typed_parameters() {
        let request = br#"{"schema_version":1,"key":{"run_id":"run","unit_id":"unit","platform_id":"p","test_id":"t","repetition":1,"attempt":1},"operation":"fixture/read","parameters":{"count":12}}"#;
        let decoded = decode_request(&request[..]).unwrap();
        assert_eq!(decoded.parameters["count"], 12);
        assert!(decode_request(io::repeat(b' ')).is_err());
    }

    #[test]
    fn terminal_processing_preserves_nonzero_observation() {
        let mut bytes = Vec::new();
        TestContext {
            output: &mut bytes,
            sequence: 0,
        }
        .progress("read")
        .unwrap();
        let observation = Observation {
            exit_code: 75,
            stdout: "result\n".into(),
            stderr: String::new(),
        };
        write_event(
            &mut bytes,
            &Event::Result {
                schema_version: VERSION,
                observation: observation.clone(),
                output_manifest: None,
            },
        )
        .unwrap();
        let output = String::from_utf8(bytes).unwrap();
        assert_eq!(decode_output(&output), Ok(Ok(observation)));
        assert!(decode_output(&output.repeat(2)).is_err());
        assert!(decode_output(r#"{"kind":"progress","seq":2,"stage":"read"}"#).is_err());
        assert!(decode_output("").is_err());
    }
}

pub mod standalone;
