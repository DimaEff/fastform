#![forbid(unsafe_code)]

//! Developer tasks for the `FastForm` workspace.
//!
//! The binary is a thin wrapper: every subcommand lives here so integration
//! tests can call the same code the CLI calls.

pub mod agents;
pub mod checks;
pub mod codegen;
pub mod doctor;
mod git;
pub mod golden;
pub mod golden_cross;
pub mod hooks;
pub mod ios;
pub mod manifest;
pub mod mutants;
pub mod red_check;
pub mod release_check;
pub mod store_tests_csv;
pub mod tasks;
pub mod test_diff_guard;
pub mod verify;
