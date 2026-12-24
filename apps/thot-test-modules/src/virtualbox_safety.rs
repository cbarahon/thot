//! Simulated ownership boundary for future VirtualBox lifecycle support.
//!
//! This model deliberately has no VirtualBox command runner and is not a
//! provider. It verifies that a future provider can only address UUIDs in its
//! workspace ownership record.

use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VmState {
    Imported,
    Running,
    Stopped,
    Destroyed,
}

#[derive(Default)]
pub struct Ownership {
    workspace_to_uuid: HashMap<String, String>,
    states: HashMap<String, VmState>,
}

impl Ownership {
    /// Record one imported identity after validating workspace and UUID shape.
    pub fn record_import(&mut self, workspace: &str, uuid: &str) -> Result<(), &'static str> {
        if workspace.is_empty() || workspace.contains('/') || workspace.contains('\0') {
            return Err("invalid workspace identity");
        }
        if !is_uuid(uuid) {
            return Err("invalid VM UUID");
        }
        if self.workspace_to_uuid.contains_key(workspace)
            || self.workspace_to_uuid.values().any(|owned| owned == uuid)
        {
            return Err("workspace or VM UUID is already owned");
        }
        self.workspace_to_uuid
            .insert(workspace.to_owned(), uuid.to_ascii_lowercase());
        self.states
            .insert(uuid.to_ascii_lowercase(), VmState::Imported);
        Ok(())
    }

    /// Resolve a workspace to its canonical UUID; names and caller-provided
    /// UUIDs are never accepted as substitutes for the ownership record.
    pub fn resolve(&self, workspace: &str) -> Result<&str, &'static str> {
        self.workspace_to_uuid
            .get(workspace)
            .map(String::as_str)
            .ok_or("workspace has no owned VM")
    }

    /// Simulate a lifecycle command, logging only after ownership is verified.
    pub fn transition(
        &mut self,
        workspace: &str,
        requested_uuid: &str,
        action: &str,
        command_log: &mut Vec<(String, String)>,
    ) -> Result<VmState, &'static str> {
        let owned_uuid = self.resolve(workspace)?.to_owned();
        if !is_uuid(requested_uuid) || !owned_uuid.eq_ignore_ascii_case(requested_uuid) {
            return Err("requested VM UUID does not match workspace ownership");
        }
        let state = self
            .states
            .get(&owned_uuid)
            .copied()
            .ok_or("missing VM state")?;
        let (command, next) = match (action, state) {
            ("start", VmState::Imported | VmState::Stopped) => ("startvm", VmState::Running),
            ("start", VmState::Running) => return Ok(state),
            ("stop", VmState::Running) => ("controlvm-acpipowerbutton", VmState::Stopped),
            ("stop", VmState::Stopped | VmState::Imported) => return Ok(VmState::Stopped),
            ("destroy", VmState::Imported | VmState::Stopped) => {
                ("unregistervm-delete", VmState::Destroyed)
            }
            ("destroy", VmState::Running) => {
                return Err("running VM must be stopped before destroy");
            }
            (_, VmState::Destroyed) => return Err("VM is already destroyed"),
            _ => return Err("unsupported lifecycle action"),
        };
        command_log.push((command.to_owned(), owned_uuid.clone()));
        self.states.insert(owned_uuid, next);
        Ok(next)
    }
}

fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && [8, 13, 18, 23].iter().all(|index| bytes[*index] == b'-')
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| [8, 13, 18, 23].contains(&index) || byte.is_ascii_hexdigit())
}

/// A mock command sink which rejects any VM UUID outside the simulated owner set.
#[derive(Default)]
pub struct MockManagement {
    owned_uuids: HashSet<String>,
    pub commands: Vec<(String, String)>,
}

impl MockManagement {
    pub fn own(&mut self, uuid: &str) -> Result<(), &'static str> {
        if !is_uuid(uuid) {
            return Err("invalid VM UUID");
        }
        self.owned_uuids.insert(uuid.to_ascii_lowercase());
        Ok(())
    }

    pub fn execute(&mut self, command: &str, uuid: &str) -> Result<(), &'static str> {
        if !self.owned_uuids.contains(&uuid.to_ascii_lowercase()) {
            return Err("mock refused command for unowned UUID");
        }
        self.commands
            .push((command.to_owned(), uuid.to_ascii_lowercase()));
        Ok(())
    }
}

/// Convert an eventual tool result to the process contract while retaining
/// diagnostics as a distinct value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NormalizedToolResult {
    pub process_exit_code: i32,
    pub diagnostic: String,
}

pub fn normalize_tool_result(
    success: bool,
    timed_out: bool,
    permission_denied: bool,
    diagnostic: &str,
) -> NormalizedToolResult {
    let process_exit_code = if timed_out {
        6
    } else if permission_denied {
        8
    } else if success {
        0
    } else {
        1
    };
    NormalizedToolResult {
        process_exit_code,
        diagnostic: diagnostic.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID_A: &str = "58a4a93f-50df-4de7-b15f-94a4fe3cdb81";
    const UUID_B: &str = "8bc512fe-1148-4ed1-b13e-188677736fd8";

    #[test]
    fn workspace_record_controls_simulated_lifecycle_and_collision_refusal() {
        let mut owner = Ownership::default();
        assert_eq!(owner.record_import("workspace-a", UUID_A), Ok(()));
        assert_eq!(
            owner.record_import("workspace-a", UUID_B),
            Err("workspace or VM UUID is already owned")
        );
        assert_eq!(
            owner.record_import("workspace-b", UUID_A),
            Err("workspace or VM UUID is already owned")
        );
        let mut calls = Vec::new();
        assert_eq!(
            owner.transition("workspace-a", UUID_A, "start", &mut calls),
            Ok(VmState::Running)
        );
        assert_eq!(
            owner.transition("workspace-a", UUID_A, "destroy", &mut calls),
            Err("running VM must be stopped before destroy")
        );
        assert_eq!(
            owner.transition("workspace-a", UUID_A, "stop", &mut calls),
            Ok(VmState::Stopped)
        );
        assert_eq!(
            owner.transition("workspace-a", UUID_A, "destroy", &mut calls),
            Ok(VmState::Destroyed)
        );
        assert!(calls.iter().all(|(_, uuid)| uuid == UUID_A));
    }

    #[test]
    fn rejects_unowned_uuid_before_any_management_command() {
        let mut owner = Ownership::default();
        owner.record_import("workspace-a", UUID_A).unwrap();
        let mut calls = Vec::new();
        assert!(
            owner
                .transition("workspace-a", UUID_B, "destroy", &mut calls)
                .is_err()
        );
        assert!(
            owner
                .transition("workspace-b", UUID_A, "start", &mut calls)
                .is_err()
        );
        assert!(calls.is_empty());

        let mut mock = MockManagement::default();
        mock.own(UUID_A).unwrap();
        assert!(mock.execute("destroy", UUID_B).is_err());
        assert!(mock.commands.is_empty());
        mock.execute("start", UUID_A).unwrap();
        assert_eq!(mock.commands, [("start".to_owned(), UUID_A.to_owned())]);
    }

    #[test]
    fn normalizes_tool_status_without_overwriting_diagnostic_text() {
        assert_eq!(
            normalize_tool_result(true, false, false, "ok"),
            NormalizedToolResult {
                process_exit_code: 0,
                diagnostic: "ok".into(),
            }
        );
        assert_eq!(
            normalize_tool_result(false, false, false, "VBoxManage: failed"),
            NormalizedToolResult {
                process_exit_code: 1,
                diagnostic: "VBoxManage: failed".into(),
            }
        );
        assert_eq!(
            normalize_tool_result(false, true, false, "deadline").process_exit_code,
            6
        );
        assert_eq!(
            normalize_tool_result(false, false, true, "permission").process_exit_code,
            8
        );
    }
}
