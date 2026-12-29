use crate::layout::layout;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use thot_core::{
    guest_folders::remove_tree,
    native_test::{self, TestRequest},
    sandbox_contracts::PlatformCapability,
    sandbox_protocol::{
        ALPINE_NATIVE_TARGET, ExecuteTaskRequest, MAX_NATIVE_MODULE_BYTES, MAX_NATIVE_PLAN_BYTES,
        ModuleOffer, OfferedOperation, StageFileChunkRequest, output_attempt_id,
    },
};

pub struct NativePlan {
    module_root: PathBuf,
    offer: Option<ModuleOffer>,
    digest: String,
    sealed: bool,
    attempts: BTreeSet<(String, u32, u32)>,
    attempt_outputs: BTreeMap<String, BTreeMap<String, u64>>,
    standalone_evidence: Option<(Option<String>, Option<String>)>,
}

impl Default for NativePlan {
    fn default() -> Self {
        Self {
            module_root: layout().folders.modules(),
            offer: None,
            digest: String::new(),
            sealed: false,
            attempts: BTreeSet::new(),
            attempt_outputs: BTreeMap::new(),
            standalone_evidence: None,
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
                || if entry.interface.is_some() {
                    !has_capability(entry, "module.standalone-cli")
                } else {
                    !has_capability(entry, native_test::CAPABILITY)
                }
                || !(has_capability(entry, "module.linux-x86_64-elf")
                    || (entry.operation.starts_with("extern/")
                        && has_capability(entry, "module.posix-shell")))
            {
                return Err("invalid module descriptor or unsupported capability");
            }
            if entry.interface.is_some() {
                if !entry.output_specs.is_empty() {
                    native_test::validate_output_specs(&entry.output_specs)?;
                }
                native_test::standalone_transfer_specs(&entry.standalone_outputs)
                    .map_err(|_| "invalid standalone outputs")?;
                if !entry.output_specs.is_empty() && !entry.standalone_outputs.is_empty() {
                    return Err("conflicting standalone output declarations");
                }
            } else if !entry.standalone_outputs.is_empty() {
                return Err("SDK operation cannot declare standalone outputs");
            }
            if entry.interface.is_none()
                && !entry.output_specs.is_empty()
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
        if path.starts_with(layout().folders.captures()) {
            return Err("cannot stage captured streams");
        }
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

    pub fn check_task(
        &mut self,
        task: &ExecuteTaskRequest,
    ) -> Result<Option<OfferedOperation>, &'static str> {
        let Some(module) = &task.module else {
            return Err("only sealed native modules can execute");
        };
        let offer = self
            .offer
            .as_ref()
            .filter(|offer| {
                self.sealed && offer.run_id == task.run_id && offer.unit_id == task.student_unit_id
            })
            .ok_or("task has no sealed module offer")?;
        let entry = offer
            .operations
            .iter()
            .find(|entry| {
                entry.test_id == task.task_id
                    && entry.module_id == module.module_id
                    && entry.version == module.version
                    && entry.executable_sha256 == module.package_sha256
                    && self.blob_path(entry) == module.package_path
                    && entry.capabilities == module.capabilities
            })
            .ok_or("native task does not match the sealed offer")?;
        if let Some(launch) = &task.standalone {
            if entry.interface != Some(launch.interface)
                || entry.operation != launch.operation
                || launch.attempt == 0
                || launch.timeout_ms == 0
                || launch.timeout_ms > u64::from(task.timeout) * 1000
                || task.is_preparation
            {
                return Err("invalid standalone attempt identity");
            }
            check_argv(task, entry)?;
            if !self
                .attempts
                .insert((task.task_id.clone(), 1, launch.attempt))
            {
                return Err("native test attempt has already started in this clone");
            }
            return Ok(Some(entry.clone()));
        }
        if entry.interface.is_some() {
            return Err("standalone operation requires a standalone launch");
        }
        let [json] = task.argv.as_slice() else {
            return Err("expected one native request");
        };
        let request: TestRequest =
            serde_json::from_str(json).map_err(|_| "invalid native request")?;
        if entry.test_id != request.key.test_id
            || entry.operation != request.operation
            || request.output_specs != entry.output_specs
            || ((request.schema_version == native_test::OUTPUT_ABI_VERSION)
                != !entry.output_specs.is_empty())
        {
            return Err("native request does not match the sealed offer");
        }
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
        Ok(None)
    }

    pub fn complete_standalone(
        &mut self,
        task: &ExecuteTaskRequest,
        result: &thot_core::sandbox_protocol::ExecuteTaskResult,
    ) {
        let Some(launch) = &task.standalone else {
            return;
        };
        let output = result.output_manifest.as_ref().map(|manifest| {
            let id = output_attempt_id(
                &task.run_id,
                &task.student_unit_id,
                &task.task_id,
                launch.attempt,
            );
            self.attempt_outputs.insert(
                id.clone(),
                manifest
                    .files
                    .iter()
                    .map(|file| (file.path.clone(), file.size_bytes.max(1)))
                    .collect(),
            );
            id
        });
        self.standalone_evidence = Some((
            output,
            result.capture.as_ref().map(|capture| capture.id.clone()),
        ));
    }

    pub fn discard_standalone_evidence(&mut self) {
        if let Some((output, capture)) = self.standalone_evidence.take() {
            if let Some(id) = output {
                self.attempt_outputs.remove(&id);
                crate::output::discard(&layout().folders.outputs().join(id));
            }
            if let Some(id) = capture
                && let Ok(path) = crate::capture::directory(&id)
            {
                let _ = remove_tree(&path);
            }
        }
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

impl Drop for NativePlan {
    fn drop(&mut self) {
        self.discard_standalone_evidence();
    }
}

fn check_argv(task: &ExecuteTaskRequest, entry: &OfferedOperation) -> Result<(), &'static str> {
    use thot_core::on_demand::standalone::{Interface, validate_flags, validate_parameter_name};
    let mut args = task.argv.as_slice();
    let mut bytes = 0;
    for arg in args {
        bytes += arg.len() + 1 + std::mem::size_of::<usize>();
        if arg.len() > 65_536 || bytes > 128 * 1024 || arg.contains('\0') {
            return Err("invalid standalone argument size or content");
        }
    }
    if entry.interface == Some(Interface::MultiV1) {
        let (selector, tail) = args.split_first().ok_or("missing operation selector")?;
        if selector != &entry.operation {
            return Err("standalone selector does not match the offer");
        }
        args = tail;
    }
    let switch_count = args
        .iter()
        .take_while(|arg| arg.starts_with('-') && !arg.starts_with("--"))
        .count();
    let (switches, mut pairs) = args.split_at(switch_count);
    let switches = switches
        .iter()
        .map(|arg| arg[1..].into())
        .collect::<Vec<_>>();
    validate_flags(&switches).map_err(|_| "invalid standalone switches")?;
    if !entry.output_specs.is_empty() || !entry.standalone_outputs.is_empty() {
        let attempt = task
            .standalone
            .as_ref()
            .ok_or("missing standalone launch")?
            .attempt;
        let id = output_attempt_id(&task.run_id, &task.student_unit_id, &task.task_id, attempt);
        let suffix = [
            "--output_dir".to_owned(),
            layout().folders.outputs().join(id).display().to_string(),
        ];
        pairs = pairs
            .strip_suffix(&suffix)
            .ok_or("invalid standalone attempt output directory")?;
    }
    if !pairs.len().is_multiple_of(2)
        || pairs.as_chunks::<2>().0.iter().any(|pair| {
            pair[0]
                .strip_prefix("--")
                .is_none_or(|name| validate_parameter_name(name).is_err())
        })
    {
        return Err("invalid standalone named arguments");
    }
    Ok(())
}

/// Extract a safe hexadecimal output identity from a frozen guest output directory.
///
/// # Parameters
/// - `directory`: absolute ABI v2 output directory supplied in the native request.
pub(crate) fn output_id(directory: &str) -> Option<&str> {
    let id = Path::new(directory)
        .strip_prefix(layout().folders.outputs())
        .ok()?
        .to_str()?;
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
                interface: None,
                standalone_outputs: Default::default(),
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
            file_path: entry.guest_path(&layout().folders).display().to_string(),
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
        let mut plan = NativePlan::default();
        plan.module_root = temp.path().canonicalize().unwrap();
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
            task_id: entry.test_id.clone(),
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
            standalone: None,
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
    #[tokio::test]
    #[ignore = "requires an isolated root mount namespace and a built output fixture"]
    async fn standalone_agents_launch_plain_and_sdk_executables() {
        use std::{os::unix::fs::PermissionsExt, sync::Mutex};
        use thot_core::{
            on_demand::standalone::Interface,
            sandbox_protocol::{
                ExecutionLimits, ExecutionStatus, ModuleLaunch, StandaloneLaunch,
                StreamOutputLimits,
            },
        };

        crate::executor::configure_provider(&std::env::var("THOT_TEST_PROVIDER").unwrap()).unwrap();
        let executable = std::env::var("THOT_TEST_FIXTURE").unwrap();
        fs::create_dir_all("/work/student").unwrap();
        fs::set_permissions("/work/student", fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all("/work/.thot/inputs").unwrap();
        let input_archive = "/work/.thot/inputs/external-fixture.tar";
        let archive_file = fs::File::create(input_archive).unwrap();
        let mut archive = tar::Builder::new(archive_file);
        let mut directory_header = tar::Header::new_ustar();
        directory_header.set_entry_type(tar::EntryType::Directory);
        directory_header.set_size(0);
        directory_header.set_mode(0o755);
        directory_header.set_cksum();
        archive
            .append_data(&mut directory_header, "nested/", std::io::empty())
            .unwrap();
        let mut file_header = tar::Header::new_ustar();
        file_header.set_size(7);
        file_header.set_mode(0o444);
        file_header.set_cksum();
        archive
            .append_data(&mut file_header, "nested/input.txt", &b"payload"[..])
            .unwrap();
        archive.finish().unwrap();
        let archive_digest = format!("{:x}", Sha256::digest(fs::read(input_archive).unwrap()));
        let directory_path = "/work/.thot/inputs/external-fixture";
        crate::executor::extract_directory_archive(
            Path::new(input_archive),
            Path::new(directory_path),
            64,
            4,
            &archive_digest,
        )
        .unwrap();
        let fixture = fs::read(executable).unwrap();
        let shell = b"#!/bin/sh\n[ \"$#\" -eq 5 ] || exit 90\n[ \"$1\" = -q ] || exit 91\n[ \"$2\" = --item ] || exit 92\n[ \"$3\" = 'two words' ] || exit 93\n[ \"$4\" = --item ] || exit 94\n[ \"$5\" = -draft ] || exit 95\nif read -r line; then exit 4; fi\nprintf '\\377left'\nprintf '\\376right' >&2\n";
        let python = b"#!/usr/bin/python3\nimport pathlib, sys\na=sys.argv[1:]\nassert a[:5] == ['-q','--item','two words','--item','-draft']\nassert a[5] == '--directory' and a[7] == '--output_dir'\ndata=pathlib.Path(a[6], 'nested', 'input.txt').read_bytes()\npathlib.Path(a[8], 'report.txt').write_bytes(data)\nsys.stdout.buffer.write(b'\\xffpython')\nsys.stderr.buffer.write(b'\\xfepython')\n";
        let missing_interpreter = b"#!/thot-test-missing-python\nexit 0\n";
        let reserved_external_status = b"#!/bin/sh\nprintf observation\nexit 101\n";
        let binding_fixture =
            include_bytes!("../../../examples/sandbox-contracts/extern/tests/binding-fixture.sh");
        for (index, (operation, blob, size)) in [
            ("extern/plain", shell.as_slice(), None),
            ("extern/python", python.as_slice(), None),
            (
                "extern/missing-interpreter",
                missing_interpreter.as_slice(),
                None,
            ),
            (
                "extern/status-101",
                reserved_external_status.as_slice(),
                None,
            ),
            ("extern/binding-fixture", binding_fixture.as_slice(), None),
            ("extern/compiled", fixture.as_slice(), Some(1_u64)),
            ("test/output_fixture", fixture.as_slice(), Some(1_u64)),
            ("test/output_fixture", fixture.as_slice(), Some(65011712)),
        ]
        .into_iter()
        .enumerate()
        {
            let mut plan = NativePlan::default();
            let mut offer = offer();
            let entry = &mut offer.operations[0];
            entry.interface = Some(Interface::SingleV1);
            entry.operation = operation.into();
            entry.length = blob.len() as u64;
            entry.executable_sha256 = format!("{:x}", Sha256::digest(blob));
            entry.capabilities = [
                "module.standalone-cli",
                if size.is_some() || blob.starts_with(b"\x7fELF") {
                    "module.linux-x86_64-elf"
                } else {
                    "module.posix-shell"
                },
            ]
            .into_iter()
            .map(|id| PlatformCapability {
                id: id.into(),
                version: 1,
            })
            .collect();
            let attempt = index as u32 + 1;
            let output_id = output_attempt_id("run", "unit", &entry.test_id, attempt);
            let mut argv = Vec::new();
            if operation == "extern/plain" {
                argv = vec![
                    "-q".into(),
                    "--item".into(),
                    "two words".into(),
                    "--item".into(),
                    "-draft".into(),
                ];
            }
            if operation == "extern/binding-fixture" {
                argv = vec![
                    "--label".into(),
                    "Part A".into(),
                    "--label".into(),
                    "-draft".into(),
                    "--empty".into(),
                    String::new(),
                    "--leading".into(),
                    "-leading".into(),
                ];
            }
            let has_output = size.is_some() || operation == "extern/python";
            if has_output {
                entry.output_specs = vec![native_test::OutputSpec {
                    role: if operation == "extern/python" {
                        "report"
                    } else {
                        "fixture"
                    }
                    .into(),
                    path: if operation == "extern/python" {
                        "report.txt"
                    } else {
                        "fixture.bin"
                    }
                    .into(),
                    required: true,
                    max_bytes: 65011712,
                }];
                if let Some(size) = size {
                    argv = vec![
                        "--size_bytes".into(),
                        size.to_string(),
                        "--output_dir".into(),
                        format!("/run/thot/outputs/attempts/{output_id}"),
                    ];
                } else {
                    argv = vec![
                        "-q".into(),
                        "--item".into(),
                        "two words".into(),
                        "--item".into(),
                        "-draft".into(),
                        "--directory".into(),
                        directory_path.into(),
                        "--output_dir".into(),
                        format!("/run/thot/outputs/attempts/{output_id}"),
                    ];
                }
            }
            let entry = entry.clone();
            let stream_limit = if operation == "extern/binding-fixture" {
                128
            } else {
                4
            };
            let blob_path = plan.blob_path(&entry);
            fs::create_dir_all(blob_path.parent().unwrap()).unwrap();
            fs::write(&blob_path, blob).unwrap();
            let digest = plan
                .offer(offer, "run", "unit", &crate::executor::capabilities())
                .unwrap()
                .0
                .to_owned();
            plan.seal(&digest).unwrap();
            let task = ExecuteTaskRequest {
                task_id: entry.test_id.clone(),
                run_id: "run".into(),
                student_unit_id: "unit".into(),
                working_dir: "/work/student".into(),
                argv,
                limits: ExecutionLimits {
                    cpu_time_limit: 10,
                    memory_limit: 256 * 1024 * 1024,
                    output_limits: StreamOutputLimits {
                        stdout: stream_limit,
                        stderr: 16,
                    },
                },
                timeout: 10,
                stdout_limit: stream_limit,
                stderr_limit: 16,
                is_preparation: false,
                standalone: Some(StandaloneLaunch {
                    interface: Interface::SingleV1,
                    operation: operation.into(),
                    attempt,
                    timeout_ms: 10000,
                }),
                module: Some(ModuleLaunch {
                    module_id: entry.module_id,
                    version: entry.version,
                    package_sha256: entry.executable_sha256,
                    package_path: blob_path,
                    capabilities: entry.capabilities,
                }),
            };
            let mut wrong = task.clone();
            wrong.standalone.as_mut().unwrap().operation = "extern/wrong".into();
            assert!(plan.check_task(&wrong).is_err());
            let sealed = plan.check_task(&task).unwrap();
            assert!(plan.check_task(&task).is_err());
            let result = crate::executor::execute_task(task.clone(), sealed, &Mutex::new(None))
                .await
                .unwrap();
            if operation == "extern/missing-interpreter" {
                assert_eq!(result.status, ExecutionStatus::PlatformError);
                assert!(result.platform_error);
                assert_eq!(result.exit_code, None);
                continue;
            }
            assert_eq!(
                result.status,
                ExecutionStatus::Completed,
                "{}",
                result.diagnostics
            );
            assert_eq!(
                result.exit_code,
                Some(if operation == "extern/status-101" {
                    101
                } else {
                    0
                })
            );
            let capture = result.capture.as_ref().unwrap();
            assert_eq!(
                capture.stdout_truncated,
                operation != "extern/binding-fixture"
            );
            assert!(!capture.stderr_truncated);
            plan.complete_standalone(&task, &result);
            if let Some(size) = size {
                let manifest = result.output_manifest.as_ref().unwrap();
                let file = &manifest.files[0];
                assert_eq!(file.size_bytes, size);
                let mut reference = Sha256::new();
                for i in 0..size.div_ceil(65536) {
                    reference.update(vec![0xa5; (size - i * 65536).min(65536) as usize]);
                }
                assert_eq!(file.sha256, format!("{:x}", reference.finalize()));
                assert!(plan.check_output(&output_id, "fixture.bin", size).is_ok());
            } else if operation == "extern/python" {
                let manifest = result.output_manifest.as_ref().unwrap();
                let output = &manifest.files[0];
                assert_eq!(output.size_bytes, 7);
                assert_eq!(output.sha256, format!("{:x}", Sha256::digest(b"payload")));
                assert!(plan.check_output(&output_id, "report.txt", 7).is_ok());
            } else if operation == "extern/binding-fixture" {
                let bytes = match crate::capture::read(&capture.id, false, 0).unwrap() {
                    thot_core::sandbox_protocol::AgentResponse::CaptureChunk { bytes, .. } => bytes,
                    _ => panic!("missing binding fixture stdout"),
                };
                assert_eq!(
                    bytes,
                    b"--label\0Part A\0--label\0-draft\0--empty\0\0--leading\0-leading\0"
                );
            } else {
                let bytes = match crate::capture::read(&capture.id, false, 0).unwrap() {
                    thot_core::sandbox_protocol::AgentResponse::CaptureChunk { bytes, .. } => bytes,
                    _ => panic!("missing stdout"),
                };
                assert_eq!(
                    bytes,
                    if operation == "extern/status-101" {
                        &b"obse"[..]
                    } else {
                        &b"\xfflef"[..]
                    }
                );
            }
        }
    }
    #[tokio::test]
    #[ignore = "requires an isolated root mount namespace and a built Bash runner"]
    async fn staged_bash_division_keeps_runner_and_child_statuses_separate() {
        use std::{os::unix::fs::PermissionsExt, sync::Mutex};
        use thot_core::{
            native_test::{
                CHILD_RESULT_MAX_BYTES, CHILD_RESULT_PATH, CHILD_RESULT_ROLE, ChildResult,
            },
            on_demand::standalone::Interface,
            sandbox_protocol::{
                AgentResponse, ExecutionLimits, ExecutionStatus, ModuleLaunch, StandaloneLaunch,
                StreamOutputLimits,
            },
        };

        crate::executor::configure_provider("kvm-alpine").unwrap();
        let executable = fs::read(std::env::var("THOT_TEST_BASH").unwrap()).unwrap();
        let mut plan = NativePlan::default();
        let mut offer = offer();
        let entry = &mut offer.operations[0];
        entry.interface = Some(Interface::SingleV1);
        entry.operation = "bash/run".into();
        entry.length = executable.len() as u64;
        entry.executable_sha256 = format!("{:x}", Sha256::digest(&executable));
        entry.capabilities[0].id = "module.standalone-cli".into();
        entry.output_specs = vec![native_test::OutputSpec {
            role: CHILD_RESULT_ROLE.into(),
            path: CHILD_RESULT_PATH.into(),
            required: true,
            max_bytes: CHILD_RESULT_MAX_BYTES as u64,
        }];
        let entry = entry.clone();
        let path = plan.blob_path(&entry);
        let mut stage = crate::executor::StageStore::new();
        let (digest, missing) = plan
            .offer(offer, "run", "unit", &crate::executor::capabilities())
            .unwrap();
        let digest = digest.to_owned();
        assert_eq!(
            missing.as_slice(),
            std::slice::from_ref(&entry.executable_sha256)
        );
        let parts = executable.chunks(64 * 1024);
        let count = parts.len();
        for (index, bytes) in parts.enumerate() {
            let last = index + 1 == count;
            let chunk = StageFileChunkRequest {
                task_id: "bash-module".into(),
                file_path: path.display().to_string(),
                total_size: entry.length,
                expected_sha256: entry.executable_sha256.clone(),
                chunk_index: index as u64,
                final_chunk: last,
                bytes: bytes.to_vec(),
            };
            plan.check_chunk(&chunk).unwrap();
            assert_eq!(stage.stage(chunk).unwrap().complete, last);
        }
        plan.seal(&digest).unwrap();
        fs::create_dir_all("/work/student").unwrap();
        fs::set_permissions("/work/student", fs::Permissions::from_mode(0o755)).unwrap();
        let reference = fs::read(std::env::var("THOT_TEST_DIVIDE").unwrap()).unwrap();
        let unrelated = b"printf '\\377'; exit 101";
        for (index, (script, values, code)) in [
            (reference.as_slice(), vec!["12", "3"], 0),
            (reference.as_slice(), vec!["12", "0"], 99),
            (unrelated.as_slice(), vec![], 101),
        ]
        .into_iter()
        .enumerate()
        {
            let attempt = index as u32 + 1;
            let file = format!("/work/.thot/inputs/script-{attempt}");
            assert!(
                stage
                    .stage(StageFileChunkRequest {
                        task_id: format!("script-{attempt}"),
                        file_path: file.clone(),
                        total_size: script.len() as u64,
                        expected_sha256: format!("{:x}", Sha256::digest(script)),
                        chunk_index: 0,
                        final_chunk: true,
                        bytes: script.to_vec(),
                    })
                    .unwrap()
                    .complete
            );
            let output = output_attempt_id("run", "unit", &entry.test_id, attempt);
            let mut argv = vec!["--script".into(), file];
            for value in values {
                argv.extend(["--args".into(), value.into()]);
            }
            argv.extend([
                "--output_dir".into(),
                format!("/run/thot/outputs/attempts/{output}"),
            ]);
            let task = ExecuteTaskRequest {
                task_id: entry.test_id.clone(),
                run_id: "run".into(),
                student_unit_id: "unit".into(),
                working_dir: "/work/student".into(),
                argv,
                limits: ExecutionLimits {
                    cpu_time_limit: 10,
                    memory_limit: 64 * 1024 * 1024,
                    output_limits: StreamOutputLimits {
                        stdout: 1024,
                        stderr: 1024,
                    },
                },
                timeout: 10,
                stdout_limit: 1024,
                stderr_limit: 1024,
                is_preparation: false,
                standalone: Some(StandaloneLaunch {
                    interface: Interface::SingleV1,
                    operation: "bash/run".into(),
                    attempt,
                    timeout_ms: 10000,
                }),
                module: Some(ModuleLaunch {
                    module_id: entry.module_id.clone(),
                    version: entry.version.clone(),
                    package_sha256: entry.executable_sha256.clone(),
                    package_path: path.clone(),
                    capabilities: entry.capabilities.clone(),
                }),
            };
            let sealed = plan.check_task(&task).unwrap();
            plan.discard_standalone_evidence();
            let result = crate::executor::execute_task(task.clone(), sealed, &Mutex::new(None))
                .await
                .unwrap();
            assert_eq!(
                result.status,
                ExecutionStatus::Completed,
                "{}",
                result.diagnostics
            );
            assert_eq!(result.exit_code, Some(0));
            plan.complete_standalone(&task, &result);
            let manifest = result.output_manifest.as_ref().unwrap();
            let bytes = match crate::output::read(
                &output,
                CHILD_RESULT_PATH,
                0,
                manifest.files[0].size_bytes,
            )
            .unwrap()
            {
                AgentResponse::OutputChunk {
                    bytes,
                    complete: true,
                    ..
                } => bytes,
                _ => panic!("missing child record"),
            };
            assert_eq!(
                format!("{:x}", Sha256::digest(&bytes)),
                manifest.files[0].sha256
            );
            assert_eq!(ChildResult::decode(&bytes).unwrap().exit_code, Some(code));
            let handle = &result.capture.as_ref().unwrap().id;
            let (stderr, expected): (bool, &[u8]) = match code {
                0 => (false, b"4\n"),
                99 => (true, b"Division by 0\n"),
                _ => (false, b"\xff"),
            };
            assert!(matches!(crate::capture::read(handle, stderr, 0).unwrap(),
                AgentResponse::CaptureChunk { bytes, complete:true } if bytes == expected));
        }
    }
}
