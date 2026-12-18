use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};

use serde::Deserialize;
use serde_yaml::Value;
use sha2::{Digest, Sha256};
use thot_core::{
    native_test::{StandaloneOutput, validate_standalone_outputs},
    on_demand::{Result, standalone, validate_id, validate_local_path},
    sandbox_contracts::planning::{
        Binary, Operation, Parameter, ParameterKind, validate_parameter,
    },
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    path: String,
    sha256: Option<String>,
    #[serde(default)]
    flags: Vec<String>,
    #[serde(default)]
    parameters: BTreeMap<String, Parameter>,
    #[serde(default)]
    outputs: BTreeMap<String, StandaloneOutput>,
}

pub(super) fn compile(
    assessment: &Value,
    root: &Path,
    provider: &str,
) -> Result<BTreeMap<String, Operation>> {
    let Some(value) = assessment.get("extern") else {
        return Ok(BTreeMap::new());
    };
    let declarations: BTreeMap<String, Declaration> =
        serde_yaml::from_value(value.clone()).map_err(|error| format!("extern: {error}"))?;
    declarations
        .into_iter()
        .map(|(id, declaration)| {
            let field = format!("extern.{id}");
            validate_id(&id, &field)?;
            standalone::validate_flags(&declaration.flags)?;
            for (name, spec) in &declaration.parameters {
                standalone::validate_parameter_name(name)?;
                validate_parameter(spec)?;
                if spec.kind == ParameterKind::DeliveryId {
                    return Err(format!("{field}.{name}: delivery IDs are engine-owned"));
                }
            }
            validate_standalone_outputs(&declaration.outputs)?;
            let bytes = executable(root, &declaration.path)?;
            let sha256 = format!("{:x}", Sha256::digest(&bytes));
            if declaration
                .sha256
                .is_some_and(|expected| expected != sha256)
            {
                return Err(format!("{field}: executable SHA-256 mismatch"));
            }
            let operation = format!("extern/{id}");
            Ok((
                operation.clone(),
                Operation {
                    id: operation,
                    implementation: "external".into(),
                    platform: provider.into(),
                    capability: "module.standalone-cli/v1".into(),
                    abi: 1,
                    binary: Binary {
                        package: id,
                        build: env!("CARGO_PKG_VERSION").into(),
                        sha256,
                    },
                    parameters: declaration.parameters,
                    outputs: BTreeMap::from([
                        ("exit_code".into(), "integer".into()),
                        ("stdout".into(), "bytes".into()),
                        ("stderr".into(), "bytes".into()),
                    ]),
                    output_specs: Vec::new(),
                    risks: Vec::new(),
                    interface: Some(standalone::Interface::SingleV1),
                    flags: declaration.flags,
                    project_executable: Some(bytes),
                    standalone_outputs: declaration.outputs,
                },
            ))
        })
        .collect()
}

fn executable(root: &Path, path: &str) -> Result<Vec<u8>> {
    const LIMIT: u64 = 1024 * 1024;
    validate_local_path(path, "extern path")?;
    if !path.starts_with("definition/extern/") {
        return Err("extern path must be below definition/extern/".into());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)
        .map_err(|error| format!("{path}: {error}"))?;
    let mut components = path.split('/').peekable();
    while let Some(component) = components.next() {
        let component = std::ffi::CString::new(component).map_err(|error| error.to_string())?;
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | libc::O_NONBLOCK
            | if components.peek().is_some() {
                libc::O_DIRECTORY
            } else {
                0
            };
        // Open relative to the already confined directory, including during concurrent renames.
        let fd = unsafe { libc::openat(file.as_raw_fd(), component.as_ptr(), flags) };
        if fd < 0 {
            return Err(format!("{path}: {}", std::io::Error::last_os_error()));
        }
        // openat returned a new descriptor owned by this function.
        file = unsafe { File::from_raw_fd(fd) };
    }
    let metadata = file
        .metadata()
        .map_err(|error| format!("{path}: {error}"))?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(format!("{path}: expected a regular executable"));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{path}: {error}"))?;
    if bytes.is_empty() || bytes.len() as u64 > LIMIT {
        return Err(format!("{path}: executable size must be 1 byte to 1 MiB"));
    }
    Ok(bytes)
}
