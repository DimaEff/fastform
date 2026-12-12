#![forbid(unsafe_code)]

//! Developer tasks for the `FastForm` workspace.
//!
//! The binary is a thin wrapper: every subcommand lives here so integration
//! tests can call the same code the CLI calls.

pub mod doctor;
