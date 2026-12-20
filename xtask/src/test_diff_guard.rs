//! `xtask test-diff-guard`: reviewed tests may not change silently.
//!
//! The guard compares the **HEAD tree** with the manifest at `--base`. A
//! dirty working tree must not influence the verdict: the commit is what will
//! be reviewed and merged. Deletions and modifications of entries present at
//! the base fail unless the head commit message contains `test-change`; new
//! test files are allowed once they are recorded in the head manifest.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::checks::Violation;
use crate::git;
use crate::ios::{swift_test_body, swift_test_body_has_assertion};
use crate::manifest::{self, MANIFEST_PATH, Manifest, is_commit_sha, sha256_bytes};

/// Base revision used by the L2 registry check.
pub const BASE_REVISION: &str = "main";

/// The commit the guard judges; working-tree changes are ignored.
const GUARDED_REVISION: &str = "HEAD";

/// Directory that holds the gate's own tests.
const TOOLING_DIR: &str = "xtask/tests";

/// Repository-relative path of the Swift test manifest.
const SWIFT_TEST_MANIFEST: &str = "apps/ios/test-manifest.toml";

/// Source markers that make a changed line a test edit.
///
/// A commit after the red commit may touch a unit test's file for the
/// implementation; only a changed line that carries one of these markers is a
/// test rewrite that needs `test-change`.
const TEST_LINE_MARKERS: [&str; 9] = [
    "#[test]",
    "#[cfg(test)]",
    "assert!",
    "assert_eq!",
    "assert_ne!",
    "proptest!",
    "prop_assume!",
    "#[should_panic]",
    "#[ignore]",
];

/// Arguments of `xtask test-diff-guard`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Revision whose manifest is the reviewed baseline.
    #[arg(long)]
    base: String,
    /// Repository root.
    #[arg(long, value_name = "PATH", default_value = ".")]
    root: PathBuf,
}

/// Runs the guard and prints its violations.
///
/// # Errors
///
/// Returns an error when the base manifest cannot be read or any violation is
/// found.
pub fn run(args: &Args) -> Result<()> {
    let violations = check(&args.root, &args.base);
    for violation in &violations {
        eprintln!(
            "{}: {} (line {})",
            violation.rule,
            violation.path.display(),
            violation.line
        );
    }
    if violations.is_empty() {
        for path in tooling_additions(&args.root, &args.base) {
            println!("test-diff-guard: added tooling test: {path}");
        }
        println!("test-diff-guard: ok (base {})", args.base);
        return Ok(());
    }
    bail!("{} test-diff-guard violation(s)", violations.len())
}

/// Registry adapter for the L2 check against `main`.
///
/// # Errors
///
/// Never fails; findings are violations, including an unavailable base.
pub fn run_main(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root, BASE_REVISION))
}

/// Compares the HEAD tree with the manifest at `base`.
///
/// A base revision that does not resolve is a violation: the gate must fail
/// closed instead of silently skipping the comparison. A resolvable base that
/// predates the manifest file is the bootstrap baseline: there is nothing to
/// compare against yet, so recording is not required for that comparison
/// (controller ruling 5 keeps M0's manifest empty).
#[must_use]
pub fn check(root: &Path, base: &str) -> Vec<Violation> {
    let base_sha = match git::text(
        root,
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
    ) {
        Ok(sha) if is_commit_sha(&sha) => sha,
        _ => {
            return vec![violation(
                "test-diff-guard",
                format!("base revision `{base}` is unavailable"),
            )];
        }
    };

    let (base_manifest, bootstrap) =
        match git::output(root, &["show", &format!("{base_sha}:{MANIFEST_PATH}")]) {
            Ok(output) if output.status.success() => {
                match toml::from_str::<Manifest>(&String::from_utf8_lossy(&output.stdout)) {
                    Ok(manifest) => (manifest, false),
                    Err(error) => {
                        return vec![violation(
                            "test-manifest-base",
                            format!("failed to parse {MANIFEST_PATH} at {base}: {error}"),
                        )];
                    }
                }
            }
            Ok(_) => (Manifest::empty(), true),
            Err(error) => {
                return vec![violation("test-diff-guard", error.to_string())];
            }
        };

    let current = match load_manifest_at(root, GUARDED_REVISION) {
        Ok(manifest) => manifest,
        Err(error) => {
            return vec![violation(
                "test-manifest-current",
                format!("failed to read the {GUARDED_REVISION} manifest: {error}"),
            )];
        }
    };
    let head_files = match tree_files(root, GUARDED_REVISION) {
        Ok(files) => files,
        Err(error) => {
            return vec![violation("test-diff-guard", error.to_string())];
        }
    };
    let discovered = match discover_at(root, &head_files) {
        Ok(discovered) => discovered,
        Err(error) => {
            return vec![violation("test-diff-guard", error.to_string())];
        }
    };
    let test_change = match git::text(root, &["log", "-1", "--format=%B"]) {
        Ok(message) => message.contains("test-change"),
        Err(error) => {
            return vec![violation("test-diff-guard", error.to_string())];
        }
    };

    let mut violations = changed_entries(root, &head_files, &base_manifest, &current, test_change);
    violations.extend(post_red_changes(root, &current));
    violations.extend(new_tests(
        root,
        &base_sha,
        &base_manifest,
        &current,
        &discovered,
        bootstrap,
    ));
    violations.extend(tooling_changes(root, &base_sha, test_change));
    violations.extend(swift_manifest_changes(root, &base_sha, test_change));
    violations
}

/// The subset of `apps/ios/test-manifest.toml` the Swift diff guard reads.
#[derive(Debug, Deserialize)]
struct SwiftManifest {
    #[serde(default, rename = "test")]
    tests: Vec<SwiftTestEntry>,
}

/// One declared Swift test entry.
#[derive(Debug, Deserialize)]
struct SwiftTestEntry {
    file: String,
    name: String,
    #[serde(default)]
    sha256: String,
}

/// Reads the Swift test manifest from a git revision; `None` when the file is
/// absent at that revision (the bootstrap baseline).
fn swift_manifest_at(root: &Path, revision: &str) -> Result<Option<SwiftManifest>> {
    let output = git::output(
        root,
        &["show", &format!("{revision}:{SWIFT_TEST_MANIFEST}")],
    )?;
    if !output.status.success() {
        return Ok(None);
    }
    let manifest = toml::from_str::<SwiftManifest>(&String::from_utf8_lossy(&output.stdout))
        .with_context(|| format!("failed to parse {SWIFT_TEST_MANIFEST} at {revision}"))?;
    Ok(Some(manifest))
}

/// Reads one Swift test file from the guarded revision.
fn swift_test_file_at(root: &Path, path: &str) -> Option<String> {
    git::bytes(root, &["show", &format!("{GUARDED_REVISION}:{path}")])
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Protects the pinned Swift test entries in `apps/ios/test-manifest.toml`
/// (`design/50 §10.6`).
///
/// A base commit without the Swift manifest is the bootstrap baseline and is
/// skipped. A modified or deleted base entry requires `test-change` in the
/// HEAD commit message; a new entry is allowed when its HEAD test body carries
/// an `XCTest` assertion.
fn swift_manifest_changes(root: &Path, base_sha: &str, test_change: bool) -> Vec<Violation> {
    let base = match swift_manifest_at(root, base_sha) {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return Vec::new(),
        Err(error) => {
            return vec![violation("ios-test-manifest-base", error.to_string())];
        }
    };
    let head = match swift_manifest_at(root, GUARDED_REVISION) {
        Ok(Some(manifest)) => manifest,
        Ok(None) => SwiftManifest { tests: Vec::new() },
        Err(error) => {
            return vec![violation("ios-test-manifest", error.to_string())];
        }
    };

    let base_keys: BTreeSet<(&str, &str)> = base
        .tests
        .iter()
        .map(|entry| (entry.file.as_str(), entry.name.as_str()))
        .collect();
    let mut violations = Vec::new();

    for reviewed in &base.tests {
        let Some(recorded) = head
            .tests
            .iter()
            .find(|entry| entry.file == reviewed.file && entry.name == reviewed.name)
        else {
            if !test_change {
                violations.push(violation(
                    "ios-test-deleted",
                    format!(
                        "{}: Swift test `{}` was removed from the manifest; use a `test-change` commit",
                        reviewed.file, reviewed.name
                    ),
                ));
            }
            continue;
        };
        let body_sha = swift_test_file_at(root, &reviewed.file).and_then(|source| {
            swift_test_body(&source, &reviewed.name)
                .map(|body| sha256_bytes(body.trim().as_bytes()))
        });
        let Some(actual) = body_sha else {
            if !test_change {
                violations.push(violation(
                    "ios-test-deleted",
                    format!(
                        "{}: Swift test `{}` is missing at HEAD; use a `test-change` commit",
                        reviewed.file, reviewed.name
                    ),
                ));
            }
            continue;
        };
        if (actual != reviewed.sha256 || recorded.sha256 != reviewed.sha256) && !test_change {
            violations.push(violation(
                "ios-test-modified",
                format!(
                    "{}: Swift test `{}` changed; use a `test-change` commit",
                    reviewed.file, reviewed.name
                ),
            ));
        }
    }

    for entry in &head.tests {
        if base_keys.contains(&(entry.file.as_str(), entry.name.as_str())) {
            continue;
        }
        let Some(source) = swift_test_file_at(root, &entry.file) else {
            violations.push(violation(
                "ios-test-weak",
                format!(
                    "{}: new Swift test `{}` is not present at HEAD",
                    entry.file, entry.name
                ),
            ));
            continue;
        };
        if swift_test_body(&source, &entry.name).is_none() {
            violations.push(violation(
                "ios-test-weak",
                format!(
                    "{}: new Swift test `{}` is not declared in the file",
                    entry.file, entry.name
                ),
            ));
            continue;
        }
        if !swift_test_body_has_assertion(&source, &entry.name).unwrap_or(false) {
            violations.push(violation(
                "ios-test-weak",
                format!(
                    "{}: new Swift test `{}` has no XCTest assertion",
                    entry.file, entry.name
                ),
            ));
        }
    }

    violations
}

/// The gate's own tests are outside the product manifest and outside the
/// `crates/` guard, so they get a tooling section of their own.
///
/// Any modified or deleted `xtask/tests/*.rs` file requires `test-change` in
/// the head commit message, exactly like a recorded product test. Additions
/// are allowed: a new negative seed strengthens the gate and is listed by the
/// command instead of being blocked.
fn tooling_changes(root: &Path, base_sha: &str, test_change: bool) -> Vec<Violation> {
    let diff = match tooling_diff(root, base_sha) {
        Ok(diff) => diff,
        Err(error) => return vec![violation("test-diff-guard", error.to_string())],
    };
    if test_change {
        return Vec::new();
    }
    diff.modified
        .into_iter()
        .map(|path| {
            violation(
                "tooling-test-modified",
                format!("{path}: the gate's test changed; use a `test-change` commit"),
            )
        })
        .chain(diff.deleted.into_iter().map(|path| {
            violation(
                "tooling-test-deleted",
                format!("{path}: the gate's test was deleted; use a `test-change` commit"),
            )
        }))
        .collect()
}

/// Adds tooling tests relative to `base` to the report.
///
/// # Errors
///
/// Never fails; an unavailable base or git error simply produces no listing.
#[must_use]
pub fn tooling_additions(root: &Path, base: &str) -> Vec<String> {
    let Ok(base_sha) = resolve_base(root, base) else {
        return Vec::new();
    };
    tooling_diff(root, &base_sha).map_or_default(|diff| diff.added)
}

/// Changes under `xtask/tests/*.rs` between `base_sha` and HEAD.
struct ToolingDiff {
    added: Vec<String>,
    modified: Vec<String>,
    deleted: Vec<String>,
}

/// Diffs the tooling tests; additions, modifications, and deletions are
/// separated so the caller can allow one and gate the others.
fn tooling_diff(root: &Path, base_sha: &str) -> Result<ToolingDiff> {
    let output = git::output(
        root,
        &[
            "diff",
            "--name-status",
            "--no-renames",
            "-z",
            base_sha,
            GUARDED_REVISION,
            "--",
            TOOLING_DIR,
        ],
    )?;
    if !output.status.success() {
        bail!(
            "cannot diff tooling tests against {base_sha}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    let fields: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|field| !field.is_empty())
        .map(str::to_owned)
        .collect();
    let mut diff = ToolingDiff {
        added: Vec::new(),
        modified: Vec::new(),
        deleted: Vec::new(),
    };
    for record in fields.chunks(2) {
        let [status, path] = record else {
            bail!("unparsable `git diff --name-status -z` record");
        };
        if !is_tooling_test(path) {
            continue;
        }
        match status.as_str() {
            "A" => diff.added.push(path.clone()),
            "D" => diff.deleted.push(path.clone()),
            _ => diff.modified.push(path.clone()),
        }
    }
    Ok(diff)
}

/// True for a `.rs` file directly under `xtask/tests`.
fn is_tooling_test(path: &str) -> bool {
    let path = Path::new(path);
    path.parent() == Some(Path::new(TOOLING_DIR))
        && path.extension().is_some_and(|extension| extension == "rs")
}

/// Resolves a revision to a commit SHA.
fn resolve_base(root: &Path, base: &str) -> Result<String> {
    let sha = git::text(
        root,
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
    )?;
    if is_commit_sha(&sha) {
        Ok(sha)
    } else {
        bail!("base revision `{base}` did not resolve to a commit");
    }
}

/// Rejects commits that touch a test after the test's red commit.
///
/// A test recorded in the manifest is immutable from its red commit onward
/// unless the offending commit says `test-change`. The red commit itself is
/// excluded by the `..HEAD` range, and commits before it cannot rewrite the
/// red state. This closes the gap left by [`changed_entries`], which only
/// sees tests present in the base manifest.
///
/// Unit tests share their file with the implementation, so a commit after the
/// red commit is judged by its hunks: only changed lines that carry test code
/// require `test-change`, while implementation-only edits pass.
fn post_red_changes(root: &Path, current: &Manifest) -> Vec<Violation> {
    let mut violations = Vec::new();
    for entry in &current.tests {
        if entry.red_commit.is_empty() {
            continue;
        }
        if !post_red_applies(entry) {
            continue;
        }
        match is_ancestor(root, &entry.red_commit) {
            Ok(true) => {}
            Ok(false) => {
                violations.push(violation(
                    "test-red-ancestor",
                    format!(
                        "{}: red_commit {} is not an ancestor of {GUARDED_REVISION}",
                        entry.path, entry.red_commit
                    ),
                ));
                continue;
            }
            Err(error) => {
                violations.push(violation("test-diff-guard", error.to_string()));
                continue;
            }
        }
        let range = format!("{}..{GUARDED_REVISION}", entry.red_commit);
        let output = match git::output(
            root,
            &["log", "-z", "--format=%H%n%B", &range, "--", &entry.path],
        ) {
            Ok(output) => output,
            Err(error) => {
                violations.push(violation("test-diff-guard", error.to_string()));
                continue;
            }
        };
        if !output.status.success() {
            violations.push(violation(
                "test-diff-guard",
                format!(
                    "{}: cannot list commits after red_commit {}: {}",
                    entry.path,
                    entry.red_commit,
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            ));
            continue;
        }
        for record in String::from_utf8_lossy(&output.stdout)
            .split('\0')
            .filter(|record| !record.trim().is_empty())
        {
            let Some((commit, message)) = record.split_once('\n') else {
                violations.push(violation(
                    "test-diff-guard",
                    format!("{}: unparsable git log record", entry.path),
                ));
                continue;
            };
            if !message.contains("test-change") {
                let commit = commit.trim();
                // An integration target is a test-only file: any change after
                // the red commit is a test change. Unit and bin files also hold
                // implementation, so only test-carrying hunks count.
                let rewritten = if entry.kind == manifest::Kind::Integration {
                    Ok(true)
                } else {
                    commit_changes_test_lines(root, commit, &entry.path)
                };
                match rewritten {
                    Ok(true) => violations.push(violation(
                        "test-modified-after-red",
                        format!(
                            "{}: commit {commit} rewrote the test after red_commit {} without `test-change`",
                            entry.path, entry.red_commit
                        ),
                    )),
                    Ok(false) => {}
                    Err(error) => violations.push(violation(
                        "test-diff-guard",
                        format!("{}: {error}", entry.path),
                    )),
                }
            }
        }
    }
    violations
}

/// True when post-red immutability can judge the entry.
///
/// Every protected kind is judged. Integration targets are test-only files:
/// any post-red commit touching them requires `test-change`. Unit files and
/// `src/bin` binaries also hold implementation, so there
/// [`commit_changes_test_lines`] decides whether a commit actually rewrote
/// test code; an implementation-only commit passes.
fn post_red_applies(entry: &manifest::Entry) -> bool {
    matches!(
        entry.kind,
        manifest::Kind::Integration | manifest::Kind::Unit
    ) || manifest::is_bin_path(&entry.path)
}

/// True when `commit` changes a line of `path` that carries test code.
///
/// `--unified=0` suppresses context lines, so every line starting with `+` or
/// `-` (except the `+++`/`---` file headers) is a real edit. An unreadable diff
/// is an error, never a silent pass.
fn commit_changes_test_lines(root: &Path, commit: &str, path: &str) -> Result<bool> {
    let output = git::output(
        root,
        &["show", "--format=", "--unified=0", commit, "--", path],
    )?;
    ensure!(
        output.status.success(),
        "cannot read the diff of {commit} for {path}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(is_changed_test_line))
}

/// True when a `--unified=0` diff line is a changed test line.
fn is_changed_test_line(line: &str) -> bool {
    let changed = (line.starts_with('+') || line.starts_with('-'))
        && !line.starts_with("+++")
        && !line.starts_with("---");
    changed && TEST_LINE_MARKERS.iter().any(|marker| line.contains(marker))
}

/// True when `commit` is an ancestor of the guarded revision.
fn is_ancestor(root: &Path, commit: &str) -> Result<bool> {
    let output = git::output(
        root,
        &["merge-base", "--is-ancestor", commit, GUARDED_REVISION],
    )?;
    Ok(output.status.success())
}

/// Reads a manifest blob from a revision.
fn load_manifest_at(root: &Path, revision: &str) -> Result<Manifest> {
    let bytes = git::bytes(root, &["show", &format!("{revision}:{MANIFEST_PATH}")])?;
    toml::from_str(&String::from_utf8_lossy(&bytes))
        .with_context(|| format!("failed to parse {MANIFEST_PATH} at {revision}"))
}

/// Tracked product and plugin files at a revision.
fn tree_files(root: &Path, revision: &str) -> Result<BTreeSet<String>> {
    let listing = git::text(
        root,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            revision,
            "--",
            "crates",
            "plugins",
        ],
    )?;
    Ok(listing.lines().map(str::to_owned).collect())
}

/// Product and plugin test files in the HEAD tree, mapped to their kind.
fn discover_at(root: &Path, files: &BTreeSet<String>) -> Result<BTreeMap<String, manifest::Kind>> {
    let mut discovered = BTreeMap::new();
    for path in files {
        if Path::new(path)
            .extension()
            .is_none_or(|extension| extension != "rs")
        {
            continue;
        }
        if manifest::is_harness_path(path) {
            continue;
        }
        let Some(kind) = manifest::kind_for_path(path) else {
            continue;
        };
        if kind == manifest::Kind::Unit {
            let bytes = git::bytes(root, &["show", &format!("{GUARDED_REVISION}:{path}")])?;
            if !manifest::has_test_markers(&String::from_utf8_lossy(&bytes)) {
                continue;
            }
        }
        discovered.insert(path.clone(), kind);
    }
    Ok(discovered)
}

/// SHA-256 of a file blob at the guarded revision.
fn sha256_at(root: &Path, path: &str) -> Result<String> {
    let bytes = git::bytes(root, &["show", &format!("{GUARDED_REVISION}:{path}")])?;
    Ok(sha256_bytes(&bytes))
}

/// Checks entries that existed at the base revision against the HEAD tree.
fn changed_entries(
    root: &Path,
    head_files: &BTreeSet<String>,
    base: &Manifest,
    current: &Manifest,
    test_change: bool,
) -> Vec<Violation> {
    let mut violations = Vec::new();
    for reviewed in &base.tests {
        let path = &reviewed.path;
        // Tooling entries are not product tests and are not under `crates/`;
        // `tooling_changes` and `policy_digest` protect them.
        if manifest::is_tooling_test_path(path) {
            continue;
        }
        let Some(recorded) = current.tests.iter().find(|entry| &entry.path == path) else {
            if !test_change {
                violations.push(violation(
                    "test-deleted",
                    format!("{path}: removed from the manifest"),
                ));
            }
            continue;
        };
        if !head_files.contains(path) {
            if !test_change {
                violations.push(violation(
                    "test-deleted",
                    format!("{path}: file was deleted"),
                ));
            }
            continue;
        }
        let actual = match sha256_at(root, path) {
            Ok(actual) => actual,
            Err(error) => {
                violations.push(violation("test-diff-guard", error.to_string()));
                continue;
            }
        };
        if (actual != reviewed.sha256 || recorded.sha256 != reviewed.sha256) && !test_change {
            violations.push(violation(
                "test-modified",
                format!("{path}: reviewed test changed; use a `test-change` commit"),
            ));
        }
    }
    violations
}

/// New test files must be recorded with their HEAD hash.
///
/// A file that already existed at the base revision is a legacy test if the
/// base manifest did not cover it: M0 does not invent red evidence for tests
/// written before the mechanism. Only a file genuinely added since a base
/// that has a manifest must be recorded.
fn new_tests(
    root: &Path,
    base_sha: &str,
    base: &Manifest,
    current: &Manifest,
    discovered: &BTreeMap<String, manifest::Kind>,
    bootstrap: bool,
) -> Vec<Violation> {
    let mut violations = Vec::new();
    let base_files = if bootstrap {
        BTreeSet::new()
    } else {
        match git::text(
            root,
            &[
                "ls-tree",
                "-r",
                "--name-only",
                base_sha,
                "--",
                "crates",
                "plugins",
            ],
        ) {
            Ok(text) => text.lines().map(str::to_owned).collect(),
            Err(error) => {
                violations.push(violation("test-diff-guard", error.to_string()));
                return violations;
            }
        }
    };

    for path in discovered.keys() {
        if base.tests.iter().any(|entry| &entry.path == path) {
            continue;
        }
        let Some(recorded) = current.tests.iter().find(|entry| &entry.path == path) else {
            if !bootstrap && !base_files.contains(path) {
                violations.push(violation(
                    "test-unrecorded",
                    format!("{path}: new test is missing from the current manifest"),
                ));
            }
            continue;
        };
        match sha256_at(root, path) {
            Ok(actual) if actual != recorded.sha256 => violations.push(violation(
                "test-manifest-drift",
                format!("{path}: manifest hash does not match the HEAD blob"),
            )),
            Ok(_) => {}
            Err(error) => violations.push(violation("test-diff-guard", error.to_string())),
        }
    }

    for recorded in &current.tests {
        if discovered.contains_key(&recorded.path) || manifest::is_tooling_test_path(&recorded.path)
        {
            continue;
        }
        if base.tests.iter().any(|entry| entry.path == recorded.path) {
            // Already reported as a deletion above.
            continue;
        }
        violations.push(violation(
            "test-stale",
            format!(
                "{}: manifest entry is not a current test file",
                recorded.path
            ),
        ));
    }

    violations
}

/// Violation with no source line.
fn violation(rule: &'static str, path: impl Into<PathBuf>) -> Violation {
    Violation {
        path: path.into(),
        line: 0,
        rule,
    }
}
