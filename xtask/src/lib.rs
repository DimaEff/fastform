#![forbid(unsafe_code)]

//! Developer tasks for the `FastForm` workspace.
//!
//! The binary is a thin wrapper: every subcommand lives here so integration
//! tests can call the same code the CLI calls.

pub mod checks;
pub mod doctor;
mod git;
pub mod golden;
pub mod manifest;
pub mod mutants;
pub mod red_check;
pub mod test_diff_guard;
pub mod verify;
