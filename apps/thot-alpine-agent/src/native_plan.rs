use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use thot_core::{
    native_test::{self, OperationSpecs},
    sandbox_contracts::PlatformCapability,
    sandbox_protocol::{
        ALPINE_NATIVE_TARGET, ExecuteTaskRequest, MAX_NATIVE_MODULE_BYTES, MAX_NATIVE_PLAN_BYTES,
        ModuleOffer, OfferedOperation, StageFileChunkRequest,
    },
};

pub struct NativePlan {
    module_root: PathBuf,
    offer: Option<ModuleOffer>,
    digest: String,
    sealed: bool,
    attempts: BTreeSet<(String, u32, u32)>,
}

impl Default for NativePlan {
    fn default() -> Self {
        Self {
            module_root: "/work/.thot/modules".into(),
            offer: None,
            digest: String::new(),
            sealed: false,
            attempts: BTreeSet::new(),
        }
    }
}

impl NativePlan {
    fn blob_path(&self, entry: &OfferedOperation) -> PathBuf {
        self.module_root
            .join(&entry.executable_sha256)
            .join("module")
    }

    pub fn offer(
        &mut self,
        offer: ModuleOffer,
        run_id: &str,
        unit_id: &str,
        available: &[PlatformCapability],
    ) -> Result<(&str, Vec<String>), &'static str> {
        if self.offer.is_some()
            || offer.run_id != run_id
            || offer.unit_id != unit_id
            || offer.target != ALPINE_NATIVE_TARGET
            || offer.process_abi != native_test::VERSION
            || offer.operations.is_empty()
            || offer.operations.len() > 256
        {
            return Err("invalid or out-of-scope module offer");
        }
        let mut tests = BTreeSet::new();
        let mut blob_sizes = BTreeMap::new();
        let mut missing = BTreeSet::new();
        for entry in &offer.operations {
            if !tests.insert(&entry.test_id)
                || entry.test_id.is_empty()
                || entry.test_id.len() > 256
                || entry.operation.is_empty()
                || entry.operation.len() > 256
                || entry.module_id.is_empty()
                || entry.version.is_empty()
                || !valid_digest(&entry.manifest_sha256)
                || !valid_digest(&entry.executable_sha256)
                || entry.length == 0
                || entry.length > MAX_NATIVE_MODULE_BYTES
                || entry
                    .capabilities
                    .iter()
                    .any(|required| !available.contains(required))
                || !valid_launch_capabilities(entry)
            {
                return Err("invalid module descriptor or unsupported capability");
            }
            if let Some(size) = blob_sizes.insert(&entry.executable_sha256, entry.length) {
                if size != entry.length {
                    return Err("conflicting executable lengths");
                }
            } else if !verify_blob(entry, &self.blob_path(entry)) {
                missing.insert(entry.executable_sha256.clone());
            }
        }
        if blob_sizes.values().sum::<u64>() > MAX_NATIVE_PLAN_BYTES {
            return Err("module offer exceeds clone quota");
        }
        self.digest = offer.digest().map_err(|_| "cannot hash module offer")?;
        self.offer = Some(offer);
        Ok((&self.digest, missing.into_iter().collect()))
    }

    pub fn check_chunk(&self, chunk: &StageFileChunkRequest) -> Result<(), &'static str> {
        let path = Path::new(&chunk.file_path);
        if !path.starts_with(&self.module_root) {
            return Ok(());
        }
        // Every executable in protocol v4 must be offered before transfer.
        let Some(entry) = self.offer.as_ref().and_then(|offer| {
            offer
                .operations
                .iter()
                .find(|entry| path == self.blob_path(entry))
        }) else {
            return Err("unoffered module path");
        };
        if self.sealed
            || entry.length != chunk.total_size
            || entry.executable_sha256 != chunk.expected_sha256
        {
            return Err("executable transfer was not offered");
        }
        Ok(())
    }

    pub fn seal(&mut self, digest: &str) -> Result<(), &'static str> {
        if digest != self.digest
            || !self.offer.as_ref().is_some_and(|offer| {
                offer
                    .operations
                    .iter()
                    .all(|entry| verify_blob(entry, &self.blob_path(entry)))
            })
        {
            return Err("cannot seal module offer with missing or corrupt executables");
        }
        self.sealed = true;
        Ok(())
    }

    pub fn check_task(&mut self, task: &ExecuteTaskRequest) -> Result<(), &'static str> {
        let Some(module) = &task.module else {
            return Ok(());
        };
        if !module.capabilities.iter().any(|cap| {
            cap.id == native_test::CAPABILITY && cap.version == native_test::CAPABILITY_VERSION
        }) {
            // Extern executables also carry attempt identity for scope and
            // replay checks, but they do not receive the SDK context on stdin.
        }
        let context = task
            .native_context
            .as_ref()
            .ok_or("module task is missing attempt context")?;
        context.validate()?;
        let Some(entry) = self.offer.as_ref().and_then(|offer| {
            offer.operations.iter().find(|entry| {
                entry.test_id == context.key.test_id
                    && entry.module_id == module.module_id
                    && entry.version == module.version
                    && entry.executable_sha256 == module.package_sha256
                    && self.blob_path(entry) == module.package_path
                    && entry.capabilities == module.capabilities
                    && entry.launch_kind == module.launch_kind
            })
        }) else {
            return Err("native task does not match the sealed offer");
        };
        let specs =
            OperationSpecs::from([(entry.operation.clone(), entry.parameter_specs.clone())]);
        let mut args = task
            .argv
            .iter()
            .map(std::ffi::OsString::from)
            .collect::<Vec<_>>();
        if entry.launch_kind != thot_core::sandbox_protocol::ModuleLaunchKind::Native {
            args.insert(0, std::ffi::OsString::from(&entry.operation));
        }
        let (operation, _) = native_test::decode_args(&args, &specs)
            .map_err(|_| "invalid native operation arguments")?;
        if operation != entry.operation {
            return Err("native task operation does not match the sealed offer");
        }
        if !self.sealed
            || self.offer.as_ref().is_none_or(|offer| {
                context.key.run_id != offer.run_id || context.key.unit_id != offer.unit_id
            })
        {
            return Err("native task does not match the sealed offer");
        }
        if !self.attempts.insert((
            context.key.test_id.clone(),
            context.key.repetition,
            context.key.attempt,
        )) {
            return Err("native test attempt has already started in this clone");
        }
        Ok(())
    }
}

fn valid_launch_capabilities(entry: &OfferedOperation) -> bool {
    use thot_core::sandbox_protocol::ModuleLaunchKind;
    let has = |name: &str, version: u16| {
        entry
            .capabilities
            .iter()
            .any(|cap| cap.id == name && cap.version == version)
    };
    match entry.launch_kind {
        ModuleLaunchKind::Native => {
            has(native_test::CAPABILITY, native_test::CAPABILITY_VERSION)
                && has("module.linux-x86_64-elf", 1)
        }
        ModuleLaunchKind::ExternElf => has("module.linux-x86_64-elf", 1) && has("process.argv", 1),
        ModuleLaunchKind::ExternShell => has("module.posix-shell", 1) && has("process.argv", 1),
    }
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn verify_blob(entry: &OfferedOperation, path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file()
        || meta.len() != entry.length
        || path.canonicalize().ok().as_deref() != Some(path)
    {
        return false;
    }
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let mut sha = Sha256::new();
    if io::copy(&mut file.take(entry.length + 1), &mut sha).ok() != Some(entry.length) {
        return false;
    }
    format!("{:x}", sha.finalize()) == entry.executable_sha256
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> ModuleOffer {
        ModuleOffer {
            run_id: "run".into(),
            unit_id: "unit".into(),
            target: ALPINE_NATIVE_TARGET.into(),
            process_abi: native_test::VERSION,
            operations: vec![OfferedOperation {
                test_id: "test".into(),
                operation: "stats/yaml_extract".into(),
                module_id: "thot.stats".into(),
                version: "1.0.0".into(),
                manifest_sha256: "a".repeat(64),
                executable_sha256: "b".repeat(64),
                length: 10,
                capabilities: [native_test::CAPABILITY, "module.linux-x86_64-elf"]
                    .into_iter()
                    .map(|id| PlatformCapability {
                        id: id.into(),
                        version: if id == native_test::CAPABILITY {
                            native_test::CAPABILITY_VERSION
                        } else {
                            1
                        },
                    })
                    .collect(),
                launch_kind: thot_core::sandbox_protocol::ModuleLaunchKind::Native,
                parameter_specs: serde_json::from_str(
                    r#"{"tests":{"kind":"text","cardinality":"many","required":true},"property":{"kind":"text","required":true},"JSONPath":{"kind":"query","required":true}}"#,
                )
                .unwrap(),
            }],
        }
    }

    #[test]
    fn only_announced_executable_chunks_can_enter_pending_plan() {
        let offer = offer();
        let entry = &offer.operations[0];
        let mut plan = NativePlan::default();
        let mut chunk = StageFileChunkRequest {
            task_id: "transfer".into(),
            file_path: entry.guest_path().display().to_string(),
            total_size: entry.length,
            expected_sha256: entry.executable_sha256.clone(),
            chunk_index: 0,
            final_chunk: false,
            bytes: vec![1],
        };
        assert!(plan.check_chunk(&chunk).is_err());
        let hash = offer.digest().unwrap();
        let (actual, missing) = plan
            .offer(offer.clone(), "run", "unit", &entry.capabilities)
            .unwrap();
        assert_eq!(actual, hash);
        assert_eq!(missing, [entry.executable_sha256.clone()]);
        assert!(plan.check_chunk(&chunk).is_ok());
        chunk.total_size += 1;
        assert!(plan.check_chunk(&chunk).is_err());
        assert!(plan.seal(&hash).is_err());
    }

    #[test]
    fn seal_rechecks_blob_and_binds_operation_and_attempt() {
        use thot_core::sandbox_protocol::{ExecutionLimits, ModuleLaunch, StreamOutputLimits};

        let temp = tempfile::tempdir().unwrap();
        let blob = b"example blob";
        let mut offer = offer();
        offer.operations[0].length = blob.len() as u64;
        offer.operations[0].executable_sha256 = format!("{:x}", Sha256::digest(blob));
        let entry = &offer.operations[0];
        let mut plan = NativePlan {
            module_root: temp.path().canonicalize().unwrap(),
            ..Default::default()
        };
        let path = plan.blob_path(entry);
        fs::create_dir(path.parent().unwrap()).unwrap();
        fs::write(&path, blob).unwrap();
        let (digest, needed) = plan
            .offer(offer.clone(), "run", "unit", &entry.capabilities)
            .unwrap();
        assert!(needed.is_empty());
        let digest = digest.to_owned();
        fs::write(&path, b"tampered").unwrap();
        assert!(plan.seal(&digest).is_err());
        fs::write(&path, blob).unwrap();
        plan.seal(&digest).unwrap();
        let context = native_test::AttemptContext {
            schema_version: native_test::VERSION,
            key: native_test::AttemptKey {
                run_id: "run".into(),
                unit_id: "unit".into(),
                platform_id: "alpine".into(),
                test_id: entry.test_id.clone(),
                repetition: 1,
                attempt: 1,
            },
            prior_results: vec![],
            artifact_roles: Default::default(),
        };
        let mut task = ExecuteTaskRequest {
            task_id: "task".into(),
            run_id: "run".into(),
            student_unit_id: "unit".into(),
            working_dir: "/work".into(),
            argv: vec![
                "stats/regex_extract".into(),
                "tests=[\"x\"]".into(),
                "property=stdout".into(),
                "JSONPath=$.x".into(),
            ],
            limits: ExecutionLimits {
                cpu_time_limit: 0,
                memory_limit: 0,
                output_limits: StreamOutputLimits {
                    stdout: 1024,
                    stderr: 1024,
                },
            },
            timeout: 1,
            stdout_limit: 1024,
            stderr_limit: 1024,
            is_preparation: false,
            native_context: Some(context),
            module: Some(ModuleLaunch {
                module_id: entry.module_id.clone(),
                version: entry.version.clone(),
                package_sha256: entry.executable_sha256.clone(),
                package_path: path,
                capabilities: entry.capabilities.clone(),
                launch_kind: entry.launch_kind,
            }),
        };
        assert!(plan.check_task(&task).is_err());
        task.argv[0] = entry.operation.clone();
        assert!(plan.check_task(&task).is_ok());
        assert!(plan.check_task(&task).is_err());
    }

    #[test]
    fn refuses_wrong_clone_and_missing_capabilities() {
        let mut plan = NativePlan::default();
        let offer = offer();
        assert!(
            plan.offer(
                offer.clone(),
                "run",
                "other",
                &offer.operations[0].capabilities
            )
            .is_err()
        );
        assert!(plan.offer(offer, "run", "unit", &[]).is_err());
    }
}
