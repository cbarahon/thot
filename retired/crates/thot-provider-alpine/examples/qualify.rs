//! Host qualification harness for the provider boundary, independent of the scheduler.
use std::{fs, path::PathBuf};
use thot_core::{sandbox_contracts::provider::*, sandbox_protocol::*};
use thot_provider_alpine::AlpineProvider;
struct Journal(PathBuf);
impl Ownership for Journal {
    fn commit(&mut self, resource: &OwnedResource) -> Result<(), String> {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.0)
            .map_err(|error| error.to_string())?;
        writeln!(file, "{}", serde_json::to_string(resource).unwrap())
            .and_then(|_| file.sync_all())
            .map_err(|error| error.to_string())
    }
}
fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 3
        && !(args.len() == 4 && args[3] == "--corrupt")
        && !(args.len() == 5 && args[3] == "--native")
    {
        return Err(
            "usage: qualify CONFIG_JSON CACHE RUN_DIRECTORY [--corrupt | --native BASH_MODULE]"
                .into(),
        );
    }
    let config: AlpineConfiguration =
        serde_json::from_slice(&fs::read(&args[0]).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    let cache = PathBuf::from(&args[1]);
    fs::create_dir_all(&cache).map_err(|error| error.to_string())?;
    let run = PathBuf::from(&args[2]);
    fs::create_dir_all(run.join("runtime/overlays")).map_err(|error| error.to_string())?;
    let provider = AlpineProvider;
    provider.preflight(&config, &cache)?;
    let baseline = provider.prepare(&config, &cache)?;
    println!("baseline {}", baseline.key);
    let mut ownership = Journal(run.join("ownership.jsonl"));
    for (index, student) in ["student-A", "student-B"].iter().enumerate() {
        let request = StudentEnvironment {
            cancel: Default::default(),
            run_id: run.file_name().unwrap().to_str().unwrap().into(),
            student_id: (*student).into(),
            runtime: run.join("runtime"),
        };
        let mut guest = provider.create_student(&config, &baseline, &request, &mut ownership)?;
        let task=ExecuteTaskRequest{task_id:format!("isolation-{index}"),run_id:request.run_id.clone(),student_unit_id:request.student_id.clone(),
            working_dir:"/work/student".into(),argv:vec!["/bin/bash".into(),"-c".into(),
                if index==0 {"echo private > sentinel; id -u; test ! -e /sys/class/net/eth0; grep -w no-kvmapf /proc/cmdline; echo student-A"}
                else {"test ! -e sentinel; id -u; test ! -e /sys/class/net/eth0; echo student-B"}.into()],
            limits:ExecutionLimits{cpu_time_limit:30,memory_limit:128*1024*1024,output_limits:StreamOutputLimits{stdout:16384,stderr:16384}},
            timeout:30,stdout_limit:16384,stderr_limit:16384,is_preparation:false,module:None};
        let result = (|| {
            if args.len() == 5 {
                native_probe(guest.as_mut(), &request, &args[4])?;
            }
            write_frame(guest.channel(), &AgentRequest::ExecuteTask(task))
                .map_err(|error| error.to_string())?;
            match read_frame::<_, AgentResponse>(guest.channel())
                .map_err(|error| error.to_string())?
            {
                AgentResponse::ExecuteTaskResult(result) if result.exit_code == Some(0) => {
                    if !result.stdout.contains("1001") || !result.stdout.contains(student) {
                        return Err("guest observation identity mismatch".into());
                    }
                    println!("{student}: {}", result.stdout.trim());
                    Ok(())
                }
                response => Err(format!("unexpected guest observation {response:?}")),
            }
        })();
        guest.close(&mut ownership)?;
        result?;
    }
    let warm = provider.prepare(&config, &cache)?;
    if warm.key != baseline.key {
        return Err("warm cache key changed".into());
    }
    println!("warm cache verified {}", warm.key);
    if args.len() == 4 {
        use std::os::unix::fs::PermissionsExt;
        let packages = baseline.disk.parent().unwrap().join("packages.txt");
        fs::set_permissions(&packages, fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())?;
        fs::write(&packages, b"corrupt").map_err(|error| error.to_string())?;
        fs::set_permissions(&packages, fs::Permissions::from_mode(0o400))
            .map_err(|error| error.to_string())?;
        if provider.prepare(&config, &cache).is_ok() {
            return Err("corrupt leased cache was accepted".into());
        }
        drop(warm);
        drop(baseline);
        let rebuilt = provider.prepare(&config, &cache)?;
        println!("corrupt cache quarantined and rebuilt {}", rebuilt.key);
    }
    Ok(())
}

fn native_probe(
    guest: &mut dyn Guest,
    environment: &StudentEnvironment,
    module: &str,
) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::{
        collections::BTreeMap,
        time::{Duration, Instant},
    };
    use thot_core::{
        native_test::{AttemptKey, TestRequest},
        sandbox_contracts::{PlatformCapability, TestModuleManifest},
    };
    let bytes = fs::read(module).map_err(|error| error.to_string())?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let capabilities = vec![
        PlatformCapability {
            id: "module.linux-x86_64-elf".into(),
            version: 1,
        },
        PlatformCapability {
            id: "module.native-args-context".into(),
            version: 1,
        },
    ];
    let manifest = TestModuleManifest {
        manifest_version: 1,
        module_id: "thot-test-bash".into(),
        version: "0.1.75".into(),
        package_sha256: digest.clone(),
        capabilities: capabilities.clone(),
        assets: vec![],
    };
    let operation = OfferedOperation {
        test_id: "native-probe".into(),
        operation: "bash/run".into(),
        module_id: manifest.module_id.clone(),
        version: manifest.version.clone(),
        manifest_sha256: format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&manifest).unwrap())
        ),
        executable_sha256: digest.clone(),
        length: bytes.len() as u64,
        capabilities: capabilities.clone(),
        output_specs: vec![],
    };
    let path = operation.guest_path();
    let offer = ModuleOffer {
        run_id: environment.run_id.clone(),
        unit_id: environment.student_id.clone(),
        target: ALPINE_NATIVE_TARGET.into(),
        process_abi: thot_core::native_test::PROCESS_ABI,
        operations: vec![operation],
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    guest.negotiate_modules(offer, &BTreeMap::from([(digest.clone(), bytes)]), deadline)?;
    let mut request = TestRequest {
        capture: Some(thot_core::native_test::CaptureOptions {
            stdout_bytes: 16384,
            stderr_bytes: 16384,
            timeout_ms: 30000,
            directory: None,
        }),
        schema_version: 1,
        key: AttemptKey {
            run_id: environment.run_id.clone(),
            unit_id: environment.student_id.clone(),
            platform_id: "alpine".into(),
            test_id: "native-probe".into(),
            repetition: 1,
            attempt: 1,
        },
        operation: "bash/run".into(),
        parameters: serde_json::json!({"script":"/work/.thot/provider-probe.sh","args":[]})
            .as_object()
            .unwrap()
            .clone(),
        prior_results: vec![],
        output_dir: None,
        output_specs: vec![],
    };
    let mut task = ExecuteTaskRequest {
        task_id: "native-probe".into(),
        run_id: environment.run_id.clone(),
        student_unit_id: environment.student_id.clone(),
        working_dir: "/work/student".into(),
        argv: vec![serde_json::to_string(&request).unwrap()],
        limits: ExecutionLimits {
            cpu_time_limit: 30,
            memory_limit: 128 * 1024 * 1024,
            output_limits: StreamOutputLimits {
                stdout: 16384,
                stderr: 16384,
            },
        },
        timeout: 30,
        stdout_limit: 16384,
        stderr_limit: 16384,
        is_preparation: false,
        module: Some(ModuleLaunch {
            module_id: manifest.module_id,
            version: manifest.version,
            package_sha256: digest,
            package_path: path,
            capabilities,
        }),
    };

    struct Probe {
        name: &'static str,
        script: &'static [u8],
        args: Vec<&'static str>,
        exit: Option<i32>,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        truncated: bool,
        timed_out: bool,
    }
    let cases = [
        Probe {
            name: "literal-75",
            script: b"printf '%s' \"$1\"; exit 75",
            args: vec!["space ; $(touch forbidden) '"],
            exit: Some(75),
            stdout: b"space ; $(touch forbidden) '".to_vec(),
            stderr: vec![],
            truncated: false,
            timed_out: false,
        },
        Probe {
            name: "status-99",
            script: b"printf 'failure' >&2; exit 99",
            args: vec![],
            exit: Some(99),
            stdout: vec![],
            stderr: b"failure".to_vec(),
            truncated: false,
            timed_out: false,
        },
        Probe {
            name: "binary-limits",
            script: br"(for ((i=0;i<20000;i++)); do printf '\377'; done) &
for ((i=0;i<20000;i++)); do printf '\376' >&2; done
wait",
            args: vec![],
            exit: Some(0),
            stdout: vec![255; 16384],
            stderr: vec![254; 16384],
            truncated: true,
            timed_out: false,
        },
        Probe {
            name: "timeout",
            script: b"printf start; sleep 60 & wait",
            args: vec![],
            exit: None,
            stdout: b"start".to_vec(),
            stderr: vec![],
            truncated: false,
            timed_out: true,
        },
    ];
    for (
        index,
        Probe {
            name,
            script,
            args,
            exit,
            stdout,
            stderr,
            truncated,
            timed_out,
        },
    ) in cases.into_iter().enumerate()
    {
        let destination = format!("/work/.thot/probe-{index}.sh");
        thot_core::sandbox_transfer::stage_stream(
            guest.channel(),
            script,
            &destination,
            script.len() as u64,
            &format!("{:x}", Sha256::digest(script)),
            Instant::now() + Duration::from_secs(30),
        )?;
        request.key.attempt = index as u32 + 1;
        request.parameters = serde_json::json!({"script":destination,"args":args})
            .as_object()
            .unwrap()
            .clone();
        request.capture.as_mut().unwrap().timeout_ms = if timed_out { 100 } else { 30000 };
        task.argv = vec![serde_json::to_string(&request).unwrap()];
        write_frame(guest.channel(), &AgentRequest::ExecuteTask(task.clone()))
            .map_err(|error| error.to_string())?;
        let AgentResponse::ExecuteTaskResult(result) =
            read_frame::<_, AgentResponse>(guest.channel()).map_err(|error| error.to_string())?
        else {
            return Err("unexpected capture probe response".into());
        };
        let capture = result.capture.ok_or("probe has no binary capture")?;
        if result.platform_error
            || result.exit_code != exit
            || result.timed_out != timed_out
            || capture.stdout_truncated != truncated
            || capture.stderr_truncated != truncated
        {
            return Err(format!("capture probe {name} has wrong status"));
        }
        for (is_stderr, expected) in [(false, stdout), (true, stderr)] {
            let mut actual = Vec::new();
            loop {
                write_frame(
                    guest.channel(),
                    &AgentRequest::ReadCapture {
                        capture_id: capture.id.clone(),
                        stderr: is_stderr,
                        offset: actual.len() as u64,
                    },
                )
                .map_err(|error| error.to_string())?;
                let AgentResponse::CaptureChunk { bytes, complete } =
                    read_frame::<_, AgentResponse>(guest.channel())
                        .map_err(|error| error.to_string())?
                else {
                    return Err("invalid capture chunk".into());
                };
                actual.extend(bytes);
                if complete {
                    break;
                }
            }
            let hash = if is_stderr {
                &capture.stderr_sha256
            } else {
                &capture.stdout_sha256
            };
            if actual != expected || format!("{:x}", Sha256::digest(&actual)) != *hash {
                return Err(format!("capture probe {name} bytes differ"));
            }
        }
        println!("{}: {name} verified", environment.student_id);
    }
    Ok(())
}
