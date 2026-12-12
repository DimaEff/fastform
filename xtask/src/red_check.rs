//! `xtask red-check`: prove that a test fails on the revision named by
//! `--parent`, and write machine-readable evidence for the manifest.
//!
//! The test runs in a detached `git worktree`, so the main checkout is never
//! mutated. The worktree is removed on every path, including rejection.

use std::collections::BTreeSet;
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
    /// A module inside `src/`: `cargo nextest run --lib`, scoped to the
    /// module path of the selected file (`None` is the crate root).
    Lib(Option<String>),
    /// A file under `src/bin/`: `cargo nextest run --bin <stem>`.
    Bin(String),
}

impl Selector {
    /// The nextest arguments after `cargo nextest run`.
    fn args(&self) -> Vec<String> {
        match self {
            Selector::Integration(name) => vec!["--test".to_owned(), name.clone()],
            Selector::Lib(_) => vec!["--lib".to_owned()],
            Selector::Bin(name) => vec!["--bin".to_owned(), name.clone()],
        }
    }

    /// The shape a matching `FAIL` line must have.
    ///
    /// A root library file needs the worktree to know which sibling modules
    /// exist: a failure under `a::` belongs to `src/a.rs`, not to `src/lib.rs`.
    ///
    /// # Errors
    ///
    /// Fails when a root file's `src` directory cannot be read.
    fn expectation(&self, package: &str, worktree: &Path, test: &str) -> Result<Expectation<'_>> {
        Ok(match self {
            Selector::Integration(name) | Selector::Bin(name) => Expectation::Target(name),
            Selector::Lib(module) => {
                let scope = match module {
                    Some(module) => UnitScope::Module(module.clone()),
                    None => UnitScope::Root(sibling_modules(worktree, test)?),
                };
                Expectation::Unit {
                    package: package.to_owned(),
                    scope,
                }
            }
        })
    }
}

/// What a nextest `FAIL` line must name to count for the selected file.
#[derive(Debug)]
enum Expectation<'a> {
    /// Integration or binary target: nextest names the target in the id.
    Target(&'a str),
    /// Library target: the id is `<package> <test path>`. Only tests inside
    /// the selected file's module count.
    Unit { package: String, scope: UnitScope },
}

/// Which library tests belong to the selected file.
#[derive(Debug)]
enum UnitScope {
    /// A non-root module: the test path must be `module` or under `module::`.
    Module(String),
    /// The crate root (`src/lib.rs`/`src/main.rs`): tests under a sibling
    /// `src` module come from another file and are not evidence for the root.
    Root(BTreeSet<String>),
}

impl Expectation<'_> {
    /// True when `id` is a failure of the selected file.
    fn matches(&self, id: &str) -> bool {
        match self {
            Expectation::Target(needle) => matches_target(id, needle),
            Expectation::Unit { package, scope } => {
                let Some((binary, test)) = id.split_once(' ') else {
                    return false;
                };
                if binary != package {
                    return false;
                }
                match scope {
                    UnitScope::Module(module) => {
                        test == module || test.starts_with(&format!("{module}::"))
                    }
                    UnitScope::Root(siblings) => {
                        let first = test.split("::").next().unwrap_or(test);
                        !siblings.contains(first)
                    }
                }
            }
        }
    }
}

/// Module names under the selected root file's `src` directory.
///
/// A sibling `src/<name>.rs` file or a `src/<name>/mod.rs` directory owns the
/// test path `name::...`; those tests are not evidence for `src/lib.rs`.
fn sibling_modules(worktree: &Path, test: &str) -> Result<BTreeSet<String>> {
    let file = worktree.join(test);
    let src = file
        .parent()
        .with_context(|| format!("`{test}` has no parent directory"))?;
    let entries =
        std::fs::read_dir(src).with_context(|| format!("failed to read {}", src.display()))?;
    let mut modules = BTreeSet::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("failed to read {}", src.display()))?;
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if path.is_dir() {
            if name != "lib" && name != "main" && path.join("mod.rs").is_file() {
                modules.insert(name);
            }
        } else if let Some(stem) = name.strip_suffix(".rs")
            && stem != "lib"
            && stem != "main"
        {
            modules.insert(stem.to_owned());
        }
    }
    Ok(modules)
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
    let expectation = match selector.expectation(&package, &worktree, test) {
        Ok(expectation) => expectation,
        Err(error) => {
            evidence.reason = error.to_string();
            return Ok(());
        }
    };
    let mut nextest_args = vec!["run".to_owned(), "-p".to_owned(), package.clone()];
    nextest_args.extend(selector.args());
    evidence.command = format!("cargo nextest {}", nextest_args.join(" "));

    let mut command = Command::new("cargo");
    command
        .current_dir(&worktree)
        .arg("nextest")
        .args(&nextest_args)
        // The outer run may be `mise run ci`, which uses `--profile ci`.
        // The fixture has no nextest config, so an inherited profile makes
        // the nested run fail with "profile `ci` not found" before any test
        // executes; the fixture always runs the default profile.
        .env_remove("NEXTEST_PROFILE")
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
    classify(evidence, output.status.success(), &combined, &expectation);
    Ok(())
}

/// Turns one nextest run into an acceptance or a rejection reason.
fn classify(evidence: &mut Evidence, success: bool, combined: &str, expectation: &Expectation<'_>) {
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
    } else if let Some(assertion) = failure_line(combined, expectation) {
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
        return Ok(Selector::Lib(module_for(test)));
    }
    bail!("`{test}` is neither under `tests/` nor `src/`")
}

/// The module path a `src` file contributes to unit-test names.
///
/// `src/lib.rs` and `src/main.rs` are the crate root (`None`); `src/foo.rs`
/// is `foo`; `src/foo/bar.rs` is `foo::bar`; `src/foo/mod.rs` is `foo`.
fn module_for(test: &str) -> Option<String> {
    let parts = Path::new(test)
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>();
    let src = parts.iter().position(|part| *part == "src")?;
    let (file, dirs) = parts[src + 1..].split_last()?;
    let stem = file.strip_suffix(".rs")?;
    if (stem == "lib" || stem == "main") && dirs.is_empty() {
        return None;
    }
    let mut module = dirs.to_vec();
    if stem != "mod" {
        module.push(stem);
    }
    (!module.is_empty()).then(|| module.join("::"))
}

/// Extracts the first nextest `FAIL` line that matches the selection.
fn failure_line(output: &str, expectation: &Expectation<'_>) -> Option<String> {
    output.lines().find_map(|line| {
        if !line.trim_start().starts_with("FAIL") {
            return None;
        }
        let (_, rest) = line.split_once("] ")?;
        let rest = strip_progress(rest.trim());
        expectation.matches(rest).then(|| rest.to_owned())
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
    use std::collections::BTreeSet;

    use super::{
        Expectation, Selector, UnitScope, failure_line, matches_target, module_for, selector_for,
        sibling_modules, strip_progress, test_path,
    };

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
            Selector::Lib(None)
        ));
        assert!(
            matches!(selector_for("crates/demo/src/foo.rs").unwrap(), Selector::Lib(Some(ref module)) if module == "foo")
        );
        assert!(
            matches!(selector_for("crates/demo/src/foo/bar.rs").unwrap(), Selector::Lib(Some(ref module)) if module == "foo::bar")
        );
        assert!(
            matches!(selector_for("crates/demo/src/foo/lib.rs").unwrap(), Selector::Lib(Some(ref module)) if module == "foo::lib")
        );
        assert!(
            matches!(selector_for("crates/demo/src/bin/tool.rs").unwrap(), Selector::Bin(ref name) if name == "tool")
        );
        assert!(selector_for("README.md").is_err());
    }

    #[test]
    fn module_paths_follow_the_file_location() {
        assert_eq!(module_for("crates/demo/src/lib.rs"), None);
        assert_eq!(module_for("crates/demo/src/main.rs"), None);
        assert_eq!(module_for("crates/demo/src/foo.rs").as_deref(), Some("foo"));
        assert_eq!(
            module_for("crates/demo/src/foo/bar.rs").as_deref(),
            Some("foo::bar")
        );
        assert_eq!(
            module_for("crates/demo/src/foo/mod.rs").as_deref(),
            Some("foo")
        );
        assert_eq!(
            module_for("crates/demo/src/foo/lib.rs").as_deref(),
            Some("foo::lib")
        );
        assert_eq!(
            module_for("crates/demo/src/foo/main.rs").as_deref(),
            Some("foo::main")
        );
    }

    #[test]
    fn sibling_modules_come_from_files_and_mod_directories() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("lib.rs"), "").unwrap();
        std::fs::write(src.join("main.rs"), "").unwrap();
        std::fs::write(src.join("a.rs"), "").unwrap();
        std::fs::write(src.join("sub/mod.rs"), "").unwrap();

        let modules = sibling_modules(dir.path(), "src/lib.rs").unwrap();
        assert_eq!(modules, BTreeSet::from(["a".to_owned(), "sub".to_owned()]));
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
            failure_line(output, &Expectation::Target("red")).as_deref(),
            Some("demo::red it_fails")
        );
        assert_eq!(failure_line(output, &Expectation::Target("other")), None);
    }

    #[test]
    fn target_matching_covers_binaries_and_integration_tests() {
        assert!(matches_target("demo::red it_fails", "red"));
        assert!(matches_target("demo::tool tool::tests::unit", "tool"));
        assert!(!matches_target("demo::red it_fails", "blue"));
    }

    #[test]
    fn unit_expectations_require_the_selected_module() {
        let module_a = Expectation::Unit {
            package: "demo".to_owned(),
            scope: UnitScope::Module("a".to_owned()),
        };
        assert!(module_a.matches("demo a::tests::a_fails"));
        assert!(!module_a.matches("demo b::tests::b_fails"));
        assert!(!module_a.matches("demo a_extra::tests::other"));
        assert!(!module_a.matches("other a::tests::a_fails"));

        let root_any = Expectation::Unit {
            package: "demo".to_owned(),
            scope: UnitScope::Root(BTreeSet::new()),
        };
        assert!(root_any.matches("demo tests::red"));
        assert!(root_any.matches("demo b::tests::b_fails"));
        assert!(!root_any.matches("other tests::red"));

        let root_with_sibling = Expectation::Unit {
            package: "demo".to_owned(),
            scope: UnitScope::Root(BTreeSet::from(["a".to_owned()])),
        };
        assert!(root_with_sibling.matches("demo tests::red"));
        assert!(!root_with_sibling.matches("demo a::tests::a_fails"));
        assert!(root_with_sibling.matches("demo inline::tests::other"));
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
