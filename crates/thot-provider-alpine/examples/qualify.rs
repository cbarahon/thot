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
    let script = b"printf 'native-sdk\\n'\n";
    let script_digest = format!("{:x}", Sha256::digest(script));
    thot_provider_alpine::transfer::stage_stream(
        guest.channel(),
        script.as_slice(),
        "/work/.thot/provider-probe.sh",
        script.len() as u64,
        &script_digest,
        deadline,
    )?;
    let request = TestRequest {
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
    let task = ExecuteTaskRequest {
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
    write_frame(guest.channel(), &AgentRequest::ExecuteTask(task))
        .map_err(|error| error.to_string())?;
    match read_frame::<_, AgentResponse>(guest.channel()).map_err(|error| error.to_string())? {
        AgentResponse::ExecuteTaskResult(result)
            if result.exit_code == Some(0) && result.stdout == "native-sdk\n" =>
        {
            println!("native SDK module verified for {}", environment.student_id);
            Ok(())
        }
        response => Err(format!("native SDK probe failed: {response:?}")),
    }
}
