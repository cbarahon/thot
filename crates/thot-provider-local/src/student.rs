//! Folder, agent and connection of one student.
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::Write,
    os::{
        fd::OwnedFd,
        unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Stdio},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use thot_core::{
    guest_folders::{GuestFolders, remove_tree},
    on_demand::RelativePath,
    sandbox_contracts::{PlatformCapability, ProviderKind, provider::*},
    sandbox_protocol::*,
};

use crate::processes;

/// Folder of a run that contains those of the students.
const FOLDER: &str = "runtime/local";

/// Fields that only this platform saves for a student.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LocalResource {
    /// Folder of the student, relative to the run.
    folder: RelativePath,
    /// Group of processes.
    unit: String,
}

impl LocalResource {
    /// The only values that belong to this identity.
    fn of(uuid: &str) -> Result<Self, String> {
        let canonical = uuid::Uuid::parse_str(uuid).map_err(|error| error.to_string())?;
        if canonical.to_string() != uuid {
            return Err("the ID of the student's folder is not valid".into());
        }
        Ok(Self {
            folder: RelativePath::try_from(format!("{FOLDER}/{uuid}"))?,
            unit: processes::unit(uuid),
        })
    }
}

/// Check that a record only names what this platform creates for its ID.
pub fn verify_ownership(
    resource: &OwnedResource,
    previous: Option<&OwnedResource>,
) -> Result<(), String> {
    let expected = LocalResource::of(&resource.uuid)?;
    if resource.provider != Some(ProviderKind::Local)
        || resource.details::<LocalResource>()? != expected
        || previous.is_some_and(|previous| previous.details != resource.details)
    {
        return Err("the record of the student's folder is not valid".into());
    }
    Ok(())
}

/// A student whose tests can run.
struct LocalGuest {
    run: PathBuf,
    resource: OwnedResource,
    folders: GuestFolders,
    agent: Option<Child>,
    stream: File,
    capabilities: Vec<PlatformCapability>,
}

/// Create the folder of a student and start its agent.
pub fn create(
    config: &ProviderConfiguration,
    agent: &Path,
    request: &StudentEnvironment,
    ownership: &mut dyn Ownership,
) -> Result<Box<dyn Guest>, StepError> {
    let runtime = request
        .runtime
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let run = runtime.parent().ok_or("the run has no folder")?.to_owned();
    if runtime.file_name().is_none_or(|name| name != "runtime")
        || run
            .file_name()
            .is_none_or(|name| name != request.run_id.as_str())
    {
        return Err("the folder does not belong to this run".into());
    }
    check_space(&runtime, config.disk_gib)?;
    let uuid = uuid::Uuid::new_v4().to_string();
    let owned = LocalResource::of(&uuid)?;
    let folder = owned.folder.resolve(&run);
    let mut resource = OwnedResource {
        run_id: request.run_id.clone(),
        project_id: request.project_id.clone(),
        platform_id: request.platform_id.clone(),
        provider: Some(ProviderKind::Local),
        student_id: request.student_id.clone(),
        uuid,
        state: "intent".into(),
        details: OwnedResource::fields(&owned)?,
    };
    // Saved before anything exists, so that an interrupted run can always be cleaned.
    ownership.commit(&resource)?;
    let started = start(config, agent, request, &folder, &owned.unit);
    let (child, stream, token) = match started {
        Ok(started) => started,
        Err(error) => return Err(abandon(resource, &run, ownership, error)),
    };
    let mut guest = LocalGuest {
        run: run.clone(),
        resource: resource.clone(),
        folders: GuestFolders::below(&folder),
        agent: Some(child),
        stream,
        capabilities: Vec::new(),
    };
    let ready = (|| {
        for state in ["active", "authenticated"] {
            guest.resource.state = state.into();
            ownership.commit(&guest.resource)?;
            if state == "active" {
                let deadline =
                    Instant::now() + Duration::from_secs(config.guest_boot_timeout_seconds.into());
                guest.greet(request, token.clone(), deadline)?;
            }
        }
        Ok(())
    })();
    if let Err(error) = ready {
        resource.state = guest.resource.state.clone();
        drop(guest);
        return Err(abandon(resource, &run, ownership, error));
    }
    Ok(Box::new(guest))
}

/// Remove what was created for a student that could not start.
fn abandon(
    mut resource: OwnedResource,
    run: &Path,
    ownership: &mut dyn Ownership,
    error: StepError,
) -> StepError {
    match remove(&mut resource, run, ownership) {
        Ok(()) => error,
        // The old processes may still exist, so others must not replace them.
        Err(cleanup) => format!("{error}; the folder needs thot cleanup: {cleanup}").into(),
    }
}

/// Create the folder and start the agent, which is already connected.
///
/// # Returns
/// The agent, the connection and the secret that it expects.
fn start(
    config: &ProviderConfiguration,
    agent: &Path,
    request: &StudentEnvironment,
    folder: &Path,
    unit: &str,
) -> Result<(Child, File, String), StepError> {
    let io = |error: std::io::Error| StepError::from(error.to_string());
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .map_err(io)?;
    let secret = folder.join("secret");
    let token = format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&secret)
        .and_then(|mut file| file.write_all(token.as_bytes()))
        .map_err(io)?;
    let messages = File::create(folder.join("agent.log")).map_err(io)?;
    let (ours, theirs) = UnixStream::pair().map_err(io)?;
    let child = processes::command_in_group(unit, config)?
        .arg(agent)
        .arg("local")
        .arg(folder)
        .arg(&secret)
        .args([&request.run_id, &request.student_id])
        .current_dir(folder)
        .stdin(OwnedFd::from(theirs))
        .stdout(Stdio::null())
        .stderr(messages)
        .spawn()
        .map_err(|error| format!("cannot start the agent: {error}"))?;
    Ok((child, File::from(OwnedFd::from(ours)), token))
}

impl LocalGuest {
    /// Exchange the first message, and forget the secret.
    fn greet(
        &mut self,
        request: &StudentEnvironment,
        secret: String,
        deadline: Instant,
    ) -> Result<(), StepError> {
        let nonce = uuid::Uuid::new_v4().to_string();
        self.stream
            .set_deadline(deadline)
            .map_err(|error| error.to_string())?;
        let hello = AgentRequest::Handshake(HandshakeRequest {
            protocol_version: ALPINE_PROTOCOL_VERSION,
            run_id: request.run_id.clone(),
            student_unit_id: request.student_id.clone(),
            expected_peer_cid: "2".into(),
            nonce: nonce.clone(),
            secret,
            wait_for_network: false,
        });
        let answer = write_frame(&mut self.stream, &hello)
            .and_then(|()| read_frame::<_, AgentResponse>(&mut self.stream));
        let folder = self.folder();
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                let messages = fs::read_to_string(folder.join("agent.log")).unwrap_or_default();
                let mut error = StepError::from(error);
                error.message = format!(
                    "the agent did not start: {}; {}",
                    messages.trim(),
                    error.message
                );
                return Err(error);
            }
        };
        match answer {
            AgentResponse::Handshake(answer)
                if answer.protocol_version == ALPINE_PROTOCOL_VERSION
                    && answer.nonce == nonce
                    && answer.native_target.as_deref() == Some(ALPINE_NATIVE_TARGET) =>
            {
                self.capabilities = answer.capabilities;
            }
            _ => return Err("the agent is not compatible with this version of Thot".into()),
        }
        fs::remove_file(folder.join("secret")).map_err(|error| error.to_string().into())
    }

    fn folder(&self) -> PathBuf {
        self.run.join(FOLDER).join(&self.resource.uuid)
    }
}

impl Guest for LocalGuest {
    fn channel(&mut self) -> &mut dyn Channel {
        &mut self.stream
    }

    fn folders(&self) -> GuestFolders {
        self.folders.clone()
    }

    fn capabilities(&self) -> &[PlatformCapability] {
        &self.capabilities
    }

    fn negotiate_modules(
        &mut self,
        offer: ModuleOffer,
        blobs: &std::collections::BTreeMap<String, Vec<u8>>,
        deadline: Instant,
    ) -> Result<(), StepError> {
        if offer.run_id != self.resource.run_id || offer.unit_id != self.resource.student_id {
            return Err("the test programs are for another student".into());
        }
        thot_core::sandbox_transfer::negotiate_modules(
            &mut self.stream,
            offer,
            &self.folders,
            blobs,
            deadline,
        )
    }

    fn publish_input(
        &mut self,
        _input: &VerifiedInput,
        _deadline: Instant,
    ) -> Result<GuestInput, StepError> {
        Err("the local platform copies the submissions instead of sharing them".into())
    }

    fn detach_inputs(&mut self, _deadline: Instant) -> Result<(), String> {
        Ok(())
    }

    fn close(&mut self, ownership: &mut dyn Ownership) -> Result<(), String> {
        remove(&mut self.resource, &self.run, ownership)?;
        self.reap();
        Ok(())
    }
}

impl LocalGuest {
    fn reap(&mut self) {
        if let Some(mut agent) = self.agent.take() {
            let _ = agent.wait();
        }
    }
}

impl Drop for LocalGuest {
    /// Stop the tests. The folder is deleted later, from the record of the run.
    fn drop(&mut self) {
        if self.agent.is_some() && processes::stop(&processes::unit(&self.resource.uuid)).is_ok() {
            self.reap();
        }
    }
}

/// Stop the processes of a student and delete the folder. It can be repeated.
fn remove(
    resource: &mut OwnedResource,
    run: &Path,
    ownership: &mut dyn Ownership,
) -> Result<(), String> {
    let owned = LocalResource::of(&resource.uuid)?;
    if resource.state != "removed" {
        resource.state = "destroying".into();
        ownership.commit(resource)?;
        processes::stop(&owned.unit)?;
        let folder = owned.folder.resolve(run);
        check_owner(run, &folder)?;
        remove_tree(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        resource.state = "removed".into();
    }
    ownership.commit(resource)
}

/// Remove what an interrupted run left for a student.
pub fn reconcile(
    resource: &OwnedResource,
    run: &Path,
    ownership: &mut dyn Ownership,
) -> Result<(), String> {
    let run = run.canonicalize().map_err(|error| error.to_string())?;
    verify_ownership(resource, None)?;
    if run
        .file_name()
        .is_none_or(|name| name != resource.run_id.as_str())
    {
        return Err("the student's folder belongs to another run; nothing was deleted".into());
    }
    remove(&mut resource.clone(), &run, ownership)
}

/// Check that no part of the path below the run is a link or belongs to another account.
fn check_owner(run: &Path, folder: &Path) -> Result<(), String> {
    let mut current = run.to_path_buf();
    for part in folder
        .strip_prefix(run)
        .map_err(|error| error.to_string())?
        .components()
    {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if !metadata.is_dir() || metadata.uid() != unsafe { libc::geteuid() } => {
                return Err(format!(
                    "{} is not a folder of this account; nothing was deleted",
                    current.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

/// Check that the disk has the space that the configuration asks for each student.
fn check_space(folder: &Path, gib: u32) -> Result<(), String> {
    let path = std::ffi::CString::new(folder.as_os_str().as_encoded_bytes())
        .map_err(|error| error.to_string())?;
    let mut info = std::mem::MaybeUninit::uninit();
    // SAFETY: both pointers are valid during the call, which fills `info` when it returns 0.
    if unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let info = unsafe { info.assume_init() };
    if info.f_bavail.saturating_mul(info.f_frsize) < u64::from(gib) * 1024 * 1024 * 1024 {
        return Err(format!(
            "the disk of {} has less than {gib} GiB free, which resources.disk_gib asks for",
            folder.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
