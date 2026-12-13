//! `xtask store-tests-csv`: the machine-readable store test report.
//!
//! `mise run store-tests` is the single entry point for the store suite: it
//! runs nextest with `--message-format libtest-json-plus`, then this reporter
//! turns the event stream into `reports/store/tests_<target>.csv`
//! (`design/47-store-generations.md` §10.6/§10.7). One row per nextest suite
//! (`suite,command,test_count,passed,failed,sha`), sorted by suite so the file
//! is deterministic and reviewable.
//!
//! The reporter fails closed. An empty stream, a suite that started but never
//! finished, a suite from another package, or a malformed line is an error;
//! nothing is invented and no CSV is written. A run with failing tests writes
//! the CSV (it is evidence, including the failure counts) and then exits
//! non-zero, so the file can never turn a red run green.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::git;
use crate::manifest::is_commit_sha;

/// Where `mise run store-tests` writes the nextest event stream.
pub const DEFAULT_INPUT: &str = "target/store-nextest.jsonl";

/// The command `mise run store-tests` runs; recorded in every row.
pub const DEFAULT_COMMAND: &str = "cargo nextest run --locked -p fastform-store";

/// Package whose suites this report covers.
const PACKAGE: &str = "fastform-store";

/// Arguments of `store-tests-csv`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub root: PathBuf,
    /// nextest `libtest-json-plus` event stream, relative to the root.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_INPUT)]
    pub input: PathBuf,
    /// Target triple used in the file name; defaults to the host.
    #[arg(long, value_name = "TRIPLE")]
    pub target: Option<String>,
    /// Command that produced the event stream.
    #[arg(long, value_name = "COMMAND", default_value = DEFAULT_COMMAND)]
    pub command: String,
}

/// One nextest event record.
#[derive(Debug, Deserialize)]
struct Record {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    event: String,
    #[serde(default)]
    passed: usize,
    #[serde(default)]
    failed: usize,
    #[serde(default)]
    nextest: Option<Metadata>,
}

/// The nextest subobject that names the suite.
#[derive(Debug, Deserialize)]
struct Metadata {
    #[serde(rename = "crate")]
    package: String,
    test_binary: String,
    kind: String,
}

/// One CSV row.
#[derive(Debug)]
struct Row {
    suite: String,
    command: String,
    test_count: usize,
    passed: usize,
    failed: usize,
    sha: String,
}

/// Accumulated state of one suite.
#[derive(Debug, Default)]
struct Suite {
    passed: usize,
    failed: usize,
    finished: bool,
}

/// Parses the nextest event stream and writes the CSV.
///
/// # Errors
///
/// Fails when the stream is missing or malformed, when no suite ran, when a
/// suite did not finish, or when any test failed. A failed run still writes
/// the CSV before returning the error.
pub fn run(args: &Args) -> Result<()> {
    let input = if args.input.is_absolute() {
        args.input.clone()
    } else {
        args.root.join(&args.input)
    };
    let text = std::fs::read_to_string(&input).with_context(|| {
        format!(
            "store-tests-csv: cannot read {}; run `mise run store-tests` first",
            input.display()
        )
    })?;
    let sha = git::text(&args.root, &["rev-parse", "HEAD"]).context("store-tests-csv: no HEAD")?;
    ensure!(
        is_commit_sha(&sha),
        "store-tests-csv: `git rev-parse HEAD` returned `{sha}`, not a commit"
    );
    let target = match &args.target {
        Some(target) => target.clone(),
        None => host_target(&args.root)?,
    };

    let suites = parse_suites(&text)?;
    ensure!(
        !suites.is_empty(),
        "store-tests-csv: no suites in {}; run `mise run store-tests` first",
        input.display()
    );
    for (suite, state) in &suites {
        ensure!(
            state.finished,
            "store-tests-csv: suite `{suite}` started but never finished; the run was cut short"
        );
    }

    let rows = suites
        .into_iter()
        .map(|(suite, state)| Row {
            suite,
            command: args.command.clone(),
            test_count: state.passed + state.failed,
            passed: state.passed,
            failed: state.failed,
            sha: sha.clone(),
        })
        .collect::<Vec<_>>();
    let path = write_csv(&args.root, &target, &rows)?;
    println!(
        "store-tests-csv: wrote {} suites to {}",
        rows.len(),
        path.display()
    );

    let failed = rows.iter().map(|row| row.failed).sum::<usize>();
    if failed > 0 {
        bail!(
            "store-tests-csv: {failed} failed test(s); {} records them",
            path.display()
        );
    }
    Ok(())
}

/// Reads the event stream into one state per suite, sorted by name.
fn parse_suites(text: &str) -> Result<BTreeMap<String, Suite>> {
    let mut suites = BTreeMap::<String, Suite>::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let record: Record = serde_json::from_str(line)
            .with_context(|| format!("store-tests-csv: line {} is not JSON", index + 1))?;
        if record.kind != "suite" {
            continue;
        }
        let metadata = record.nextest.as_ref().with_context(|| {
            format!(
                "store-tests-csv: line {}: suite without metadata",
                index + 1
            )
        })?;
        ensure!(
            metadata.package == PACKAGE,
            "store-tests-csv: line {}: suite from `{}`, expected `{PACKAGE}`",
            index + 1,
            metadata.package
        );
        let name = suite_name(metadata);
        ensure!(
            !name.is_empty(),
            "store-tests-csv: line {}: suite without a name",
            index + 1
        );
        match record.event.as_str() {
            "started" => {
                ensure!(
                    !suites.contains_key(&name),
                    "store-tests-csv: suite `{name}` started twice"
                );
                suites.insert(name, Suite::default());
            }
            "ok" | "failed" => {
                let state = suites.get_mut(&name).with_context(|| {
                    format!("store-tests-csv: suite `{name}` finished before it started")
                })?;
                ensure!(
                    !state.finished,
                    "store-tests-csv: suite `{name}` finished twice"
                );
                state.passed = record.passed;
                state.failed = record.failed;
                state.finished = true;
            }
            other => bail!("store-tests-csv: suite `{name}` has unknown event `{other}`"),
        }
    }
    Ok(suites)
}

/// The suite name: the integration target, or `lib` for the library target.
fn suite_name(metadata: &Metadata) -> String {
    if metadata.kind == "lib" {
        "lib".to_owned()
    } else {
        metadata.test_binary.clone()
    }
}

/// Writes the CSV and returns its path.
fn write_csv(root: &Path, target: &str, rows: &[Row]) -> Result<PathBuf> {
    let directory = root.join("reports/store");
    std::fs::create_dir_all(&directory)
        .with_context(|| format!("failed to create {}", directory.display()))?;
    let path = directory.join(format!("tests_{target}.csv"));

    let mut text = String::from("suite,command,test_count,passed,failed,sha\n");
    for row in rows {
        text.push_str(&escape(&row.suite));
        text.push(',');
        text.push_str(&escape(&row.command));
        text.push(',');
        text.push_str(&row.test_count.to_string());
        text.push(',');
        text.push_str(&row.passed.to_string());
        text.push(',');
        text.push_str(&row.failed.to_string());
        text.push(',');
        text.push_str(&row.sha);
        text.push('\n');
    }
    std::fs::write(&path, text).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(path)
}

/// Quotes a CSV field when it contains a comma, quote, or line break.
fn escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

/// The host target triple, as reported by `rustc -vV`.
fn host_target(root: &Path) -> Result<String> {
    let output = Command::new("rustc")
        .arg("-vV")
        .current_dir(root)
        .output()
        .context("store-tests-csv: failed to run `rustc -vV`")?;
    ensure!(
        output.status.success(),
        "store-tests-csv: `rustc -vV` exited with {}",
        output.status
    );
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::to_owned)
        .context("store-tests-csv: `rustc -vV` did not report a host")
}
