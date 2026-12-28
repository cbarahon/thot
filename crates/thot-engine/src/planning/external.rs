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
use thot_core::{
    native_test::{StandaloneOutput, standalone_transfer_specs},
    on_demand::{RelativePath, Result, standalone, validate_id, validate_local_path},
    run_files::FileReference,
    sandbox_contracts::planning::{
        Binary, Operation, Parameter, ParameterKind, validate_parameter,
    },
    sandbox_protocol::MAX_NATIVE_MODULE_BYTES,
};

use super::PlanFiles;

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

/// Read the programs of the project and describe the operations that run them.
///
/// # Parameters
/// - `assessment`: assessment with an optional `extern` section.
/// - `root`: project folder.
/// - `provider`: selected platform kind.
///
/// # Returns
/// The operations, and the content of the files that they refer to.
pub(super) fn compile(
    assessment: &Value,
    root: &Path,
    provider: &str,
) -> Result<(BTreeMap<String, Operation>, PlanFiles)> {
    let mut files = PlanFiles::new();
    let Some(value) = assessment.get("extern") else {
        return Ok((BTreeMap::new(), files));
    };
    let declarations: BTreeMap<String, Declaration> =
        serde_yaml::from_value(value.clone()).map_err(|error| format!("extern: {error}"))?;
    let operations = declarations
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
            standalone_transfer_specs(&declaration.outputs)?;
            let bytes = executable(root, &declaration.path)?;
            let saved = RelativePath::try_from(format!("files/extern/{id}"))?;
            let program = FileReference::new(saved.clone(), &bytes);
            files.insert(saved, bytes);
            let sha256 = program.sha256.clone();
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
                    packages: BTreeMap::new(),
                    required_settings: Default::default(),
                    interface: Some(standalone::Interface::SingleV1),
                    flags: declaration.flags,
                    project_executable: Some(program),
                    standalone_outputs: declaration.outputs,
                },
            ))
        })
        .collect::<Result<_>>()?;
    Ok((operations, files))
}

fn executable(root: &Path, path: &str) -> Result<Vec<u8>> {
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
    file.take(MAX_NATIVE_MODULE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{path}: {error}"))?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_NATIVE_MODULE_BYTES {
        return Err(format!("{path}: executable size must be 1 byte to 32 MiB"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    };

    fn root() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("thot-extern-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("definition/extern")).unwrap();
        root
    }

    #[test]
    fn payload_resolution_rejects_traversal_links_nonexecutables_and_oversize() {
        let root = root();
        let executable_path = root.join("definition/extern/tool");
        fs::write(&executable_path, b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&executable_path, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            executable(&root, "definition/extern/tool").unwrap(),
            b"#!/bin/sh\nexit 0\n"
        );
        assert!(executable(&root, "definition/extern/../tool").is_err());

        std::os::unix::fs::symlink("tool", root.join("definition/extern/link")).unwrap();
        assert!(executable(&root, "definition/extern/link").is_err());

        let plain = root.join("definition/extern/plain");
        fs::write(&plain, b"not executable").unwrap();
        fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(executable(&root, "definition/extern/plain").is_err());

        let large = root.join("definition/extern/large");
        File::create(&large)
            .unwrap()
            .set_len(MAX_NATIVE_MODULE_BYTES + 1)
            .unwrap();
        fs::set_permissions(&large, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(executable(&root, "definition/extern/large").is_err());

        let fifo = root.join("definition/extern/fifo");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o700) }, 0);
        assert!(executable(&root, "definition/extern/fifo").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn executable_digest_pin_is_checked_without_running_the_payload() {
        let root = root();
        let path = root.join("definition/extern/tool");
        let bytes = b"#!/bin/sh\nexit 0\n";
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        let wrong_pin = format!("{:x}", Sha256::digest(b"different bytes"));
        let assessment: Value = serde_yaml::from_str(&format!(
            "extern:\n  tool:\n    path: definition/extern/tool\n    sha256: {wrong_pin}\n"
        ))
        .unwrap();
        assert!(compile(&assessment, &root, "kvm-alpine").is_err());
        let right_pin = format!("{:x}", Sha256::digest(bytes));
        let assessment: Value = serde_yaml::from_str(&format!(
            "extern:\n  tool:\n    path: definition/extern/tool\n    sha256: {right_pin}\n"
        ))
        .unwrap();
        assert!(compile(&assessment, &root, "kvm-alpine").is_ok());
        fs::remove_dir_all(root).unwrap();
    }
}
