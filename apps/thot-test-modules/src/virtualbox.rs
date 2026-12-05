use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    process::{Command, ExitCode},
};
use thot_core::native_test::{ModuleError, Observation, TestRequest};
use thot_test_sdk::{TestContext, parameters, serve};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parameters {
    name: String,
    ova: Option<String>,
}

fn main() -> ExitCode {
    serve(run)
}

fn run(request: &TestRequest, _: &mut TestContext<'_>) -> Result<Observation, ModuleError> {
    let input: Parameters = parameters(request)?;
    let identity = serde_json::to_vec(&(&request.key.run_id, &request.key.unit_id, &input.name))
        .map_err(|error| invalid(error.to_string()))?;
    let digest = format!("{:x}", Sha256::digest(identity));
    let vm = format!("thot-{}", &digest[..32]);
    let path;
    let args = match request.operation.as_str() {
        "VirtualBox/import_ova" => {
            let ova = input.ova.as_deref().ok_or_else(|| invalid("missing OVA"))?;
            path = Path::new(ova)
                .canonicalize()
                .map_err(|_| invalid("unavailable OVA"))?;
            if !path.is_file()
                || !(path.starts_with("/work") || path.starts_with("/run/thot/inputs"))
            {
                return Err(invalid("OVA must be a regular sandbox input file"));
            }
            vec![
                "import",
                path.to_str().ok_or_else(|| invalid("non-UTF-8 OVA path"))?,
                "--vsys",
                "0",
                "--vmname",
                &vm,
            ]
        }
        "VirtualBox/start_vm" => vec!["startvm", &vm, "--type", "headless"],
        "VirtualBox/stop_vm" => vec!["controlvm", &vm, "poweroff"],
        "VirtualBox/destroy_vm" => vec!["unregistervm", &vm, "--delete"],
        _ => return Err(invalid("unknown VirtualBox operation")),
    };
    let output = Command::new("VBoxManage")
        .args(args)
        .output()
        .map_err(|error| ModuleError::Infrastructure {
            message: format!("cannot execute sandbox VBoxManage: {error}"),
        })?;
    Ok(Observation {
        exit_code: output.status.code().unwrap_or(1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn invalid(message: impl Into<String>) -> ModuleError {
    ModuleError::InvalidRequest {
        message: message.into(),
    }
}
