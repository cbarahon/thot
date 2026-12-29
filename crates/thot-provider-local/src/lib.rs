//! Platform `local`: the tests run directly on this computer, with the account of the professor.
//!
//! There is no sandbox. Each student has a private folder and an agent of its own, which runs in
//! a systemd group of processes with limits. See ADR 0019.
pub mod packages;
mod processes;
mod student;

use std::{
    collections::BTreeSet,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use thot_core::{
    sandbox_contracts::{ProviderKind, provider::*},
    sandbox_protocol::StepError,
};

/// Shown each time that a run uses this platform.
pub const WARNING: &str = "Warning: Tests run directly on this computer. Do not use this platform to run\nstudent programs unless Thot is inside a VM.";

pub struct LocalProvider;

impl SandboxProvider for LocalProvider {
    /// Check that the tests can run here. Nothing is installed or changed.
    fn preflight(&self, config: &ProviderConfiguration, _cache: &Path) -> Result<(), String> {
        config.validate()?;
        if config.kind != ProviderKind::Local {
            return Err("the local provider only serves the local platform".into());
        }
        if unsafe { libc::geteuid() } == 0 {
            return Err("the local platform must run as an ordinary user, not root".into());
        }
        processes::check()?;
        verify_agent(config)?;
        let wanted: BTreeSet<String> = config.packages.iter().cloned().collect();
        let missing = packages::missing_packages(&wanted)?;
        if !missing.is_empty() {
            return Err(packages::instructions(&missing));
        }
        Ok(())
    }

    /// There is no system to prepare: this only keeps the program of the agent.
    fn prepare(
        &self,
        config: &ProviderConfiguration,
        _cache: &Path,
        _context: &PreparationContext,
        _ownership: &mut dyn Ownership,
    ) -> Result<Baseline, String> {
        config.validate()?;
        verify_agent(config)?;
        Ok(Baseline::new(
            config.agent_sha256.clone(),
            Agent(config.agent.clone()),
        ))
    }

    fn verify_ownership(
        &self,
        resource: &OwnedResource,
        previous: Option<&OwnedResource>,
    ) -> Result<(), String> {
        student::verify_ownership(resource, previous)
    }

    /// Stop what an interrupted run left, and delete the folder of that student.
    fn reconcile(
        &self,
        _config: &ProviderConfiguration,
        resource: &OwnedResource,
        run: &Path,
        _cache: &Path,
        ownership: &mut dyn Ownership,
    ) -> Result<(), String> {
        student::reconcile(resource, run, ownership)
    }

    fn create_student(
        &self,
        config: &ProviderConfiguration,
        baseline: &Baseline,
        request: &StudentEnvironment,
        ownership: &mut dyn Ownership,
    ) -> Result<Box<dyn Guest>, StepError> {
        config.validate()?;
        let Agent(agent) = baseline.details()?;
        student::create(config, agent, request, ownership)
    }
}

/// Program of the agent, already verified.
struct Agent(PathBuf);

/// Check that the agent is the one in the plan.
fn verify_agent(config: &ProviderConfiguration) -> Result<(), String> {
    let digest = || {
        let mut file = File::open(&config.agent)?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                return Ok::<_, std::io::Error>(format!("{:x}", digest.finalize()));
            }
            digest.update(&buffer[..count]);
        }
    };
    if digest().map_err(|error| format!("{}: {error}", config.agent.display()))?
        != config.agent_sha256
    {
        return Err("the agent is not the one in the plan".into());
    }
    Ok(())
}
