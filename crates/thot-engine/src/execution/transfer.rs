//! Copies the submissions and the test programs to the guest.
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Seek},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde_json::Value;
use sha2::{Digest, Sha256};
use thot_core::{
    on_demand::frozen::{DeliveryKind, FrozenPlan},
    sandbox_contracts::{
        PlatformCapability,
        provider::{Guest, VerifiedInput},
    },
    sandbox_protocol::*,
};

use super::{Result, StepResult, handlers::StepContext};

impl StepContext<'_, '_> {
    /// Make an acquired delivery available in the guest, as the platform is configured.
    ///
    /// # Parameters
    /// - `delivery`: delivery that `evidence` has.
    /// - `max_bytes`: largest content accepted from a folder.
    pub(super) fn send_delivery(&mut self, delivery: &str, max_bytes: u64) -> StepResult<String> {
        if self.run.shares_inputs() {
            let acquired = self.evidence.acquired(delivery)?.clone();
            self.share_delivery(delivery, &acquired)
        } else {
            self.copy_delivery(delivery, max_bytes)
        }
    }

    /// Mount an acquired file in the guest, without copying it.
    ///
    /// # Parameters
    /// - `delivery`: delivery to share.
    /// - `acquired`: answer of its download.
    pub(super) fn share_delivery(
        &mut self,
        delivery: &str,
        acquired: &Value,
    ) -> StepResult<String> {
        let path = publish_acquired_delivery(
            self.session.guest()?,
            acquired,
            delivery,
            self.deadline,
            self.run.transfer_timeout(),
        )?;
        self.session.sent(delivery, &path);
        Ok(path)
    }

    /// Copy the acquired file or folder to the guest.
    pub(super) fn copy_delivery(&mut self, delivery: &str, max_bytes: u64) -> StepResult<String> {
        let plan = &self.run.plan;
        let is_directory = plan
            .deliveries
            .get(delivery)
            .is_some_and(|role| role.kind == DeliveryKind::Directory);
        let path = stage_delivery(
            self.session.guest()?,
            self.evidence.acquired(delivery)?,
            delivery,
            self.deadline,
            self.run.transfer_timeout(),
            is_directory,
            max_bytes,
            plan.settings.delivery.max_files,
        )?;
        self.session.sent(delivery, &path);
        Ok(path)
    }

    /// Check again the copy of a delivery that is on this computer.
    pub(super) fn check_delivery(&self, acquired: &Value) -> Result<()> {
        verify_retained_delivery(
            acquired,
            self.deadline
                .min(Instant::now() + Duration::from_secs(self.run.transfer_timeout())),
        )
        .map(drop)
    }
}

/// A byte-verified package set offered to one authenticated guest session.
pub(super) struct NativeModuleBundle {
    pub(super) offer: ModuleOffer,
    pub(super) blobs: BTreeMap<String, Vec<u8>>,
    pub(super) by_test: BTreeMap<String, OfferedOperation>,
}

/// Freeze and verify the native modules needed by every native node in this run plan.
///
/// # Parameters
/// - `plan`: immutable run plan containing nodes and verified catalog operations.
/// - `catalog`: folder with the installed programs.
/// - `run`: run folder, which contains the programs of the project.
/// - `run_id`: active run identity bound into the guest module offer.
/// - `unit_id`: student unit identity bound into the guest module offer.
pub(super) fn native_module_offer(
    plan: &FrozenPlan,
    catalog: &Path,
    run: &Path,
    run_id: &str,
    unit_id: &str,
) -> Result<NativeModuleBundle> {
    let mut blobs = BTreeMap::new();
    let mut by_test = BTreeMap::new();
    for node in &plan.nodes {
        let operation = plan.operation(node)?;
        if !operation.is_program() {
            continue;
        }
        let (package, digest) = (&operation.binary.package, &operation.binary.sha256);
        let external = operation.implementation == "external";
        let blob: Vec<u8> = if external {
            operation
                .project_executable
                .as_ref()
                .ok_or("program of the project missing in the plan")?
                .read_verified(run, MAX_NATIVE_MODULE_BYTES)?
        } else {
            let path = catalog.join(package);
            let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.len() > MAX_NATIVE_MODULE_BYTES
            {
                return Err(format!(
                    "native module {package} is not a bounded regular file"
                ));
            }
            fs::read(&path).map_err(|error| error.to_string())?
        };
        if format!("{:x}", Sha256::digest(&blob)) != *digest {
            return Err(format!("native module {package} digest mismatch"));
        }
        if let Some(previous) = blobs.insert(digest.to_owned(), blob.clone())
            && previous != blob
        {
            return Err(format!("conflicting native module bytes for {package}"));
        }
        let (capability_id, version) = operation
            .capability
            .rsplit_once("/v")
            .ok_or("native module capability is malformed")?;
        let version = version
            .parse::<u16>()
            .map_err(|_| "native module capability version is malformed")?;
        if !operation.output_specs.is_empty()
            && thot_core::native_test::validate_output_specs(&operation.output_specs).is_err()
        {
            return Err("invalid frozen native output declarations".into());
        }
        let offered = OfferedOperation {
            test_id: node.id.clone(),
            operation: node.operation.clone(),
            module_id: package.clone(),
            version: operation.binary.build.clone(),
            manifest_sha256: digest.clone(),
            executable_sha256: digest.clone(),
            length: blob.len() as u64,
            capabilities: vec![
                PlatformCapability {
                    id: if external && !blob.starts_with(b"\x7fELF") {
                        "module.posix-shell"
                    } else {
                        "module.linux-x86_64-elf"
                    }
                    .into(),
                    version: 1,
                },
                PlatformCapability {
                    id: capability_id.into(),
                    version,
                },
            ],
            output_specs: operation.output_specs.clone(),
            interface: operation.interface,
            standalone_outputs: operation.standalone_outputs.clone(),
        };
        if by_test.insert(node.id.clone(), offered).is_some() {
            return Err(format!("duplicate native module test ID {}", node.id));
        }
    }
    if by_test.is_empty() {
        return Err("run plan has no native operations to offer".into());
    }
    Ok(NativeModuleBundle {
        offer: ModuleOffer {
            run_id: run_id.into(),
            unit_id: unit_id.into(),
            target: ALPINE_NATIVE_TARGET.into(),
            process_abi: thot_core::native_test::PROCESS_ABI,
            operations: by_test.values().cloned().collect(),
        },
        blobs,
        by_test,
    })
}

/// Publish one verified `acquired` file to this guest `session`.
///
/// The `delivery` binds the export to its logical ID. Publication honors both the
/// node `deadline` and the configured `transfer_timeout` in seconds.
pub(super) fn publish_acquired_delivery(
    session: &mut dyn Guest,
    acquired: &Value,
    delivery: &str,
    deadline: Instant,
    transfer_timeout: u64,
) -> StepResult<String> {
    let input = VerifiedInput {
        staged_path: PathBuf::from(
            acquired["path"]
                .as_str()
                .ok_or("host staging handle missing")?,
        ),
        delivery_id: delivery.into(),
        sha256: acquired["sha256"]
            .as_str()
            .ok_or("verified intake digest missing")?
            .into(),
        bytes: acquired["bytes"]
            .as_u64()
            .ok_or("verified intake size missing")?,
    };
    let published = session.publish_input(
        &input,
        deadline.min(Instant::now() + Duration::from_secs(transfer_timeout)),
    )?;
    if published.sha256 != input.sha256 || !published.path.is_absolute() {
        return Err("published delivery path or digest mismatch".into());
    }
    published
        .path
        .into_os_string()
        .into_string()
        .map_err(|_| "published path is not UTF-8".into())
}

pub(super) fn verify_retained_delivery(acquired: &Value, deadline: Instant) -> Result<File> {
    let path = acquired["path"].as_str().ok_or("staging handle missing")?;
    let bytes = acquired["bytes"].as_u64().ok_or("staged size missing")?;
    let hash = acquired["sha256"].as_str().ok_or("staged digest missing")?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() != bytes {
        return Err("retained delivery type or size mismatch".into());
    }
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut size = 0u64;
    loop {
        if Instant::now() >= deadline {
            return Err(
                "input transfer deadline exceeded while verifying retained delivery".into(),
            );
        }
        let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        size += count as u64;
        if size > bytes {
            break;
        }
        digest.update(&buffer[..count]);
    }
    if size != bytes || format!("{:x}", digest.finalize()) != hash {
        return Err("retained delivery digest mismatch".into());
    }
    Ok(file)
}

/// Write a location of the guest for a message.
pub(super) fn guest_path(path: &std::path::Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{}: the path is not UTF-8", path.display()))
}

#[allow(clippy::too_many_arguments)] // Transfer policy and identity are frozen at each caller.
pub(super) fn stage_delivery(
    session: &mut dyn Guest,
    acquired: &Value,
    delivery: &str,
    deadline: Instant,
    transfer_timeout_seconds: u64,
    is_directory: bool,
    max_bytes: u64,
    max_files: u64,
) -> StepResult<String> {
    let deadline = deadline.min(Instant::now() + Duration::from_secs(transfer_timeout_seconds));
    let mut file = verify_retained_delivery(acquired, deadline)?;
    file.rewind().map_err(|error| error.to_string())?;
    let bytes = acquired["bytes"].as_u64().ok_or("staged size missing")?;
    let hash = acquired["sha256"].as_str().ok_or("staged digest missing")?;
    let target = guest_path(
        &session
            .folders()
            .inputs()
            .join(crate::sandbox_repository::on_demand::encode_id(delivery)),
    )?;
    let destination = if is_directory {
        format!("{target}.tar")
    } else {
        target.clone()
    };
    thot_core::sandbox_transfer::stage_stream(
        session.channel(),
        file,
        &destination,
        bytes,
        hash,
        deadline,
    )?;
    if is_directory {
        let request = AgentRequest::ExtractDirectoryInput(ExtractDirectoryInputRequest {
            archive_path: destination,
            target_path: target.clone(),
            expected_sha256: hash.into(),
            max_bytes,
            max_files,
        });
        write_frame(session.channel(), &request)?;
        match read_frame::<_, AgentResponse>(session.channel())? {
            AgentResponse::DirectoryInputStaged { path, sha256 }
                if path == target && sha256 == hash => {}
            _ => return Err("guest did not acknowledge the verified directory input".into()),
        }
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    /// Ensure native negotiation deduplicates package bytes but binds each node identity.
    #[test]
    fn native_offer_groups_packages_and_keeps_operation_node_ids() {
        let directory =
            std::env::temp_dir().join(format!("thot-native-offer-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let bash = b"bash module";
        let disk = b"disk module";
        fs::write(directory.join("thot-test-bash"), bash).unwrap();
        fs::write(directory.join("thot-test-disk"), disk).unwrap();
        let digest = |bytes: &[u8]| format!("{:x}", Sha256::digest(bytes));
        let binary = |package: &str, bytes: &[u8]| json!({"package":package,"build":"0.2.1","sha256":digest(bytes)});
        let plan = crate::test_plan::plan(json!({
            "operations":{
                "bash/run":{"implementation":"native","capability":"module.native-args-context/v1","binary":binary("thot-test-bash",bash)},
                "ova/inspect_disks":{"implementation":"native","capability":"module.native-args-context/v1","binary":binary("thot-test-disk",disk)}
            },
            "nodes":[
                {"id":"script-one","operation":"bash/run"},
                {"id":"script-two","operation":"bash/run"},
                {"id":"inventory","operation":"ova/inspect_disks"}
            ]
        }));

        let bundle =
            native_module_offer(&plan, &directory, &directory, "run-1", "student-1").unwrap();

        assert_eq!(bundle.offer.operations.len(), 3);
        assert_eq!(bundle.blobs.len(), 2);
        assert_eq!(bundle.by_test["script-one"].executable_sha256, digest(bash));
        assert_eq!(bundle.by_test["script-two"].module_id, "thot-test-bash");
        assert_eq!(bundle.by_test["inventory"].module_id, "thot-test-disk");
        let _ = fs::remove_dir_all(directory);
    }
}
