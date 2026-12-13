use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use thot_core::{
    native_test::{self, TestRequest},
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
    attempt_outputs: BTreeMap<String, BTreeMap<String, u64>>,
}

impl Default for NativePlan {
    fn default() -> Self {
        Self {
            module_root: "/work/.thot/modules".into(),
            offer: None,
            digest: String::new(),
            sealed: false,
            attempts: BTreeSet::new(),
            attempt_outputs: BTreeMap::new(),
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
            || offer.process_abi != native_test::PROCESS_ABI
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
                || !has_capability(entry, native_test::CAPABILITY)
                || !(has_capability(entry, "module.linux-x86_64-elf")
                    || (entry.operation.starts_with("extern/")
                        && has_capability(entry, "module.posix-shell")))
            {
                return Err("invalid module descriptor or unsupported capability");
            }
            if !entry.output_specs.is_empty()
                && (!entry.capabilities.iter().any(|capability| {
                    capability.id == native_test::CAPABILITY
                        && capability.version == native_test::OUTPUT_ABI_VERSION as u16
                }))
            {
                return Err("output declarations require native JSON ABI v2");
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
        if !path.starts_with(&self.module_root)
            || path.file_name().and_then(|s| s.to_str()) != Some("module")
        {
            return Ok(());
        }
        // Every native executable in v3 must be offered before transfer.
        if self.sealed
            || !self.offer.as_ref().is_some_and(|offer| {
                offer.operations.iter().any(|entry| {
                    path == self.blob_path(entry)
                        && entry.length == chunk.total_size
                        && entry.executable_sha256 == chunk.expected_sha256
                })
            })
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
            return Err("only sealed native modules can execute");
        };
        if !module
            .capabilities
            .iter()
            .any(|cap| cap.id == native_test::CAPABILITY && (cap.version == 1 || cap.version == 2))
        {
            if module
                .capabilities
                .iter()
                .any(|cap| cap.id == "module.linux-x86_64-elf")
            {
                return Err("protocol 3 requires the native JSON ABI for ELF modules");
            }
            return Ok(());
        }
        let [json] = task.argv.as_slice() else {
            return Err("expected one native request");
        };
        let request: TestRequest =
            serde_json::from_str(json).map_err(|_| "invalid native request")?;
        if !self.sealed
            || !self.offer.as_ref().is_some_and(|offer| {
                offer.operations.iter().any(|entry| {
                    entry.test_id == request.key.test_id
                        && entry.operation == request.operation
                        && entry.module_id == module.module_id
                        && entry.version == module.version
                        && entry.executable_sha256 == module.package_sha256
                        && self.blob_path(entry) == module.package_path
                        && entry.capabilities == module.capabilities
                        && request.output_specs == entry.output_specs
                        && ((request.schema_version == native_test::OUTPUT_ABI_VERSION)
                            == !entry.output_specs.is_empty())
                })
            })
        {
            return Err("native task does not match the sealed offer");
        }
        let offer = self.offer.as_ref().expect("sealed offer");
        request.validate()?;
        if request.key.run_id != offer.run_id || request.key.unit_id != offer.unit_id {
            return Err("native request is outside the sealed clone");
        }
        if !self.attempts.insert((
            request.key.test_id,
            request.key.repetition,
            request.key.attempt,
        )) {
            return Err("native test attempt has already started in this clone");
        }
        if !request.output_specs.is_empty() {
            let output_id = request
                .output_dir
                .as_deref()
                .and_then(output_id)
                .ok_or("native output directory identity is invalid")?;
            let declared = request
                .output_specs
                .iter()
                .map(|spec| (spec.path.clone(), spec.max_bytes))
                .collect();
            if self
                .attempt_outputs
                .insert(output_id.into(), declared)
                .is_some()
            {
                return Err("native output directory identity was already used");
            }
        }
        Ok(())
    }

    /// Verify that a requested output file belongs to a completed native attempt.
    ///
    /// # Parameters
    /// - `output_id`: attempt-scoped output directory identity.
    /// - `path`: declared relative output path.
    /// - `max_bytes`: frozen size ceiling for the output file.
    pub fn check_output(
        &self,
        output_id: &str,
        path: &str,
        max_bytes: u64,
    ) -> Result<(), &'static str> {
        if self
            .attempt_outputs
            .get(output_id)
            .and_then(|files| files.get(path))
            == Some(&max_bytes)
        {
            Ok(())
        } else {
            Err("native output was not declared by a completed attempt")
        }
    }
}

/// Extract a safe hexadecimal output identity from a frozen guest output directory.
///
/// # Parameters
/// - `directory`: absolute ABI v2 output directory supplied in the native request.
fn output_id(directory: &str) -> Option<&str> {
    let id = directory.strip_prefix("/run/thot/outputs/attempts/")?;
    (id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) && !id.contains('/'))
        .then_some(id)
}

fn has_capability(entry: &OfferedOperation, name: &str) -> bool {
    entry
        .capabilities
        .iter()
        .any(|cap| cap.id == name && cap.version >= 1)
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
            process_abi: native_test::PROCESS_ABI,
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
                        version: 1,
                    })
                    .collect(),
                output_specs: Vec::new(),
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
        assert_eq!(
            missing.as_slice(),
            std::slice::from_ref(&entry.executable_sha256)
        );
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
        let mut request = TestRequest {
            capture: None,
            schema_version: native_test::VERSION,
            key: native_test::AttemptKey {
                run_id: "run".into(),
                unit_id: "unit".into(),
                platform_id: "alpine".into(),
                test_id: entry.test_id.clone(),
                repetition: 1,
                attempt: 1,
            },
            operation: "stats/regex_extract".into(),
            parameters: Default::default(),
            prior_results: vec![],
            output_dir: None,
            output_specs: vec![],
        };
        let mut task = ExecuteTaskRequest {
            task_id: "task".into(),
            run_id: "run".into(),
            student_unit_id: "unit".into(),
            working_dir: "/work".into(),
            argv: vec![serde_json::to_string(&request).unwrap()],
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
            module: Some(ModuleLaunch {
                module_id: entry.module_id.clone(),
                version: entry.version.clone(),
                package_sha256: entry.executable_sha256.clone(),
                package_path: path,
                capabilities: entry.capabilities.clone(),
            }),
        };
        assert!(plan.check_task(&task).is_err());
        request.operation.clone_from(&entry.operation);
        task.argv[0] = serde_json::to_string(&request).unwrap();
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
