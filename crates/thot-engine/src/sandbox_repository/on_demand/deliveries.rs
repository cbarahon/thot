//! Copies of the submissions, from their source until they are released.
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Availability {
    pub group: String,
    pub source: String,
    pub locator: String,
    pub attempt: u32,
    pub available: bool,
    pub sha256: Option<String>,
    /// Assigned provider ID and immutable provider metadata, when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// Provider creation timestamp, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// Provider modification timestamp, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<String>,
    /// Provider MIME type, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Provider-side checksum and algorithm, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_checksum: Option<String>,
    /// Whether the verified run-local staging copy was removed successfully.
    #[serde(default)]
    pub released: bool,
    /// Cleanup diagnostic retained with provenance when release fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_error: Option<String>,
    pub reason: Option<String>,
    /// Whether trying again could help when the delivery is not available.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retryable: bool,
}

/// One delivery that the engine asks for during its acquisition test.
#[derive(Debug, Clone)]
pub struct AcquireRequest<'a> {
    /// Student of the frozen roster.
    pub student: &'a str,
    /// Active `delivery/acquire` test.
    pub test: &'a str,
    /// Logical delivery named by that test.
    pub delivery: &'a str,
    /// Source named by the student's frozen assignment.
    pub source: &'a str,
    pub attempt: u32,
    /// Time that remains for the test.
    pub timeout_ms: u64,
    /// Signal that stops the download.
    pub cancel: Arc<AtomicBool>,
}

/// Next step for a request that agrees with the frozen plan.
pub(crate) enum Acquisition {
    /// The answer was already saved.
    Known(serde_json::Value),
    Download(Box<Download>),
}

/// Place that contains an assigned delivery.
enum Origin {
    Local {
        project: PathBuf,
        source_directory: String,
        directory: bool,
    },
    Drive {
        folder_url: String,
        file_id: String,
    },
}

/// Complete description of a download. It runs without access to the run's records.
pub(crate) struct Download {
    student: String,
    delivery: String,
    origin: Origin,
    path: PathBuf,
    limits: thot_core::DeliveryLimits,
    stop: thot_delivery::Stop,
    record: Availability,
}

/// Result of a download, ready to be saved.
pub(crate) struct Downloaded {
    pub(super) student: String,
    pub(super) delivery: String,
    pub(super) record: Option<Availability>,
    pub(super) answer: serde_json::Value,
}

/// Answer for the engine when a delivery could not be obtained.
fn unavailable(outcome: &str, reason: &str, retryable: bool) -> serde_json::Value {
    serde_json::json!({
        "available":false,"outcome":outcome,"reason":reason,"retryable":retryable
    })
}

impl Download {
    /// Copy the delivery into the run. Nothing else in the run changes.
    pub(crate) fn run(self) -> Result<Downloaded> {
        use thot_delivery::{confined::Outcome, drive};
        let mut record = self.record;
        let failure = match self.origin {
            Origin::Local {
                project,
                source_directory,
                directory,
            } => {
                let local =
                    thot_delivery::LocalFilesystemAgent::with_limits(&project, ".", &self.limits)
                        .map_err(|error| error.to_string())?;
                // Read before the copy: a change during the copy is then noticed by a retry.
                let place = thot_delivery::Submission {
                    source: &record.source,
                    source_directory: Some(&source_directory),
                    locator: &record.locator,
                    directory,
                };
                record.modified_at = local
                    .state(&record.group, &place, &self.stop)
                    .ok()
                    .flatten()
                    .and_then(|state| state.modified_at);
                let result = if directory {
                    local.acquire_directory_assignment(
                        &record.group,
                        &source_directory,
                        &record.locator,
                        &self.path,
                        &self.stop,
                    )
                } else {
                    local.acquire_assignment(
                        &record.group,
                        &source_directory,
                        &record.locator,
                        &self.path,
                        &self.stop,
                    )
                };
                match result {
                    Ok((bytes, digest)) => {
                        record.bytes = Some(bytes);
                        record.sha256 = Some(digest);
                        None
                    }
                    Err(error) => {
                        record.name = None;
                        let outcome = match error.outcome {
                            Outcome::Missing => "missing",
                            Outcome::InvalidInput => "invalid_input",
                            Outcome::Inaccessible => "inaccessible",
                            Outcome::PlatformError => "platform_error",
                            Outcome::TimedOut => "timed_out",
                            Outcome::Cancelled => "cancelled",
                        };
                        let retryable = error.retryable();
                        Some((outcome, error.reason, retryable))
                    }
                }
            }
            Origin::Drive {
                folder_url,
                file_id,
            } => {
                let folder = drive::parse_folder_url(&folder_url).map_err(|error| error.reason)?;
                let assigned = drive::AssignedDriveFile {
                    id: file_id.clone(),
                    name: record.name.clone(),
                };
                let mut auth = drive::HostAuth::load(false).map_err(|error| error.reason)?;
                record.provider_id = Some(file_id);
                match drive::download(
                    &folder,
                    &assigned,
                    &self.path,
                    &self.limits,
                    &self.stop,
                    &mut auth,
                ) {
                    Ok(receipt) => {
                        record.bytes = Some(receipt.bytes);
                        record.sha256 = Some(receipt.sha256);
                        record.provider_id = Some(receipt.info.provider_id);
                        record.name = Some(receipt.info.name);
                        record.revision = receipt.info.revision;
                        record.created_at = receipt.info.created_at;
                        record.modified_at = receipt.info.modified_at;
                        record.mime_type = Some(receipt.info.mime_type);
                        record.source_checksum = receipt.info.source_checksum;
                        None
                    }
                    Err(error) => {
                        let outcome = match error.kind {
                            drive::FailureKind::Missing => "missing",
                            drive::FailureKind::InvalidInput => "invalid_input",
                            drive::FailureKind::Authorization => "authorization",
                            drive::FailureKind::Operational | drive::FailureKind::Staging => {
                                "platform_error"
                            }
                            drive::FailureKind::TimedOut => "timed_out",
                            drive::FailureKind::Cancelled => "cancelled",
                        };
                        let retryable = error.retryable();
                        Some((outcome, error.reason, retryable))
                    }
                }
            }
        };
        let answer = match &failure {
            None => {
                record.available = true;
                serde_json::json!({
                    "available":true,"attempt":record.attempt,"bytes":record.bytes,
                    "sha256":record.sha256,"path":self.path
                })
            }
            Some((outcome, reason, retryable)) => {
                record.reason = Some(format!("{outcome}: {reason}"));
                record.retryable = *retryable;
                unavailable(outcome, reason, *retryable)
            }
        };
        let cancelled = failure.is_some_and(|(outcome, ..)| outcome == "cancelled");
        Ok(Downloaded {
            student: self.student,
            delivery: self.delivery,
            record: (!cancelled).then_some(record),
            answer,
        })
    }
}

impl RunWriter {
    /// Acquire or replay a delivery only for the active frozen workflow attempt.
    ///
    /// The local agent does the same three steps separately, because the download can be long.
    ///
    /// # Parameters
    /// - `request`: assigned delivery and limits of the download.
    pub fn acquire(&mut self, request: &AcquireRequest) -> Result<serde_json::Value> {
        match self.begin_acquisition(request)? {
            Acquisition::Known(answer) => Ok(answer),
            Acquisition::Download(download) => self.finish_acquisition(download.run()?),
        }
    }

    /// Compare a request with the frozen plan, and return its answer if it is already saved.
    ///
    /// # Parameters
    /// - `request`: assigned delivery and limits of the download.
    pub(crate) fn begin_acquisition(&mut self, request: &AcquireRequest) -> Result<Acquisition> {
        let AcquireRequest {
            student,
            test,
            delivery,
            source,
            attempt,
            timeout_ms,
            ref cancel,
        } = *request;
        let plan = self.load()?.plan.clone();
        let expedient = self.student(student)?;
        let node = plan.node(test).ok_or("unknown acquisition node")?;
        if self.status.state != State::Running
            || node.operation != ACQUIRE
            || node.delivery() != Some(delivery)
            || !expedient
                .nodes
                .get(test)
                .is_some_and(|node| node.eligible && node.attempt == attempt)
        {
            return Err("acquisition does not match the active frozen node".into());
        }
        let assignment = &expedient.assignment[delivery];
        if assignment["source"].as_str() != Some(source) {
            return Err("acquisition source identity mismatch".into());
        }
        let locator = assignment["locator"]
            .as_str()
            .ok_or("assignment locator missing")?;
        let group = plan.group.as_str();
        let source_config = plan
            .sources
            .get(source)
            .ok_or("frozen delivery source missing")?;
        let path = self
            .path
            .join("runtime/staging")
            .join(encode_id(student))
            .join(encode_id(delivery))
            .join(format!("attempt-{attempt}"));
        if timeout_ms == 0 || timeout_ms > node.settings.timeout_seconds.saturating_mul(1000) {
            return Err("acquisition deadline exceeds frozen node limit".into());
        }
        if let Some(record) = expedient
            .availability
            .get(delivery)
            .filter(|record| record.attempt == attempt)
        {
            if record.group != group || record.source != source || record.locator != locator {
                return Err("retained acquisition identity mismatch".into());
            }
            if record.available {
                let expected = thot_delivery::Receipt {
                    bytes: record
                        .bytes
                        .ok_or("retained acquisition byte count missing")?,
                    sha256: record
                        .sha256
                        .clone()
                        .ok_or("retained acquisition digest missing")?,
                };
                thot_delivery::verify_staged(&path, &expected)?;
                return Ok(Acquisition::Known(
                    serde_json::json!({"available":true,"attempt":attempt,"bytes":expected.bytes,"sha256":expected.sha256,"path":path}),
                ));
            }
            let (outcome, reason) = record
                .reason
                .as_deref()
                .unwrap_or("platform_error: acquisition failed")
                .split_once(": ")
                .unwrap_or(("platform_error", "acquisition failed"));
            return Ok(Acquisition::Known(unavailable(
                outcome,
                reason,
                record.retryable,
            )));
        }
        let limits = &plan.settings.delivery;
        let delivery_limits = thot_core::DeliveryLimits {
            max_bytes: limits.max_bytes,
            max_files: limits.max_files as usize,
        };
        let directory = plan
            .deliveries
            .get(delivery)
            .is_some_and(|role| role.kind == DeliveryKind::Directory);
        let origin = match source_config {
            Source::Local { .. } => Origin::Local {
                project: self.project()?,
                source_directory: assignment["source_directory"]
                    .as_str()
                    .ok_or("frozen local source directory missing")?
                    .into(),
                directory,
            },
            Source::Drive { .. } if directory => {
                return Err("directory deliveries currently require a local source".into());
            }
            Source::Drive { folder_url } => Origin::Drive {
                folder_url: folder_url.clone(),
                file_id: locator
                    .strip_prefix("gdrive:")
                    .ok_or("frozen Drive locator is invalid")?
                    .into(),
            },
        };
        Ok(Acquisition::Download(Box::new(Download {
            student: student.into(),
            delivery: delivery.into(),
            origin,
            path,
            limits: delivery_limits,
            stop: thot_delivery::Stop::after(
                std::time::Duration::from_millis(timeout_ms),
                cancel.clone(),
            ),
            record: Availability {
                group: group.into(),
                source: source.into(),
                locator: locator.into(),
                attempt,
                available: false,
                sha256: None,
                provider_id: None,
                name: assignment["name"].as_str().map(str::to_owned),
                revision: None,
                bytes: None,
                created_at: None,
                modified_at: None,
                mime_type: None,
                source_checksum: None,
                released: false,
                release_error: None,
                reason: None,
                retryable: false,
            },
        })))
    }

    /// Save the result of a download and return the answer for the engine.
    ///
    /// A cancelled download is not saved, because it says nothing about the delivery.
    ///
    /// # Parameters
    /// - `downloaded`: result of the thread that did the download.
    pub(crate) fn finish_acquisition(
        &mut self,
        downloaded: Downloaded,
    ) -> Result<serde_json::Value> {
        if let Some(mut record) = downloaded.record {
            // Results of two submissions are never mixed.
            let expedient = self.student(&downloaded.student)?;
            let same = expedient
                .availability
                .get(&downloaded.delivery)
                .is_none_or(|previous| {
                    !previous.available || !record.available || previous.sha256 == record.sha256
                });
            if !same {
                let copy = downloaded.answer["path"].as_str().map(PathBuf::from);
                if let Some(copy) = copy.filter(|copy| copy.starts_with(&self.path)) {
                    io(fs::remove_file(copy))?;
                }
                return Ok(unavailable(
                    "platform_error",
                    "the submission changed while its saved results were being completed; use thot run retry",
                    false,
                ));
            }
            // A failed download does not hide that the saved results used a copy.
            if let Some(previous) = expedient.availability.get(&downloaded.delivery)
                && previous.available
                && !record.available
            {
                record = Availability {
                    attempt: record.attempt,
                    released: true,
                    ..previous.clone()
                };
            }
            self.record_availability(&downloaded.student, &downloaded.delivery, record)?;
        }
        Ok(downloaded.answer)
    }

    /// Remove one verified staging copy after its frozen workflow release node.
    ///
    /// # Parameters
    /// - `student`: student identity whose frozen assignment is being released.
    /// - `test`: release node ID whose current attempt is being dispatched.
    /// - `delivery`: logical delivery ID from that assignment.
    /// - `attempt`: current release node attempt.
    /// - `acquisition_attempt`: acquisition attempt whose exact staging path is removed.
    pub fn release(
        &mut self,
        student: &str,
        test: &str,
        delivery: &str,
        attempt: u32,
        acquisition_attempt: u32,
    ) -> Result<Acknowledgment> {
        if self.status.state != State::Running || attempt == 0 || acquisition_attempt == 0 {
            return Err("release requires a running assessment and a positive attempt".into());
        }
        let plan = self.load()?.plan.clone();
        let release_node = plan
            .node(test)
            .filter(|node| node.operation == RELEASE && node.delivery() == Some(delivery))
            .ok_or("release does not match a frozen release node")?;
        let mut expedient = self.student(student)?;
        if !expedient
            .nodes
            .get(test)
            .is_some_and(|node| node.eligible && node.attempt == attempt)
        {
            return Err("release node is not the active frozen workflow attempt".into());
        }
        let record = expedient
            .availability
            .get(delivery)
            .cloned()
            .ok_or("delivery has no acquisition receipt")?;
        if expedient.student_id != student
            || record.attempt != acquisition_attempt
            || !record.available
        {
            return Err("release does not match an available frozen acquisition".into());
        }
        if record.released {
            return Ok(self.ack());
        }
        let path = self
            .path
            .join("runtime/staging")
            .join(encode_id(student))
            .join(encode_id(delivery))
            .join(format!("attempt-{acquisition_attempt}"));
        let receipt = thot_delivery::Receipt {
            bytes: record.bytes.ok_or("acquisition byte count missing")?,
            sha256: record.sha256.clone().ok_or("acquisition digest missing")?,
        };
        if record.release_error.as_deref() == Some("release_pending") && !path.exists() {
            let record = expedient.availability.get_mut(delivery).unwrap();
            record.released = true;
            record.release_error = None;
            self.save_expedient(expedient, Change::Progress)?;
            return Ok(self.ack());
        }
        if let Err(error) = thot_delivery::verify_staged(&path, &receipt) {
            expedient
                .availability
                .get_mut(delivery)
                .unwrap()
                .release_error = Some(error.to_string());
            self.save_expedient(expedient, Change::Progress)?;
            return Err(format!("staging copy failed release verification: {error}"));
        }
        expedient
            .availability
            .get_mut(delivery)
            .unwrap()
            .release_error = Some("release_pending".into());
        self.save_expedient(expedient.clone(), Change::Progress)?;
        if let Err(error) = fs::remove_file(&path) {
            expedient
                .availability
                .get_mut(delivery)
                .unwrap()
                .release_error = Some(error.to_string());
            self.save_expedient(expedient, Change::Progress)?;
            return Err(error.to_string());
        }
        sync(path.parent().ok_or("staging path has no parent")?)?;
        let record = expedient.availability.get_mut(delivery).unwrap();
        record.released = true;
        record.release_error = None;
        let _ = release_node;
        self.save_expedient(expedient, Change::Progress)?;
        Ok(self.ack())
    }

    pub fn record_availability(
        &mut self,
        student: &str,
        delivery: &str,
        record: Availability,
    ) -> Result<Acknowledgment> {
        if self.status.state != State::Running {
            return Err("availability requires a running assessment".into());
        }
        let mut expedient = self.student(student)?;
        if expedient.assignment.get(delivery).is_none() {
            return Err("availability does not match the frozen assignment".into());
        }
        let assignment = &expedient.assignment[delivery];
        if assignment["source"].as_str() != Some(&record.source)
            || assignment["locator"].as_str() != Some(&record.locator)
            || self.status.group.as_deref() != Some(&record.group)
            || record.attempt == 0
            || record.available != record.sha256.is_some()
        {
            return Err("availability provenance does not match the frozen assignment".into());
        }
        if let Some(digest) = &record.sha256 {
            thot_core::sandbox_contracts::validate_sha256(digest)
                .map_err(|error| error.to_string())?;
        }
        if let Some(previous) = expedient.availability.get(delivery)
            && (previous.attempt > record.attempt
                || previous.attempt == record.attempt && previous != &record)
        {
            return Err("availability attempt already committed".into());
        }
        expedient.availability.insert(delivery.into(), record);
        self.save_expedient(expedient, Change::Progress)?;
        Ok(self.ack())
    }
}
