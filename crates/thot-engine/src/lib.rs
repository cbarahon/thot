//! Purpose: Exports the engine's project, test, student, and delivery-run services.

pub mod assignments;
pub mod checks;
pub mod control;
pub mod csv_import;
pub mod delivery_executor;
pub mod delivery_run_service;
pub mod delivery_source;
pub mod evaluation;
pub mod execution;
pub mod maintenance;
pub mod maintenance_plan;
pub mod maintenance_vms;
pub mod planning;
pub mod project_archive;
pub mod project_config;
pub mod project_context;
pub mod report;
pub mod rubrics;
pub mod sandbox;
pub mod sandbox_reports;
pub mod sandbox_repository;
pub mod sandbox_requirements;
pub mod stats;
pub mod storage;
pub mod student_context;
mod student_csv;
pub use student_csv::{RosterImport, parse_roster_csv, parse_students_csv};
mod students;
pub mod test_binding;
pub mod test_execution;
pub mod test_executor;
pub mod test_result_store;
pub mod tests;
pub mod vm_activity;

pub use assignments::AssignmentService;
pub use delivery_run_service::{DeliveryRunService, RunRecord};
pub use storage::SqliteStudentRepository;
pub use students::{StudentService, StudentServiceError};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("error de almacenamiento: {0}")]
    Storage(#[from] sqlx::Error),
    #[error("error de inicialización de almacenamiento: {0}")]
    StorageInit(String),
}

pub mod grading;
