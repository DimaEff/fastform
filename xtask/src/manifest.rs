//! The test manifest: which product tests are protected, their hashes, and
//! the red commit that proves each one failed before the implementation.
//!
//! Only product crates (`crates/*`) are governed. `xtask/tests` implements the
//! gate itself, is exercised by `cargo test -p xtask`, and stays outside the
//! manifest: M0 bootstraps the mechanism with an empty manifest and later
//! tasks record their product tests as red evidence appears (plan/55 task 6,
//! controller ruling 5).
//!
//! Every `.rs` file directly under `crates/*/tests/` is a Cargo integration
//! target, so `discover` records it as a protected test. Shared helpers belong
//! in a subdirectory (for example `crates/demo/tests/common/mod.rs`), which
//! Cargo does not compile as its own target and the manifest does not protect.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::Command as ProcessCommand;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::checks::Violation;
use crate::git;

/// Repository-relative path of the manifest.
pub const MANIFEST_PATH: &str = ".config/test-manifest.toml";

/// Manifest schema version understood by this binary.
pub const VERSION: u32 = 1;

/// Package name of the tooling crate; its tests are not protected product tests.
const TOOLING_PACKAGE: &str = "xtask";

/// Package name of the shared conformance harness. Its `#[cfg(test)]` code is
/// test tooling, reviewed as such, not a product test that needs red evidence.
const HARNESS_PACKAGE: &str = "fastform-conformance";

/// Repository-relative directory of the conformance harness.
const HARNESS_PACKAGE_DIR: &str = "crates/fastform-conformance";

/// Accepted M0 head: the base for the M1 greenfield exemption.
///
/// A contract test may be exempt from red evidence only when it lives in a
/// crate that did not exist at this revision, or in an `api`/`math` file whose
/// base blob was absent or carried no test markers: no red test could have
/// existed there. At this revision the workspace exists and `api`/`math` are
/// present but empty. The earlier `4ac577a` predates the workspace, so every
/// crate would look new there.
pub const GREENFIELD_BASE: &str = "5281b19";

/// Reason prefix that marks a greenfield contract test.
const GREENFIELD_REASON_PREFIX: &str = "greenfield:";

/// Reason prefix that marks a gate or conformance test as tooling.
const TOOLING_REASON_PREFIX: &str = "tooling:";

/// Directories whose `.rs` files are tooling tests, not product behaviour.
const TOOLING_TEST_DIRS: [&str; 2] = ["xtask/tests", "crates/fastform-conformance/tests"];

/// Crates whose new tests may be exempt from red evidence in M1.
const GREENFIELD_CRATES: [&str; 2] = ["crates/fastform-api", "crates/fastform-math"];

/// Crates created by M1/M2/M3; only these may use the new-crate branch.
const NEW_CRATES: [&str; 5] = [
    "fastform-core",
    "fastform-compose",
    "fastform-ffi",
    "fastform-render",
    "fastform-store",
];

/// Plugin directories created by M2/M4; only these may use the plugin branch.
const NEW_PLUGINS: [&str; 2] = ["plugins/brush-pencil", "plugins/brush-eraser"];

/// One protected test.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Repository-relative path, with `/` separators.
    pub path: String,
    /// SHA-256 of the file contents, lowercase hexadecimal.
    pub sha256: String,
    /// Whether the test lives in `src` or in `tests`.
    pub kind: Kind,
    /// Invariant the test protects; M0 accepts the file stem.
    pub invariant: String,
    /// Commit on which the test was proven red; filled by `record`.
    #[serde(default)]
    pub red_commit: String,
    /// Whether red evidence is required or inapplicable.
    #[serde(default)]
    pub red_status: RedStatus,
    /// Why red evidence is inapplicable; `greenfield:`-prefixed and empty for
    /// [`RedStatus::Commit`].
    #[serde(default)]
    pub reason: String,
}

/// Whether a protected test carries red evidence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RedStatus {
    /// The test must have failed on its recorded parent commit.
    #[default]
    Commit,
    /// A greenfield contract test: the parent lacks the type it exercises, so
    /// red evidence is inapplicable.
    NotApplicable,
}

/// Where a protected test lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A test inside a crate's `src` directory.
    Unit,
    /// A file directly under a crate's `tests` directory.
    Integration,
}

/// The whole manifest file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Schema version; must be [`VERSION`].
    pub version: u32,
    /// Protected tests, sorted by path.
    #[serde(default, rename = "test", skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<Entry>,
}

impl Manifest {
    /// An empty manifest at the current version.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            version: VERSION,
            tests: Vec::new(),
        }
    }

    /// Reads `.config/test-manifest.toml` from `root`.
    ///
    /// # Errors
    ///
    /// Fails when the file is missing, unreadable, or is not valid TOML for
    /// this schema.
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join(MANIFEST_PATH);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))
    }

    /// Reads the manifest from the git index, i.e. what the next commit holds.
    ///
    /// Pre-commit checks must judge the staged manifest, not a newer working
    /// tree copy. A manifest that is not staged fails closed: the commit would
    /// not contain the entry the check is validating.
    ///
    /// # Errors
    ///
    /// Fails when the manifest is not staged or is not valid TOML for this
    /// schema.
    pub fn load_index(root: &Path) -> Result<Self> {
        let bytes = git::bytes(root, &["show", &format!(":{MANIFEST_PATH}")])
            .with_context(|| format!("{MANIFEST_PATH} is not staged; stage it first"))?;
        toml::from_str(&String::from_utf8_lossy(&bytes))
            .with_context(|| format!("failed to parse staged {MANIFEST_PATH}"))
    }

    /// Writes the manifest to `root`, creating `.config` when needed.
    ///
    /// # Errors
    ///
    /// Fails when the manifest cannot be serialized or written.
    pub fn save(&self, root: &Path) -> Result<()> {
        let mut text = toml::to_string_pretty(self).context("failed to serialize test manifest")?;
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let path = root.join(MANIFEST_PATH);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        std::fs::write(&path, text).with_context(|| format!("failed to write {}", path.display()))
    }
}

/// SHA-256 of a file's bytes, lowercase hexadecimal.
///
/// # Errors
///
/// Fails when the file cannot be read.
pub fn sha256_file(path: &Path) -> Result<String> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    Ok(sha256_bytes(&bytes))
}

/// SHA-256 of `bytes`, lowercase hexadecimal.
#[must_use]
pub fn sha256_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

/// True when `text` is exactly 40 lowercase hexadecimal characters.
#[must_use]
pub fn is_commit_sha(text: &str) -> bool {
    text.len() == 40
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// True when `text` is exactly 64 lowercase hexadecimal characters.
#[must_use]
pub fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Every product test file in the workspace, mapped to its kind.
///
/// Integration tests come from the test targets `cargo metadata` reports;
/// unit tests are `src` files that carry a test marker, because cargo metadata
/// names only the crate root, not every module holding `#[test]`.
///
/// # Errors
///
/// Fails when `cargo metadata` cannot run, exits non-zero, or prints output
/// this binary cannot parse.
pub fn discover(root: &Path) -> Result<BTreeMap<String, Kind>> {
    let metadata = cargo_metadata(root)?;
    let mut tests = BTreeMap::new();

    for package in metadata
        .packages
        .iter()
        .filter(|package| metadata.workspace_members.contains(&package.id))
        .filter(|package| package.name != TOOLING_PACKAGE && package.name != HARNESS_PACKAGE)
    {
        for target in &package.targets {
            if target.kind.iter().any(|kind| kind == "test")
                && let Some(path) =
                    relative_path(&metadata.workspace_root, Path::new(&target.src_path))
            {
                tests.insert(path, Kind::Integration);
            }
        }

        let Some(package_root) = Path::new(&package.manifest_path).parent() else {
            continue;
        };
        let src = package_root.join("src");
        if !src.is_dir() {
            continue;
        }
        for entry in WalkDir::new(&src) {
            let entry = entry.with_context(|| format!("failed to walk {}", src.display()))?;
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            if has_test_markers(&text)
                && let Some(relative) = relative_path(&metadata.workspace_root, path)
            {
                tests.insert(relative, Kind::Unit);
            }
        }
    }

    Ok(tests)
}

/// Package name that owns `test` in `root`'s workspace.
///
/// `red-check` scopes nextest to this package: `--test <stem>` alone is
/// ambiguous when two crates use the same file name, and `--lib` without a
/// package would run every crate's unit tests.
///
/// # Errors
///
/// Fails when `cargo metadata` cannot run or no workspace package contains the
/// path.
pub fn package_for(root: &Path, test: &str) -> Result<String> {
    let metadata = cargo_metadata(root)?;
    let absolute = Path::new(&metadata.workspace_root).join(test);
    for package in metadata
        .packages
        .iter()
        .filter(|package| metadata.workspace_members.contains(&package.id))
    {
        let Some(package_root) = Path::new(&package.manifest_path).parent() else {
            continue;
        };
        if absolute.starts_with(package_root) {
            return Ok(package.name.clone());
        }
    }
    bail!("no workspace package owns `{test}`")
}

/// Builds a manifest for the current tree, preserving existing red evidence.
///
/// A new entry gets an empty `red_commit`: `record` fills it from red-phase
/// evidence, and `check` refuses the entry until it is filled. Generation
/// never invents provenance from `HEAD`.
///
/// # Errors
///
/// Fails when the existing manifest is unreadable or malformed, when the
/// workspace cannot be enumerated, or when a test file cannot be hashed.
pub fn generate(root: &Path) -> Result<Manifest> {
    let existing = if root.join(MANIFEST_PATH).is_file() {
        Manifest::load(root)?
    } else {
        Manifest::empty()
    };
    ensure!(
        existing.version == VERSION,
        "unsupported manifest version {}; expected {VERSION}",
        existing.version
    );

    let mut tests = Vec::new();
    for (path, kind) in discover(root)? {
        let old = existing.tests.iter().find(|entry| entry.path == path);
        tests.push(Entry {
            sha256: sha256_file(&root.join(&path))?,
            invariant: old
                .filter(|entry| !entry.invariant.trim().is_empty())
                .map_or_else(|| invariant_for(&path), |entry| entry.invariant.clone()),
            red_commit: old.map_or_else(String::new, |entry| entry.red_commit.clone()),
            red_status: old.map_or(RedStatus::Commit, |entry| entry.red_status),
            reason: old.map_or_else(String::new, |entry| entry.reason.clone()),
            path,
            kind,
        });
    }
    // Tooling tests are not discovered by `cargo metadata`; preserve the
    // entries that were recorded by `mark-contract` instead of dropping them.
    for old in &existing.tests {
        if !is_tooling_test_path(&old.path) || !root.join(&old.path).is_file() {
            continue;
        }
        if tests.iter().any(|entry| entry.path == old.path) {
            continue;
        }
        tests.push(Entry {
            sha256: sha256_file(&root.join(&old.path))?,
            invariant: old.invariant.clone(),
            red_commit: old.red_commit.clone(),
            red_status: old.red_status,
            reason: old.reason.clone(),
            path: old.path.clone(),
            kind: kind_for_path(&old.path).unwrap_or(old.kind),
        });
    }
    tests.sort_by(|left, right| left.path.cmp(&right.path));

    Ok(Manifest {
        version: VERSION,
        tests,
    })
}

/// Checks the manifest, optionally restricting hash checks to the git index.
///
/// Without `staged`, every product test file must be recorded with its current
/// hash. With `staged`, only test files staged in the index are compared, so
/// the check can run in a pre-commit hook: every staged product test must be
/// recorded with the hash of its index blob. Without `staged`, every recorded
/// entry is verified against its file; unrecorded tests are left to the guard,
/// which knows which files are genuinely new (M0 starts with an empty
/// manifest, controller ruling 5).
#[must_use]
pub fn check(root: &Path, staged: bool) -> Vec<Violation> {
    let loaded = if staged {
        Manifest::load_index(root)
    } else {
        Manifest::load(root)
    };
    let manifest = match loaded {
        Ok(manifest) => manifest,
        Err(error) => return vec![violation("test-manifest", error.to_string())],
    };
    let mut violations = validate_entries(root, &manifest);

    let discovered = match discover(root) {
        Ok(discovered) => discovered,
        Err(error) => {
            violations.push(violation("test-manifest", error.to_string()));
            return violations;
        }
    };

    if staged {
        let staged_paths = match staged_test_files(root) {
            Ok(paths) => paths,
            Err(error) => {
                violations.push(violation("test-manifest", error.to_string()));
                return violations;
            }
        };
        for path in staged_paths {
            let kind = discovered
                .get(&path)
                .copied()
                .or_else(|| is_tooling_test_path(&path).then_some(Kind::Integration));
            let Some(kind) = kind else {
                continue;
            };
            let Some(entry) = manifest.tests.iter().find(|entry| entry.path == path) else {
                if !is_tooling_test_path(&path) {
                    violations.push(violation("test-unrecorded", path));
                }
                continue;
            };
            violations.extend(compare_kind(entry, kind));
            match sha256_index_file(root, &path) {
                Ok(actual) if actual != entry.sha256 => violations.push(violation(
                    "test-drift",
                    format!("{path}: staged hash differs from the manifest"),
                )),
                Ok(_) => {}
                Err(error) => violations.push(violation("test-manifest", error.to_string())),
            }
        }
    } else {
        for entry in &manifest.tests {
            let kind = discovered
                .get(&entry.path)
                .copied()
                .or_else(|| is_tooling_test_path(&entry.path).then_some(Kind::Integration));
            let Some(kind) = kind else {
                violations.push(violation(
                    "test-stale",
                    format!("{}: manifest entry is not a current test file", entry.path),
                ));
                continue;
            };
            if is_tooling_test_path(&entry.path) && !root.join(&entry.path).is_file() {
                violations.push(violation(
                    "test-stale",
                    format!("{}: manifest entry is not a current test file", entry.path),
                ));
                continue;
            }
            violations.extend(compare_kind(entry, kind));
            match sha256_file(&root.join(&entry.path)) {
                Ok(actual) if actual != entry.sha256 => violations.push(violation(
                    "test-drift",
                    format!("{}: file hash differs from the manifest", entry.path),
                )),
                Ok(_) => {}
                Err(error) => violations.push(violation("test-manifest", error.to_string())),
            }
        }
    }

    violations
}

/// Reports a manifest entry whose kind disagrees with the file's location.
fn compare_kind(entry: &Entry, kind: Kind) -> Option<Violation> {
    (entry.kind != kind).then(|| {
        violation(
            "test-entry",
            format!(
                "{}: manifest kind does not match the file's location",
                entry.path
            ),
        )
    })
}

/// Registry adapter for the L1 check: validate everything staged for commit.
///
/// # Errors
///
/// Never fails; findings are violations.
pub fn run_staged(root: &Path) -> Result<Vec<Violation>> {
    Ok(check(root, true))
}

/// Validates the manifest's own fields, independent of the working tree.
fn validate_entries(root: &Path, manifest: &Manifest) -> Vec<Violation> {
    let mut violations = Vec::new();
    if manifest.version != VERSION {
        violations.push(violation(
            "test-manifest",
            format!(
                "{}: unsupported version {}; expected {VERSION}",
                MANIFEST_PATH, manifest.version
            ),
        ));
    }

    let mut seen = BTreeSet::new();
    for entry in &manifest.tests {
        if !seen.insert(entry.path.clone()) {
            violations.push(violation(
                "test-entry",
                format!("{}: duplicate manifest entry", entry.path),
            ));
        }
        if let Some(reason) = relative_path_problem(&entry.path) {
            violations.push(violation("test-entry", format!("{}: {reason}", entry.path)));
            continue;
        }
        if kind_for_path(&entry.path) != Some(entry.kind) {
            violations.push(violation(
                "test-entry",
                format!("{}: kind does not match the file's location", entry.path),
            ));
        }
        if !is_sha256(&entry.sha256) {
            violations.push(violation(
                "test-entry",
                format!("{}: sha256 is not 64 lowercase hex characters", entry.path),
            ));
        }
        if entry.invariant.trim().is_empty() {
            violations.push(violation(
                "test-entry",
                format!("{}: invariant must not be empty", entry.path),
            ));
        }
        violations.extend(validate_red_evidence(root, entry));
    }

    violations
}

/// Validates the red evidence an entry carries, according to its status.
fn validate_red_evidence(root: &Path, entry: &Entry) -> Vec<Violation> {
    match entry.red_status {
        RedStatus::Commit => validate_red_commit(root, entry).into_iter().collect(),
        RedStatus::NotApplicable => {
            exemption_problem(root, &entry.path, &entry.reason, &entry.red_commit).map_or_else(
                Vec::new,
                |problem| {
                    vec![violation(
                        problem.rule,
                        format!("{}: {}", entry.path, problem.message),
                    )]
                },
            )
        }
    }
}

/// A rejected `not-applicable` entry and the rule it violates.
struct ExemptionProblem {
    rule: &'static str,
    message: String,
}

/// Checks a `not-applicable` entry: reason, path, base content, no evidence.
///
/// The exemption is deliberately narrow. A `greenfield:` reason is accepted
/// only for a genuinely greenfield file or crate (see [`greenfield_at_base`]).
/// A `tooling:` reason is accepted only under [`TOOLING_TEST_DIRS`]: the gate
/// and the conformance harness have no product parent to be red on. Both
/// variants require an empty `red_commit`.
fn exemption_problem(
    root: &Path,
    path: &str,
    reason: &str,
    red_commit: &str,
) -> Option<ExemptionProblem> {
    if reason.starts_with(TOOLING_REASON_PREFIX) {
        if !is_tooling_test_path(path) {
            return Some(ExemptionProblem {
                rule: "test-tooling-path",
                message: format!(
                    "`{TOOLING_REASON_PREFIX}` is only allowed under `{}`",
                    TOOLING_TEST_DIRS.join("/**` or `")
                ),
            });
        }
    } else if reason.starts_with(GREENFIELD_REASON_PREFIX) {
        let Some(crate_dir) = crate_dir(path) else {
            return Some(ExemptionProblem {
                rule: "test-not-applicable-path",
                message: "path must live under `crates/<crate>/`".to_owned(),
            });
        };
        match greenfield_at_base(root, &crate_dir, path) {
            Ok(true) => {}
            Ok(false) => {
                return Some(ExemptionProblem {
                    rule: "test-contract-not-greenfield",
                    message: format!(
                        "neither `{path}` nor its crate is greenfield at the M1 base {GREENFIELD_BASE}"
                    ),
                });
            }
            Err(error) => {
                return Some(ExemptionProblem {
                    rule: "test-contract-not-greenfield",
                    message: format!("cannot prove `{path}` is greenfield: {error}"),
                });
            }
        }
    } else {
        return Some(ExemptionProblem {
            rule: "test-not-applicable-reason",
            message: format!(
                "reason must start with `{GREENFIELD_REASON_PREFIX}` or `{TOOLING_REASON_PREFIX}`"
            ),
        });
    }
    if !red_commit.is_empty() {
        return Some(ExemptionProblem {
            rule: "test-not-applicable-red-commit",
            message: "red_commit must be empty for a not-applicable entry".to_owned(),
        });
    }
    None
}

/// `crates/<crate>` or `plugins/<name>` for a repository-relative path.
fn crate_dir(path: &str) -> Option<PathBuf> {
    let mut parts = path.split('/');
    match (parts.next(), parts.next()) {
        (Some(root @ ("crates" | "plugins")), Some(name)) if !name.is_empty() => {
            Some(Path::new(root).join(name))
        }
        _ => None,
    }
}

/// True when a crate absent at the base is explicitly allowed to be new.
fn is_new_crate(crate_dir: &Path) -> bool {
    if crate_dir.starts_with("plugins") {
        NEW_PLUGINS
            .iter()
            .any(|plugin| crate_dir == Path::new(plugin))
    } else {
        crate_dir
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|name| NEW_CRATES.contains(&name))
    }
}

/// True when `path` lies in one of the contract crates.
fn is_api_or_math_path(path: &str) -> bool {
    let path = Path::new(path);
    GREENFIELD_CRATES
        .iter()
        .any(|crate_dir| path.starts_with(crate_dir))
}

/// True when the crate, or the file inside it, is greenfield at the base.
///
/// A crate directory that is absent at [`GREENFIELD_BASE`] is new in M1/M2, so
/// it cannot contain a test that was red on the parent. For an existing crate
/// only `api`/`math` files qualify, and only when the base blob is absent or
/// has no `#[test]` / `#[cfg(test)]`. A crate absent at the base qualifies only
/// when it is one of [`NEW_CRATES`] (or [`NEW_PLUGINS`] under `plugins/`): an
/// arbitrary new crate is not greenfield. A base revision that does not
/// resolve is an error, not a greenfield pass: without it the exemption cannot
/// be proven and the entry must fail closed.
fn greenfield_at_base(root: &Path, crate_dir: &Path, path: &str) -> Result<bool> {
    ensure!(
        git::is_commit(root, GREENFIELD_BASE)?,
        "{GREENFIELD_BASE} is not a commit in this repository"
    );
    let crate_ref = format!("{GREENFIELD_BASE}:{}", crate_dir.display());
    let crate_at_base = git::output(root, &["cat-file", "-e", &crate_ref])?;
    if !crate_at_base.status.success() {
        return Ok(is_new_crate(crate_dir));
    }
    if !is_api_or_math_path(path) {
        return Ok(false);
    }
    let output = git::output(root, &["show", &format!("{GREENFIELD_BASE}:{path}")])?;
    if !output.status.success() {
        return Ok(true);
    }
    Ok(!has_test_markers(&String::from_utf8_lossy(&output.stdout)))
}

/// Validates that `red_commit` is present and resolves to a real commit.
fn validate_red_commit(root: &Path, entry: &Entry) -> Option<Violation> {
    if entry.red_commit.is_empty() {
        return Some(violation(
            "test-red-commit",
            format!(
                "{}: missing red_commit; run `test-manifest record`",
                entry.path
            ),
        ));
    }
    if !is_commit_sha(&entry.red_commit) {
        return Some(violation(
            "test-red-commit",
            format!(
                "{}: red_commit {} is not a 40-character commit hash",
                entry.path, entry.red_commit
            ),
        ));
    }
    match git::is_commit(root, &entry.red_commit) {
        Ok(true) => None,
        Ok(false) => Some(violation(
            "test-red-commit",
            format!(
                "{}: red_commit {} is not a commit in this repository",
                entry.path, entry.red_commit
            ),
        )),
        Err(error) => Some(violation("test-manifest", error.to_string())),
    }
}

/// Test files staged in the index, additions and modifications only.
fn staged_test_files(root: &Path) -> Result<Vec<String>> {
    let output = git::text(
        root,
        &[
            "diff",
            "--cached",
            "--name-only",
            "--diff-filter=ACMR",
            "-z",
        ],
    )?;
    Ok(output
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

/// SHA-256 of the index blob for `path`, i.e. what the next commit will hold.
fn sha256_index_file(root: &Path, path: &str) -> Result<String> {
    let output = git::output(root, &["show", &format!(":{path}")])?;
    ensure!(
        output.status.success(),
        "failed to read staged `{path}`: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(sha256_bytes(&output.stdout))
}

/// The parts of `cargo metadata --no-deps` this module needs.
#[derive(Debug, Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_members: Vec<String>,
    workspace_root: String,
}

/// One workspace package.
#[derive(Debug, Deserialize)]
struct Package {
    id: String,
    name: String,
    manifest_path: String,
    targets: Vec<Target>,
}

/// One build target of a package.
#[derive(Debug, Deserialize)]
struct Target {
    kind: Vec<String>,
    src_path: String,
}

/// Runs `cargo metadata --no-deps` and parses it.
fn cargo_metadata(root: &Path) -> Result<Metadata> {
    let output = ProcessCommand::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(root)
        .output()
        .with_context(|| format!("failed to run `cargo metadata` in {}", root.display()))?;
    ensure!(
        output.status.success(),
        "`cargo metadata` exited with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    serde_json::from_slice(&output.stdout).context("failed to parse `cargo metadata` output")
}

/// Repository-relative path with `/` separators.
fn relative_path(workspace_root: &str, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(workspace_root).ok()?;
    let parts = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str().map(str::to_owned),
            _ => None,
        })
        .collect::<Vec<_>>();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Whether a source file contains test code.
pub(crate) fn has_test_markers(text: &str) -> bool {
    text.contains("#[test]") || text.contains("#[cfg(test)]")
}

/// The M0 invariant name: the file stem.
fn invariant_for(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or(path)
        .to_owned()
}

/// Checks that a manifest path is relative, normal, and either a product-crate
/// `src`/`tests` file or a tooling test under [`TOOLING_TEST_DIRS`].
fn relative_path_problem(path: &str) -> Option<&'static str> {
    if path.is_empty() {
        return Some("path is empty");
    }
    let path = Path::new(path);
    if path.is_absolute() {
        return Some("path must be relative to the repository root");
    }
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Some("path must not contain `.` or `..`");
    }
    if is_tooling_test_path(path.to_str().unwrap_or_default()) {
        return None;
    }
    if path.starts_with("plugins") {
        let text = path.to_str().unwrap_or_default();
        if !NEW_PLUGINS.iter().any(|plugin| text.starts_with(plugin)) {
            return Some("only M2 greenfield plugins are protected");
        }
        if kind_for_path(text).is_none() {
            return Some("path must be a plugin `src` or `tests` file");
        }
        return None;
    }
    if !path.starts_with("crates") {
        return Some("only product crates under `crates/` are protected");
    }
    if kind_for_path(path.to_str().unwrap_or_default()).is_none() {
        return Some("path must be a crate `src` or `tests` file");
    }
    None
}

/// True when `path` is a conformance-harness file.
///
/// The harness is tooling for every gate that walks `crates/`, so discovery
/// and the diff guard must agree on the exclusion.
pub(crate) fn is_harness_path(path: &str) -> bool {
    Path::new(path).starts_with(HARNESS_PACKAGE_DIR)
}

/// True for a `.rs` integration test of the gate or the conformance harness.
///
/// These tests are tooling, not product behaviour: they have no product parent
/// to be red on, and their changes are protected by `test-diff-guard` and
/// `policy_digest`.
pub(crate) fn is_tooling_test_path(path: &str) -> bool {
    let path = Path::new(path);
    path.extension().is_some_and(|extension| extension == "rs")
        && path
            .parent()
            .and_then(Path::to_str)
            .is_some_and(|parent| TOOLING_TEST_DIRS.contains(&parent))
}

/// True when `path` is a binary target under `src/bin/`.
pub(crate) fn is_bin_path(path: &str) -> bool {
    let path = Path::new(path);
    path.components()
        .any(|component| component.as_os_str() == "src")
        && path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|parent| parent == "bin")
}

/// The kind implied by a path's location.
pub(crate) fn kind_for_path(path: &str) -> Option<Kind> {
    let path = Path::new(path);
    if path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|parent| parent == "tests")
    {
        return Some(Kind::Integration);
    }
    if path
        .components()
        .any(|component| component.as_os_str() == "src")
    {
        return Some(Kind::Unit);
    }
    None
}

/// Command-wide or file-specific violation with no source line.
fn violation(rule: &'static str, path: impl Into<PathBuf>) -> Violation {
    Violation {
        path: path.into(),
        line: 0,
        rule,
    }
}

/// Arguments of `xtask test-manifest`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Repository root.
    #[arg(long, global = true, value_name = "PATH", default_value = ".")]
    root: PathBuf,
    /// Operation to run.
    #[command(subcommand)]
    command: Command,
}

/// `test-manifest` subcommands.
#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Rebuild the manifest from the workspace, keeping recorded evidence.
    Generate,
    /// Fail on a stale hash, an unrecorded test, or missing red evidence.
    Check(CheckArgs),
    /// Record the red commit from a `red-check` evidence file.
    Record(RecordArgs),
    /// Mark a greenfield contract test as not requiring red evidence.
    MarkContract(MarkContractArgs),
}

/// Arguments of `test-manifest check`.
#[derive(Debug, clap::Args)]
struct CheckArgs {
    /// Compare only test files staged in the index.
    #[arg(long)]
    staged: bool,
}

/// Arguments of `test-manifest record`.
#[derive(Debug, clap::Args)]
struct RecordArgs {
    /// Repository-relative path of the test.
    #[arg(long)]
    test: String,
    /// JSON evidence written by `xtask red-check`.
    #[arg(long)]
    evidence: PathBuf,
}

/// Arguments of `test-manifest mark-contract`.
#[derive(Debug, clap::Args)]
struct MarkContractArgs {
    /// Repository-relative path of the contract test.
    #[arg(long)]
    test: String,
    /// Why red evidence is inapplicable; must start with `greenfield:`.
    #[arg(long)]
    reason: String,
}

/// Runs `test-manifest generate|check|record`.
///
/// # Errors
///
/// Returns an error on a manifest violation or when the evidence or workspace
/// cannot be read.
pub fn run(args: &Args) -> Result<()> {
    match &args.command {
        Command::Generate => {
            let manifest = generate(&args.root)?;
            manifest.save(&args.root)?;
            println!(
                "test-manifest: wrote {} entries to {MANIFEST_PATH}",
                manifest.tests.len()
            );
            Ok(())
        }
        Command::Check(check) => run_check(&args.root, check.staged),
        Command::Record(record) => record_red(&args.root, &record.test, &record.evidence),
        Command::MarkContract(mark) => mark_contract(&args.root, &mark.test, &mark.reason),
    }
}

/// Marks a test as exempt from red evidence.
///
/// The same rule that `check` enforces is applied up front, so a behavioural
/// test cannot be exempted even by hand. A tooling test that is not in the
/// manifest yet is recorded by this command; a product test must be generated
/// first.
fn mark_contract(root: &Path, test: &str, reason: &str) -> Result<()> {
    let mut manifest = Manifest::load(root)?;
    if let Some(entry) = manifest.tests.iter_mut().find(|entry| entry.path == test) {
        if let Some(problem) = exemption_problem(root, test, reason, &entry.red_commit) {
            bail!("{}: {test}: {}", problem.rule, problem.message);
        }
        entry.red_status = RedStatus::NotApplicable;
        reason.clone_into(&mut entry.reason);
    } else {
        // Tooling tests are not discovered by `cargo metadata`, so the first
        // `mark-contract` call records them. Product tests must be generated.
        ensure!(
            is_tooling_test_path(test),
            "no manifest entry for `{test}`; run `test-manifest generate` first"
        );
        if let Some(problem) = exemption_problem(root, test, reason, "") {
            bail!("{}: {test}: {}", problem.rule, problem.message);
        }
        let kind =
            kind_for_path(test).with_context(|| format!("`{test}` is not a crate `tests` file"))?;
        let path = root.join(test);
        ensure!(path.is_file(), "`{test}` does not exist");
        manifest.tests.push(Entry {
            path: test.to_owned(),
            sha256: sha256_file(&path)?,
            kind,
            invariant: invariant_for(test),
            red_commit: String::new(),
            red_status: RedStatus::NotApplicable,
            reason: reason.to_owned(),
        });
        manifest
            .tests
            .sort_by(|left, right| left.path.cmp(&right.path));
    }
    manifest.save(root)?;
    println!("test-manifest: marked {test} as not-applicable");
    Ok(())
}

/// Runs the check and prints its violations.
fn run_check(root: &Path, staged: bool) -> Result<()> {
    let violations = check(root, staged);
    for violation in &violations {
        eprintln!(
            "{}: {} (line {})",
            violation.rule,
            violation.path.display(),
            violation.line
        );
    }
    if violations.is_empty() {
        let scope = if staged { "staged" } else { "working tree" };
        println!("test-manifest: ok ({scope})");
        return Ok(());
    }
    bail!("{} test-manifest violation(s)", violations.len())
}

/// Fields `red-check` writes into its evidence file.
///
/// Unknown fields are rejected: the evidence schema is pinned to the tool that
/// writes it, so a hand-edited or future-version file fails closed.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    test: String,
    #[expect(
        dead_code,
        reason = "deserialized to pin the evidence schema; only parent_sha is recorded"
    )]
    parent_rev: String,
    parent_sha: String,
    command: String,
    exit_code: i32,
    stderr_sha256: String,
    assertion: String,
    toolchain: String,
    #[serde(default)]
    accepted: bool,
    #[expect(
        dead_code,
        reason = "deserialized to pin the evidence schema; the reason is not recorded"
    )]
    reason: String,
}

/// Validates red evidence and copies its parent commit into the entry.
///
/// The evidence must be bound to the manifest entry, not merely plausible: the
/// parent commit has to contain exactly the recorded test blob and be an
/// ancestor of `HEAD`, and the command and assertion must name the test.
fn record_red(root: &Path, test: &str, evidence_path: &Path) -> Result<()> {
    let raw = std::fs::read_to_string(evidence_path)
        .with_context(|| format!("failed to read {}", evidence_path.display()))?;
    let evidence: Evidence = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", evidence_path.display()))?;

    ensure!(
        evidence.accepted,
        "evidence was rejected by red-check; the test did not fail on the parent"
    );
    ensure!(
        evidence.test == test,
        "evidence is for `{}`, not `{test}`",
        evidence.test
    );
    ensure!(
        evidence.exit_code != 0,
        "evidence exit_code must be non-zero"
    );
    ensure!(
        !evidence.command.trim().is_empty(),
        "evidence command is empty"
    );
    ensure!(
        !evidence.assertion.trim().is_empty(),
        "evidence assertion is empty"
    );
    ensure!(
        !evidence.toolchain.trim().is_empty(),
        "evidence toolchain is empty"
    );
    ensure!(
        is_sha256(&evidence.stderr_sha256),
        "evidence stderr_sha256 is not a SHA-256"
    );
    ensure!(
        is_commit_sha(&evidence.parent_sha) && git::is_commit(root, &evidence.parent_sha)?,
        "evidence parent_sha is not a commit in this repository"
    );
    ensure!(
        is_ancestor(root, &evidence.parent_sha)?,
        "test-evidence-ancestor: parent {} is not an ancestor of HEAD",
        evidence.parent_sha
    );

    let mut manifest = Manifest::load(root)?;
    let entry = manifest
        .tests
        .iter_mut()
        .find(|entry| entry.path == test)
        .with_context(|| {
            format!("no manifest entry for `{test}`; run `test-manifest generate` first")
        })?;
    ensure!(
        entry.red_status == RedStatus::Commit,
        "test-not-applicable-record: `{test}` is marked not-applicable and cannot carry red evidence"
    );
    evidence_blob(root, &evidence.parent_sha, test, &entry.sha256)?;

    let stem = Path::new(test)
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .with_context(|| format!("`{test}` has no file stem"))?;
    ensure!(
        command_names_test(&evidence.command, test),
        "test-evidence-command: evidence command `{}` does not select `{test}`",
        evidence.command
    );
    let package = package_for(root, test)
        .with_context(|| format!("cannot identify the package that owns `{test}`"))?;
    ensure!(
        evidence.assertion.contains(&package) || evidence.assertion.contains(stem),
        "test-evidence-assertion: evidence assertion `{}` names neither `{package}` nor `{stem}`",
        evidence.assertion
    );

    entry.red_commit = evidence.parent_sha;
    manifest.save(root)?;
    println!("test-manifest: recorded red_commit for {test}");
    Ok(())
}

/// True when `command` selects `test` the way `red-check` does.
///
/// `red-check` emits `--test <stem>` for `tests/<stem>.rs`, `--bin <stem>` for
/// `src/bin/<stem>.rs`, and `--lib` for every other `src` file. Matching the
/// selector instead of the stem keeps a unit test whose stem never appears in
/// its command recordable, while a command naming another target is refused.
fn command_names_test(command: &str, test: &str) -> bool {
    let Some(stem) = Path::new(test)
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
    else {
        return false;
    };
    let tokens = command.split_whitespace().collect::<Vec<_>>();
    if is_bin_path(test) {
        has_argument(&tokens, "--bin", stem)
    } else if kind_for_path(test) == Some(Kind::Integration) {
        has_argument(&tokens, "--test", stem)
    } else {
        tokens.contains(&"--lib")
    }
}

/// True when `tokens` contains `flag` immediately followed by `value`.
fn has_argument(tokens: &[&str], flag: &str, value: &str) -> bool {
    tokens
        .windows(2)
        .any(|pair| pair[0] == flag && pair[1] == value)
}

/// True when `commit` is an ancestor of `HEAD`.
fn is_ancestor(root: &Path, commit: &str) -> Result<bool> {
    let output = git::output(root, &["merge-base", "--is-ancestor", commit, "HEAD"])?;
    Ok(output.status.success())
}

/// Requires `parent_sha` to contain `test` with exactly `expected`'s bytes.
fn evidence_blob(root: &Path, parent_sha: &str, test: &str, expected: &str) -> Result<()> {
    let output = git::output(root, &["show", &format!("{parent_sha}:{test}")])?;
    ensure!(
        output.status.success(),
        "test-evidence-blob: `{test}` does not exist at parent {parent_sha}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let actual = sha256_bytes(&output.stdout);
    ensure!(
        actual == expected,
        "test-evidence-blob: `{test}` at parent {parent_sha} hashes to {actual}, manifest records {expected}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        GREENFIELD_BASE, Kind, MANIFEST_PATH, Manifest, kind_for_path, relative_path_problem,
        sha256_bytes, sha256_file,
    };

    #[test]
    fn greenfield_base_is_the_accepted_m0_head() {
        // `4ac577a` predates the workspace, so every crate looked new there.
        assert_eq!(GREENFIELD_BASE, "5281b19");
    }

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn sha256_file_hashes_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x");
        std::fs::write(&path, "abc").unwrap();
        assert_eq!(sha256_file(&path).unwrap(), sha256_bytes(b"abc"));
    }

    #[test]
    fn manifest_round_trips_through_toml() {
        let text = r#"
version = 1

[[test]]
path = "crates/demo/tests/red.rs"
sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
kind = "integration"
invariant = "red"
red_commit = "0123456789abcdef0123456789abcdef01234567"
"#;
        let manifest: Manifest = toml::from_str(text).unwrap();
        assert_eq!(manifest.tests.len(), 1);
        assert_eq!(manifest.tests[0].kind, Kind::Integration);
        assert_eq!(manifest.tests[0].invariant, "red");

        let dir = tempfile::tempdir().unwrap();
        manifest.save(dir.path()).unwrap();
        let loaded = Manifest::load(dir.path()).unwrap();
        assert_eq!(loaded.tests.len(), 1);
        assert_eq!(loaded.tests[0].path, "crates/demo/tests/red.rs");
        assert!(dir.path().join(MANIFEST_PATH).is_file());
    }

    #[test]
    fn unknown_fields_are_rejected() {
        assert!(toml::from_str::<Manifest>("version = 1\nbogus = true\n").is_err());
        let entry = r#"
version = 1
[[test]]
path = "crates/demo/tests/red.rs"
sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
kind = "integration"
invariant = "red"
bogus = "x"
"#;
        assert!(toml::from_str::<Manifest>(entry).is_err());
    }

    #[test]
    fn kind_follows_the_location() {
        assert_eq!(
            kind_for_path("crates/demo/tests/red.rs"),
            Some(Kind::Integration)
        );
        assert_eq!(kind_for_path("crates/demo/src/lib.rs"), Some(Kind::Unit));
        assert_eq!(
            kind_for_path("crates/demo/src/deep/tests.rs"),
            Some(Kind::Unit)
        );
        assert_eq!(kind_for_path("scripts/red.rs"), None);
    }

    #[test]
    fn manifest_paths_fail_closed() {
        assert!(relative_path_problem("crates/demo/tests/red.rs").is_none());
        assert!(relative_path_problem("xtask/tests/red.rs").is_none());
        assert!(relative_path_problem("crates/fastform-conformance/tests/red.rs").is_none());
        assert!(relative_path_problem("plugins/brush-pencil/tests/red.rs").is_none());
        assert!(relative_path_problem("plugins/brush-pencil/src/lib.rs").is_none());
        for bad in [
            "",
            "/abs/tests/red.rs",
            "../crates/demo/tests/red.rs",
            "crates/../demo/tests/red.rs",
            "xtask/src/red.rs",
            "crates/demo/red.rs",
            "plugins/evil/tests/red.rs",
            "plugins/brush-pencil/Cargo.toml",
        ] {
            assert!(
                relative_path_problem(bad).is_some(),
                "`{bad}` must be rejected"
            );
        }
    }
}
