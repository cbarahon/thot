//! CLI and JSON event helpers for Thot's native test executables.
use std::{
    env,
    io::{self, Read, Write},
    process::ExitCode,
};
use thot_core::native_test::{
    self, AttemptContext, Event, MAX_CONTEXT_BYTES, MAX_EVENTS, ModuleError, Observation,
    Operation, OperationSpecs, Parameters, VERSION,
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

pub type Handler = fn(
    &Operation,
    &Parameters,
    &AttemptContext,
    &mut TestContext<'_>,
) -> Result<Observation, ModuleError>;

/// Read the bounded attempt context from stdin, decode typed argv and emit one
/// terminal event. Every argument after argv[0] is operation data.
pub fn serve(operations: &OperationSpecs, handler: Handler) -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let mut output = io::stdout().lock();
    let context = decode_context(io::stdin().lock());
    let result = context.and_then(|context| {
        let (operation, parameters) = native_test::decode_args(&args, operations)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
        Ok((operation, parameters, context))
    });
    let result = match result {
        Ok((operation, parameters, context)) => handler(
            &operation,
            &parameters,
            &context,
            &mut TestContext {
                output: &mut output,
                sequence: 0,
            },
        ),
        Err(error) => Err(ModuleError::InvalidRequest {
            message: error.to_string(),
        }),
    };
    let event = match result {
        Ok(observation) => Event::Result {
            schema_version: VERSION,
            observation,
        },
        Err(error) => Event::Error {
            schema_version: VERSION,
            error,
        },
    };
    if write_event(&mut output, &event).is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn decode_context(reader: impl Read) -> io::Result<AttemptContext> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_CONTEXT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    native_test::decode_context(&bytes)
}

pub fn parameters<T: serde::de::DeserializeOwned>(
    parameters: &Parameters,
) -> Result<T, ModuleError> {
    serde_json::from_value(serde_json::Value::Object(
        parameters.clone().into_iter().collect(),
    ))
    .map_err(|error| ModuleError::InvalidRequest {
        message: error.to_string(),
    })
}

fn write_event(output: &mut dyn Write, event: &Event) -> io::Result<()> {
    serde_json::to_writer(&mut *output, event)?;
    output.write_all(b"\n")?;
    output.flush()
}
