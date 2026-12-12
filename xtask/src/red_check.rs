//! `xtask red-check`: prove that a test fails on the revision named by
//! `--parent`, and write machine-readable evidence for the manifest.
//!
//! The test runs in a detached `git worktree`, so the main checkout is never
//! mutated. The worktree is removed on every path, including rejection.

use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

use crate::git;
use crate::manifest::sha256_bytes;

/// Arguments of `xtask red-check`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Repository-relative path of the test file.
    #[arg(long)]
    test: String,
    /// Revision the test must fail on (usually the red-test commit).
    #[arg(long)]
    parent: String,
    /// Where to write the JSON evidence.
    #[arg(long)]
    out: PathBuf,
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    root: PathBuf,
}

/// Evidence consumed by `test-manifest record`.
#[derive(Debug, Serialize)]
struct Evidence {
    test: String,
    parent_rev: String,
    parent_sha: String,
    command: String,
    exit_code: i32,
    stderr_sha256: String,
    assertion: String,
    toolchain: String,
    accepted: bool,
    reason: String,
}

/// Which nextest target selector runs the test file.
#[derive(Debug)]
enum Selector {
    /// A file directly under `tests/`: `cargo nextest run --test <stem>`.
    Integration(String),
    /// A module inside `src/`: `cargo nextest run --lib`.
    Lib,
    /// A file under `src/bin/`: `cargo nextest run --bin <stem>`.
    Bin(String),
}

impl Selector {
    /// The nextest arguments after `cargo nextest run`.
    fn args(&self) -> Vec<String> {
        match self {
            Selector::Integration(name) => vec!["--test".to_owned(), name.clone()],
            Selector::Lib => vec!["--lib".to_owned()],
            Selector::Bin(name) => vec!["--bin".to_owned(), name.clone()],
        }
    }

    /// The token that identifies this target in nextest's `FAIL` line.
    ///
    /// Nextest names an integration or binary target after the target itself,
    /// but a library target is named after its package.
    fn needle<'a>(&'a self, package: &'a str) -> &'a str {
        match self {
            Selector::Integration(name) | Selector::Bin(name) => name,
            Selector::Lib => package,
        }
    }
}

/// Runs `red-check`, writes evidence, and fails unless the test went red.
///
/// # Errors
///
/// Returns an error when the test passes on the parent, does not run there,
/// or when the evidence cannot be written.
pub fn run(args: &Args) -> Result<()> {
    let evidence = evaluate(args)?;
    write_evidence(&args.out, &evidence)?;
    if evidence.accepted {
        println!(
            "red-check: accepted `{}` at {} (exit {})",
            evidence.test, evidence.parent_sha, evidence.exit_code
        );
        return Ok(());
    }
    bail!("red-check rejected: {}", evidence.reason);
}

/// Runs the test on the parent revision and classifies the outcome.
fn evaluate(args: &Args) -> Result<Evidence> {
    let test = test_path(&args.test)?;
    let mut evidence = Evidence {
        test: test.clone(),
        parent_rev: args.parent.clone(),
        parent_sha: String::new(),
        command: String::new(),
        exit_code: -1,
        stderr_sha256: sha256_bytes(b""),
        assertion: String::new(),
        toolchain: toolchain(&args.root),
        accepted: false,
        reason: String::new(),
    };

    let Ok(parent_sha) = resolve_commit(&args.root, &args.parent) else {
        evidence.reason = format!("cannot resolve parent revision `{}`", args.parent);
        return Ok(evidence);
    };
    evidence.parent_sha = parent_sha;

    if !args.root.join(&test).is_file() {
        evidence.reason = format!("test file `{test}` does not exist in the working tree");
        return Ok(evidence);
    }

    let selector = match selector_for(&test) {
        Ok(selector) => selector,
        Err(error) => {
            evidence.reason = error.to_string();
            return Ok(evidence);
        }
    };
    run_on_parent(&args.root, &test, &selector, &mut evidence)?;
    Ok(evidence)
}

/// Creates a detached worktree, runs nextest there, and classifies the run.
///
/// # Errors
///
/// Fails only when the temporary directory or git cannot be used; a rejected
/// run is recorded in `evidence`.
fn run_on_parent(
    root: &Path,
    test: &str,
    selector: &Selector,
    evidence: &mut Evidence,
) -> Result<()> {
    let temporary = tempfile::Builder::new()
        .prefix("fastform-red-check-")
        .tempdir()
        .context("failed to create a temporary directory")?;
    let worktree = temporary.path().join("worktree");
    let worktree_text = worktree.to_string_lossy().into_owned();
    let added = git::output(
        root,
        &[
            "worktree",
            "add",
            "--detach",
            &worktree_text,
            &evidence.parent_sha,
        ],
    )?;
    if !added.status.success() {
        evidence.reason = format!(
            "failed to create a worktree at {}: {}",
            evidence.parent_sha,
            String::from_utf8_lossy(&added.stderr).trim()
        );
        return Ok(());
    }
    // Declared after `temporary` so it drops first and unregisters the
    // worktree before the temporary directory disappears.
    let _removal = WorktreeRemoval {
        root,
        path: worktree.clone(),
    };

    if !worktree.join(test).is_file() {
        evidence.reason = format!(
            "test file `{test}` does not exist at parent {}",
            evidence.parent_sha
        );
        return Ok(());
    }

    let package = match crate::manifest::package_for(&worktree, test) {
        Ok(package) => package,
        Err(error) => {
            evidence.reason = error.to_string();
            return Ok(());
        }
    };
    let needle = selector.needle(&package).to_owned();
    let mut nextest_args = vec!["run".to_owned(), "-p".to_owned(), package];
    nextest_args.extend(selector.args());
    evidence.command = format!("cargo nextest {}", nextest_args.join(" "));

    let mut command = Command::new("cargo");
    command
        .current_dir(&worktree)
        .arg("nextest")
        .args(&nextest_args)
        .env("CARGO_TERM_COLOR", "never");
    let output = match command.output() {
        Ok(output) => output,
        Err(error) => {
            evidence.reason = format!("failed to run `cargo nextest`: {error}");
            return Ok(());
        }
    };

    evidence.exit_code = output.status.code().unwrap_or(-1);
    evidence.stderr_sha256 = sha256_bytes(&output.stderr);
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    classify(evidence, output.status.success(), &combined, &needle);
    Ok(())
}

/// Turns one nextest run into an acceptance or a rejection reason.
fn classify(evidence: &mut Evidence, success: bool, combined: &str, needle: &str) {
    if success {
        "the test passed on the parent".clone_into(&mut evidence.reason);
    } else if combined.contains("could not compile") {
        "the test did not run on the parent: the crate did not compile"
            .clone_into(&mut evidence.reason);
    } else if combined.contains("no test target named")
        || combined.contains("no library targets found")
        || combined.contains("no such command")
    {
        "the test target did not run on the parent: nextest or the target is missing"
            .clone_into(&mut evidence.reason);
    } else if let Some(assertion) = failure_line(combined, needle) {
        evidence.assertion = assertion;
        evidence.accepted = true;
        "the test failed on the parent".clone_into(&mut evidence.reason);
    } else {
        "the parent run failed without a matching test failure".clone_into(&mut evidence.reason);
    }
}

/// Removes the temporary worktree even when evaluation returns early.
struct WorktreeRemoval<'a> {
    root: &'a Path,
    path: PathBuf,
}

impl Drop for WorktreeRemoval<'_> {
    fn drop(&mut self) {
        let path = self.path.to_string_lossy();
        let _ = git::output(
            self.root,
            &["worktree", "remove", "--force", "--force", &path],
        );
        let _ = git::output(self.root, &["worktree", "prune"]);
    }
}

/// Resolves a revision to a full commit hash.
fn resolve_commit(root: &Path, revision: &str) -> Result<String> {
    let sha = git::text(
        root,
        &["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
    )?;
    ensure!(
        crate::manifest::is_commit_sha(&sha),
        "`{revision}` did not resolve to a commit"
    );
    Ok(sha)
}

/// Normalizes `--test` into a repository-relative path.
fn test_path(test: &str) -> Result<String> {
    let path = Path::new(test);
    if path.is_absolute() {
        bail!("`--test` must be relative to the repository root");
    }
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        bail!("`--test` must not contain `.` or `..`");
    }
    if path.extension().is_none_or(|extension| extension != "rs") {
        bail!("`--test` must point at a Rust file");
    }
    Ok(test.to_owned())
}

/// Chooses the nextest target that owns the test file.
fn selector_for(test: &str) -> Result<Selector> {
    let path = Path::new(test);
    let stem = path
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .with_context(|| format!("`{test}` has no file name"))?
        .to_owned();
    let parent = path.parent().and_then(Path::file_name);
    if parent.is_some_and(|parent| parent == "tests") {
        return Ok(Selector::Integration(stem));
    }
    if path
        .components()
        .any(|component| component.as_os_str() == "src")
    {
        if parent.is_some_and(|parent| parent == "bin") {
            return Ok(Selector::Bin(stem));
        }
        return Ok(Selector::Lib);
    }
    bail!("`{test}` is neither under `tests/` nor `src/`")
}

/// Extracts the first matching nextest `FAIL` line.
fn failure_line(output: &str, needle: &str) -> Option<String> {
    output.lines().find_map(|line| {
        if !line.trim_start().starts_with("FAIL") {
            return None;
        }
        let (_, rest) = line.split_once("] ")?;
        let rest = strip_progress(rest.trim());
        matches_target(rest, needle).then(|| rest.to_owned())
    })
}

/// Drops nextest's `(1/3)` progress marker from a test id.
fn strip_progress(rest: &str) -> &str {
    if let Some(inner) = rest.strip_prefix('(')
        && let Some((_, after)) = inner.split_once(") ")
    {
        return after.trim();
    }
    rest
}

/// True when a nextest test id belongs to the target named `needle`.
fn matches_target(id: &str, needle: &str) -> bool {
    id.starts_with(&format!("{needle} "))
        || id.contains(&format!("::{needle} "))
        || id.contains(&format!("::{needle}::"))
        || id.contains(&format!(" {needle}::"))
}

/// The rustc version, or `unknown` when rustc cannot be queried.
fn toolchain(root: &Path) -> String {
    Command::new("rustc")
        .arg("--version")
        .current_dir(root)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|version| !version.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Writes pretty JSON, creating the parent directory when needed.
fn write_evidence(path: &Path, evidence: &Evidence) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(evidence).context("failed to serialize evidence")?;
    std::fs::write(path, json).with_context(|| format!("failed to write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::{Selector, failure_line, matches_target, selector_for, strip_progress, test_path};

    #[test]
    fn integration_files_select_their_target() {
        let selector = selector_for("tests/red.rs").unwrap();
        assert!(matches!(selector, Selector::Integration(ref name) if name == "red"));
        assert_eq!(selector.args(), ["--test", "red"]);
    }

    #[test]
    fn unit_files_select_the_library_or_binary() {
        assert!(matches!(
            selector_for("crates/demo/src/lib.rs").unwrap(),
            Selector::Lib
        ));
        assert!(matches!(
            selector_for("crates/demo/src/foo.rs").unwrap(),
            Selector::Lib
        ));
        assert!(
            matches!(selector_for("crates/demo/src/bin/tool.rs").unwrap(), Selector::Bin(ref name) if name == "tool")
        );
        assert!(selector_for("README.md").is_err());
    }

    #[test]
    fn test_paths_stay_relative() {
        assert_eq!(test_path("tests/red.rs").unwrap(), "tests/red.rs");
        assert!(test_path("/tmp/red.rs").is_err());
        assert!(test_path("../red.rs").is_err());
        assert!(test_path("tests/red.txt").is_err());
    }

    #[test]
    fn failure_lines_are_recognised() {
        let output = "\
    Starting 1 test across 1 binary
        FAIL [   0.012s] (1/1) demo::red it_fails
     Summary [   0.016s] 1 test run: 0 passed, 1 failed, 0 skipped
";
        assert_eq!(
            failure_line(output, "red").as_deref(),
            Some("demo::red it_fails")
        );
        assert_eq!(failure_line(output, "other"), None);
    }

    #[test]
    fn target_matching_covers_units_modules_and_binaries() {
        assert!(matches_target("demo::red it_fails", "red"));
        assert!(matches_target("demo tests::unit", "demo"));
        assert!(matches_target("demo::lib foo::tests::unit", "foo"));
        assert!(matches_target("demo::tool tool::tests::unit", "tool"));
        assert!(!matches_target("demo::red it_fails", "blue"));
    }

    #[test]
    fn progress_markers_are_stripped() {
        assert_eq!(
            strip_progress("(3/9) demo::red it_fails"),
            "demo::red it_fails"
        );
        assert_eq!(strip_progress("demo::red it_fails"), "demo::red it_fails");
    }
}
