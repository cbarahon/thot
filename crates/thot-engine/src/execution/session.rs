//! The guest of one student: it is opened when a test needs it, replaced and closed.
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use thot_core::{
    guest_folders::GuestFolders,
    on_demand::frozen::Student,
    sandbox_contracts::provider::{Baseline, Channel, Guest, Ownership, StudentEnvironment},
    sandbox_protocol::OfferedOperation,
};

use super::{Result, Run, StepResult, transfer::native_module_offer};
use crate::control::AgentOwnership;

/// The guest of a student with what was copied to it.
pub(super) struct Session<'a> {
    run: &'a Run,
    student: &'a Student,
    baseline: Option<&'a Baseline>,
    ownership: AgentOwnership,
    guest: Option<Box<dyn Guest>>,
    /// Location in the guest of each delivery that was sent.
    transferred: BTreeMap<String, String>,
    /// Test programs in the guest, by test. Empty until the first test needs one.
    programs: BTreeMap<String, OfferedOperation>,
}

impl<'a> Session<'a> {
    pub(super) fn new(run: &'a Run, student: &'a Student, baseline: Option<&'a Baseline>) -> Self {
        Self {
            run,
            student,
            baseline,
            ownership: run.ownership(),
            guest: None,
            transferred: BTreeMap::new(),
            programs: BTreeMap::new(),
        }
    }

    /// Start the guest, unless it is already running.
    ///
    /// # Parameters
    /// - `deadline`: when to stop waiting for the guest.
    pub(super) fn open(&mut self, deadline: Instant) -> StepResult<()> {
        if self.guest.is_some() {
            return Ok(());
        }
        let mut configuration = self.run.configuration.clone();
        configuration.guest_boot_timeout_seconds = configuration
            .guest_boot_timeout_seconds
            .min(remaining(deadline)?);
        let guest = self.run.provider.create_student(
            &configuration,
            self.baseline.ok_or("platform baseline was not prepared")?,
            &StudentEnvironment {
                cancel: self.run.running.cancel.clone(),
                run_id: self.run.active.run_id.clone(),
                project_id: self.run.plan.project_id.clone(),
                platform_id: self.run.plan.platform_id.clone(),
                student_id: self.student.student_id.clone(),
                runtime: self.run.active.run.join("runtime"),
            },
            &mut self.ownership,
        )?;
        let guest = self.guest.insert(guest);
        let closer = guest
            .channel()
            .closer()
            .map_err(|error| error.to_string())?;
        *self.run.running.channel.lock().unwrap() = Some(closer);
        Ok(())
    }

    pub(super) fn guest(&mut self) -> Result<&mut dyn Guest> {
        match &mut self.guest {
            Some(guest) => Ok(guest.as_mut()),
            None => Err("the guest is not running".into()),
        }
    }

    pub(super) fn channel(&mut self) -> Result<&mut dyn Channel> {
        Ok(self.guest()?.channel())
    }

    pub(super) fn folders(&mut self) -> Result<GuestFolders> {
        Ok(self.guest()?.folders())
    }

    /// Remember where a delivery is in the guest.
    pub(super) fn sent(&mut self, delivery: &str, path: &str) {
        self.transferred.insert(delivery.into(), path.into());
    }

    /// Location in the guest of a delivery, if it was sent.
    pub(super) fn location(&self, delivery: &str) -> Option<&String> {
        self.transferred.get(delivery)
    }

    /// Return the program of a test. The first time, all those of the plan are copied.
    ///
    /// # Parameters
    /// - `test`: ID of the test.
    /// - `deadline`: when the copy has to end.
    pub(super) fn program(
        &mut self,
        test: &str,
        deadline: Instant,
    ) -> StepResult<OfferedOperation> {
        if self.programs.is_empty() {
            let bundle = native_module_offer(
                &self.run.plan,
                &self.run.catalog,
                &self.run.active.run,
                &self.run.active.run_id,
                &self.student.student_id,
            )?;
            self.guest()?
                .negotiate_modules(bundle.offer, &bundle.blobs, deadline)?;
            self.programs = bundle.by_test;
        }
        Ok(self
            .programs
            .get(test)
            .cloned()
            .ok_or("native operation was not frozen in module offer")?)
    }

    /// Remove the guest so that nothing uses the submissions any more.
    ///
    /// # Returns
    /// A warning when the guest did not answer before it was removed.
    pub(super) fn close_for_release(&mut self, deadline: Instant) -> Result<Option<String>> {
        let warning = match self.guest.take() {
            Some(mut guest) => {
                close_guest_for_release(guest.as_mut(), deadline, &mut self.ownership)?
            }
            None => None,
        };
        self.forget();
        Ok(warning)
    }

    /// Remove the guest, if there is one. The next test that needs it gets a new one.
    pub(super) fn close(&mut self) -> Result<()> {
        self.forget();
        match self.guest.take() {
            Some(mut guest) => guest.close(&mut self.ownership),
            None => Ok(()),
        }
    }

    /// Forget what was in the guest.
    fn forget(&mut self) {
        self.run.running.channel.lock().unwrap().take();
        self.transferred.clear();
        self.programs.clear();
    }
}

/// Close the owned `guest` before releasing its staged delivery.
///
/// A disconnected agent may prevent detach before `deadline`. Verified removal
/// through the `ownership` journal still makes the staged file safe to release.
pub(super) fn close_guest_for_release(
    guest: &mut dyn Guest,
    deadline: Instant,
    ownership: &mut dyn Ownership,
) -> Result<Option<String>> {
    let detach_error = guest.detach_inputs(deadline).err();
    if let Err(close_error) = guest.close(ownership) {
        return Err(match detach_error {
            Some(error) => format!(
                "guest input detach failed: {error}; verified guest removal failed: {close_error}"
            ),
            None => close_error,
        });
    }
    Ok(detach_error
        .map(|error| format!("guest input detach failed before verified guest removal: {error}")))
}

/// Seconds until `deadline`, at least one. An error means that it has passed.
fn remaining(deadline: Instant) -> Result<u32> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("node deadline exceeded".into());
    }
    Ok(whole_seconds(remaining))
}

fn whole_seconds(time: Duration) -> u32 {
    u32::try_from(time.as_millis().div_ceil(1000).max(1)).unwrap_or(u32::MAX)
}

/// Limit the next reads and writes with the guest.
pub(super) fn wait_until(channel: &mut dyn Channel, deadline: Instant) -> Result<()> {
    remaining(deadline)?;
    channel
        .set_deadline(deadline)
        .map_err(|error| error.to_string())
}
