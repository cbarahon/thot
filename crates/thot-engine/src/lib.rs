//! On-demand planning, execution, evidence, evaluation and supervision.
//! Author: Carlos; created 2026-10-22; last edited 2026-12-13.
pub mod attention;
pub mod control;
pub mod execution;
mod formula;
pub mod grading;
pub mod planning;
pub mod providers;
pub mod recovery;
pub mod retry;
pub mod rubrics;
pub mod sandbox_repository;
pub mod sandbox_requirements;
#[cfg(test)]
pub(crate) mod test_plan;
