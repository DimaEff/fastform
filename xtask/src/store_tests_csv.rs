//! `xtask store-tests-csv`: the machine-readable store test report.
//!
//! `mise run store-tests` is the single entry point for the store suite: it
//! runs nextest and then this reporter, which produces
//! `reports/store/tests_<target>.csv` (`design/47-store-generations.md`
//! §10.6/§10.7). Task 15 of `plan/58-m3-store.md` owns the CSV schema. Until a
//! store test run exists there is nothing to report, so the stub fails with an
//! explicit message instead of writing an empty file that a gate could
//! mistake for evidence.

use std::path::PathBuf;

/// Arguments of `store-tests-csv`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub root: PathBuf,
}

/// Reports that no store test run exists yet.
///
/// # Errors
///
/// Always, until Task 15 reads the nextest output and writes the CSV.
pub fn run(_args: &Args) -> anyhow::Result<()> {
    anyhow::bail!(
        "store-tests-csv: no store test run to report; \
         run `cargo nextest run --locked -p fastform-store` first"
    )
}
