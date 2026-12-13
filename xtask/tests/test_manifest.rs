//! `xtask test-manifest`: generation, drift checks, staged checks, and
//! recording red evidence.
//!
//! `generate` reads `cargo metadata`; every fixture is therefore a real
//! workspace. `check` also reads git for `--staged` and for `red_commit`
//! provenance, so the fixtures are git repositories with a commit.

use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Output};

use assert_cmd::Command;
use predicates::prelude::PredicateBooleanExt;
use predicates::str::contains;
use xtask::checks::{CHECKS, Level};
use xtask::manifest::{Entry, GREENFIELD_BASE, Kind, Manifest, RedStatus, sha256_file};

/// A valid integration-test body for fixture files.
const TEST_BODY: &str = "#[test]\nfn shape() {\n    assert!(true);\n}\n";

/// Repository-relative path of a greenfield contract test.
const API_CONTRACT: &str = "crates/fastform-api/tests/size_contract.rs";

/// Returns a command for the compiled `xtask` binary.
fn xtask() -> Command {
    Command::cargo_bin("xtask").unwrap()
}

/// Runs git in `root` and fails the test on a non-zero exit.
fn git(root: &Path, args: &[&str]) -> String {
    let output = StdCommand::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed in {}:\n{}",
        root.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// Adds and commits everything in `root` with a fixed identity.
fn commit_all(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(
        root,
        &[
            "-c",
            "user.name=manifest test",
            "-c",
            "user.email=manifest@example.com",
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
    git(root, &["rev-parse", "HEAD"])
}

/// Writes a file, creating parent directories.
fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, contents).unwrap();
}

/// A throwaway workspace with one product crate and a seed commit.
struct Repo {
    dir: tempfile::TempDir,
    seed: String,
}

impl Repo {
    fn new() -> Self {
        Self::with_members("[\"crates/*\"]")
    }

    /// Builds a workspace whose member list is `members` (a TOML array).
    fn with_members(members: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            &root.join("Cargo.toml"),
            &format!("[workspace]\nresolver = \"3\"\nmembers = {members}\n"),
        );
        write(
            &root.join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        write(&root.join("crates/demo/src/lib.rs"), "");
        git(root, &["init", "-q", "-b", "main"]);
        let seed = commit_all(root, "seed the workspace");
        Repo { dir, seed }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn seed(&self) -> &str {
        &self.seed
    }

    fn write(&self, relative: &str, contents: &str) {
        write(&self.path().join(relative), contents);
    }

    /// Adds an empty product crate named `name`.
    fn add_crate(&self, name: &str) {
        write(
            &self.path().join(format!("crates/{name}/Cargo.toml")),
            &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
        );
        write(&self.path().join(format!("crates/{name}/src/lib.rs")), "");
    }

    /// Adds an empty plugin crate named `name` under `plugins/`.
    fn add_plugin(&self, name: &str) {
        write(
            &self.path().join(format!("plugins/{name}/Cargo.toml")),
            &format!(
                "[package]\nname = \"fastform-plugin-{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"
            ),
        );
        write(&self.path().join(format!("plugins/{name}/src/lib.rs")), "");
    }

    fn commit(&self, message: &str) -> String {
        commit_all(self.path(), message)
    }
}

/// Points the M1 greenfield base at `commit` in a fixture repository.
fn tag_greenfield_base(repo: &Repo, commit: &str) {
    git(repo.path(), &["tag", GREENFIELD_BASE, commit]);
}

/// Adds empty contract crates, commits them, and tags the M0 head there.
fn tag_base_with_crates(repo: &Repo, crates: &[&str]) -> String {
    for name in crates {
        repo.add_crate(name);
    }
    let base = repo.commit("chore: empty contract crates at the M0 head");
    tag_greenfield_base(repo, &base);
    base
}

/// Runs `xtask` with `args` and `--root <repo>` appended.
fn run(repo: &Repo, args: &[&str]) -> Output {
    xtask()
        .args(args)
        .arg("--root")
        .arg(repo.path())
        .output()
        .unwrap()
}

/// Loads the manifest from the fixture.
fn manifest(repo: &Repo) -> Manifest {
    Manifest::load(repo.path()).unwrap()
}

/// The kind implied by the file's location.
fn kind_of(path: &str) -> Kind {
    if Path::new(path)
        .components()
        .any(|part| part.as_os_str() == "tests")
    {
        Kind::Integration
    } else {
        Kind::Unit
    }
}

/// Builds a manifest entry with the file's current hash.
fn entry(repo: &Repo, path: &str, red_commit: &str) -> Entry {
    Entry {
        path: path.to_owned(),
        sha256: sha256_file(&repo.path().join(path)).unwrap(),
        kind: kind_of(path),
        invariant: Path::new(path)
            .file_stem()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap()
            .to_owned(),
        red_commit: red_commit.to_owned(),
        red_status: RedStatus::Commit,
        reason: String::new(),
    }
}

/// Builds a `not-applicable` entry for a greenfield contract test.
fn exempt_entry(repo: &Repo, path: &str, reason: &str) -> Entry {
    let mut entry = entry(repo, path, "");
    entry.red_status = RedStatus::NotApplicable;
    reason.clone_into(&mut entry.reason);
    entry
}

/// Writes a manifest with the given entries.
fn write_manifest(repo: &Repo, tests: Vec<Entry>) {
    Manifest { version: 1, tests }.save(repo.path()).unwrap();
}

/// A complete red-phase evidence value, mirroring `xtask red-check` output.
fn evidence_value(test: &str, parent_sha: &str, accepted: bool) -> serde_json::Value {
    serde_json::json!({
        "test": test,
        "parent_rev": "HEAD",
        "parent_sha": parent_sha,
        "command": "cargo nextest run --test red",
        "exit_code": if accepted { 100 } else { 0 },
        "stderr_sha256": "a".repeat(64),
        "assertion": "demo::red red",
        "toolchain": "rustc 1.100.0",
        "accepted": accepted,
        "reason": if accepted { "accepted" } else { "test passed on the parent" },
    })
}

/// Writes an evidence value and returns its path.
fn write_evidence_value(repo: &Repo, evidence: &serde_json::Value) -> PathBuf {
    let path = repo.path().join("red-evidence.json");
    write(&path, &serde_json::to_string_pretty(evidence).unwrap());
    path
}

/// Writes a complete red-phase evidence file and returns its path.
fn write_evidence(repo: &Repo, test: &str, parent_sha: &str, accepted: bool) -> PathBuf {
    write_evidence_value(repo, &evidence_value(test, parent_sha, accepted))
}

/// Runs `test-manifest record` for `test` with `evidence`.
fn record(repo: &Repo, test: &str, evidence: &Path) -> Output {
    xtask()
        .args(["test-manifest", "record", "--test", test, "--evidence"])
        .arg(evidence)
        .arg("--root")
        .arg(repo.path())
        .output()
        .unwrap()
}

/// A committed, consistent fixture with one recorded integration test.
fn recorded_repo() -> Repo {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false, \"seeded\");\n}\n",
    );
    write_manifest(
        &repo,
        vec![entry(&repo, "crates/demo/tests/red.rs", repo.seed())],
    );
    repo.commit("test: record red");
    repo
}

#[test]
fn generate_writes_kind_hash_and_empty_red_commit() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/src/lib.rs",
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn unit() {}\n}\n",
    );
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );

    let output = run(&repo, &["test-manifest", "generate"]);
    assert!(
        output.status.success(),
        "generate failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let manifest = manifest(&repo);
    assert_eq!(manifest.version, 1);
    let paths = manifest
        .tests
        .iter()
        .map(|entry| (entry.path.as_str(), entry.kind))
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        [
            ("crates/demo/src/lib.rs", Kind::Unit),
            ("crates/demo/tests/red.rs", Kind::Integration),
        ]
    );

    for recorded in &manifest.tests {
        assert_eq!(
            recorded.sha256,
            sha256_file(&repo.path().join(&recorded.path)).unwrap()
        );
        assert_ne!(recorded.invariant.trim(), "");
        assert_eq!(recorded.red_commit, "");
    }
}

#[test]
fn generate_excludes_the_conformance_harness() {
    // `fastform-conformance` is the shared test harness, not a product crate:
    // its `#[cfg(test)]` code is tooling and must not demand red evidence.
    let repo = Repo::new();
    write(
        &repo.path().join("crates/fastform-conformance/Cargo.toml"),
        "[package]\nname = \"fastform-conformance\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write(
        &repo.path().join("crates/fastform-conformance/src/lib.rs"),
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn harness() {}\n}\n",
    );

    let output = run(&repo, &["test-manifest", "generate"]);
    assert!(
        output.status.success(),
        "generate failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(
        manifest(&repo).tests.is_empty(),
        "the conformance harness is tooling and must stay outside the manifest"
    );
}

#[test]
fn generate_excludes_the_tooling_package() {
    let repo = Repo::with_members("[\"crates/*\", \"xtask\"]");
    write(
        &repo.path().join("xtask/Cargo.toml"),
        "[package]\nname = \"xtask\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    );
    write(&repo.path().join("xtask/src/main.rs"), "fn main() {}\n");
    // A seeded error would make the fixture fail; `assert!(false)` is only
    // here to prove the tooling test is visible to `cargo metadata`.
    write(
        &repo.path().join("xtask/tests/tool.rs"),
        "#[test]\nfn tool_test() {\n    assert!(false);\n}\n",
    );

    let output = run(&repo, &["test-manifest", "generate"]);
    assert!(
        output.status.success(),
        "generate failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(
        manifest(&repo).tests.is_empty(),
        "xtask tests implement the gate and are not protected product tests"
    );
}

#[test]
fn check_rejects_a_missing_red_commit() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-red-commit") && stderr.contains("crates/demo/tests/red.rs"),
        "a generated entry without red evidence must fail: {stderr}"
    );
}

#[test]
fn record_fills_red_commit_from_evidence_and_check_passes() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );
    // The red commit contains the test blob the manifest records.
    let red = repo.commit("test: add the red test");
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    let evidence = write_evidence(&repo, "crates/demo/tests/red.rs", &red, true);

    let recorded = record(&repo, "crates/demo/tests/red.rs", &evidence);
    assert!(
        recorded.status.success(),
        "record failed:\n{}",
        String::from_utf8_lossy(&recorded.stderr)
    );

    let after = manifest(&repo);
    assert_eq!(after.tests[0].red_commit, red);

    let check = run(&repo, &["test-manifest", "check"]);
    assert!(
        check.status.success(),
        "a fully recorded manifest must pass:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn record_rejects_a_parent_without_the_test_blob() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    // The seed commit predates the test file, so it cannot prove redness.
    let evidence = write_evidence(&repo, "crates/demo/tests/red.rs", repo.seed(), true);

    let output = record(&repo, "crates/demo/tests/red.rs", &evidence);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-evidence-blob") && stderr.contains("crates/demo/tests/red.rs"),
        "a parent that does not contain the test must be refused: {stderr}"
    );
    assert_eq!(manifest(&repo).tests[0].red_commit, "");
}

#[test]
fn record_rejects_a_parent_with_a_different_blob() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false, \"first\");\n}\n",
    );
    // The manifest records this blob...
    repo.commit("test: add the red test");
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    // ...but the evidence names a later commit whose blob differs.
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false, \"second\");\n}\n",
    );
    let later = repo.commit("test: rewrite the red test");
    let evidence = write_evidence(&repo, "crates/demo/tests/red.rs", &later, true);

    let output = record(&repo, "crates/demo/tests/red.rs", &evidence);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-evidence-blob"),
        "evidence for a different blob must be refused: {stderr}"
    );
    assert_eq!(manifest(&repo).tests[0].red_commit, "");
}

#[test]
fn record_rejects_evidence_with_an_unknown_field() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );
    let red = repo.commit("test: add the red test");
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    let mut value = evidence_value("crates/demo/tests/red.rs", &red, true);
    value["unexpected"] = serde_json::json!(true);
    let evidence = write_evidence_value(&repo, &value);

    let output = record(&repo, "crates/demo/tests/red.rs", &evidence);

    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("unknown field"),
        "an unknown evidence field must fail closed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn generate_preserves_recorded_red_commit() {
    let repo = recorded_repo();
    let before = manifest(&repo).tests[0].red_commit.clone();
    assert_ne!(before, "");

    assert!(run(&repo, &["test-manifest", "generate"]).status.success());

    assert_eq!(
        manifest(&repo).tests[0].red_commit,
        before,
        "regeneration must not invent or drop red evidence"
    );
}

#[test]
fn record_rejects_evidence_that_is_not_red() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(true);\n}\n",
    );
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    let evidence = write_evidence(&repo, "crates/demo/tests/red.rs", repo.seed(), false);

    let output = xtask()
        .args([
            "test-manifest",
            "record",
            "--test",
            "crates/demo/tests/red.rs",
            "--evidence",
        ])
        .arg(&evidence)
        .arg("--root")
        .arg(repo.path())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("did not fail on the parent"),
        "evidence from a passing test must be refused: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn record_rejects_evidence_for_another_test() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    let evidence = write_evidence(&repo, "crates/demo/tests/other.rs", repo.seed(), true);

    let output = xtask()
        .args([
            "test-manifest",
            "record",
            "--test",
            "crates/demo/tests/red.rs",
            "--evidence",
        ])
        .arg(&evidence)
        .arg("--root")
        .arg(repo.path())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("other.rs"),
        "the evidence's own test path must match: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(manifest(&repo).tests[0].red_commit, "");
}

#[test]
fn record_accepts_unit_evidence_that_selects_the_library() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/src/value.rs",
        "pub fn value() -> i32 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn value_is_one() {\n        assert_eq!(super::value(), 1);\n    }\n}\n",
    );
    let red = repo.commit("test: add the unit test");
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    let mut value = evidence_value("crates/demo/src/value.rs", &red, true);
    // `red-check` selects a library unit file with `--lib`, not the file stem.
    value["command"] = serde_json::json!("cargo nextest run -p demo --lib");
    value["assertion"] = serde_json::json!("demo tests::value_is_one");
    let evidence = write_evidence_value(&repo, &value);

    let output = record(&repo, "crates/demo/src/value.rs", &evidence);

    assert!(
        output.status.success(),
        "`--lib` evidence for a unit file must be accepted:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(manifest(&repo).tests[0].red_commit, red);
}

#[test]
fn record_rejects_a_command_for_another_test() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );
    let red = repo.commit("test: add the red test");
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    let mut value = evidence_value("crates/demo/tests/red.rs", &red, true);
    // `red_herring` contains the stem `red`, but it is not this test target.
    value["command"] = serde_json::json!("cargo nextest run -p demo --test red_herring");
    let evidence = write_evidence_value(&repo, &value);

    let output = record(&repo, "crates/demo/tests/red.rs", &evidence);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-evidence-command"),
        "a command for another target must be refused: {stderr}"
    );
    assert_eq!(manifest(&repo).tests[0].red_commit, "");
}

#[test]
fn record_rejects_a_non_ancestor_parent() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );
    repo.commit("test: add the red test");
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    // Build a sibling commit with the same test blob. It is not an ancestor of
    // HEAD, so it cannot prove this test was red on the branch.
    let tree = git(repo.path(), &["write-tree"]);
    let side = git(
        repo.path(),
        &[
            "-c",
            "user.name=manifest test",
            "-c",
            "user.email=manifest@example.com",
            "commit-tree",
            &tree,
            "-p",
            repo.seed(),
            "-m",
            "side commit",
        ],
    );
    let evidence = write_evidence(&repo, "crates/demo/tests/red.rs", &side, true);

    let output = record(&repo, "crates/demo/tests/red.rs", &evidence);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-evidence-ancestor"),
        "a parent outside HEAD's history must be refused: {stderr}"
    );
    assert_eq!(manifest(&repo).tests[0].red_commit, "");
}

#[test]
fn record_rejects_an_assertion_that_names_neither_the_test_nor_the_package() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );
    let red = repo.commit("test: add the red test");
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    let mut value = evidence_value("crates/demo/tests/red.rs", &red, true);
    value["assertion"] = serde_json::json!("unrelated failure");
    let evidence = write_evidence_value(&repo, &value);

    let output = record(&repo, "crates/demo/tests/red.rs", &evidence);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-evidence-assertion"),
        "an assertion that names neither the package nor the stem must be refused: {stderr}"
    );
    assert_eq!(manifest(&repo).tests[0].red_commit, "");
}

#[test]
fn check_rejects_an_unresolvable_red_commit() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );
    let missing = "a".repeat(40);
    write_manifest(
        &repo,
        vec![entry(&repo, "crates/demo/tests/red.rs", &missing)],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-red-commit") && stderr.contains(&missing),
        "a red_commit that is not a commit must fail: {stderr}"
    );
}

#[test]
fn check_rejects_hash_drift() {
    let repo = recorded_repo();
    let mut recorded = manifest(&repo).tests;
    recorded[0].sha256 = "0".repeat(64);
    write_manifest(&repo, recorded);

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-drift") && stderr.contains("crates/demo/tests/red.rs"),
        "a stale hash must fail: {stderr}"
    );
}

#[test]
fn staged_check_rejects_an_unrecorded_test_file() {
    let repo = recorded_repo();
    repo.write(
        "crates/demo/tests/new.rs",
        "#[test]\nfn new_test() {\n    assert!(true);\n}\n",
    );
    git(repo.path(), &["add", "crates/demo/tests/new.rs"]);

    let output = run(&repo, &["test-manifest", "check", "--staged"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-unrecorded") && stderr.contains("crates/demo/tests/new.rs"),
        "a staged product test must be recorded: {stderr}"
    );
}

#[test]
fn staged_check_rejects_a_test_changed_without_the_manifest() {
    let repo = recorded_repo();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(true);\n}\n",
    );
    git(repo.path(), &["add", "crates/demo/tests/red.rs"]);

    let output = run(&repo, &["test-manifest", "check", "--staged"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-drift") && stderr.contains("crates/demo/tests/red.rs"),
        "a staged test without a manifest update must fail: {stderr}"
    );

    // Recording the new hash and staging the manifest makes the gate pass.
    write_manifest(
        &repo,
        vec![entry(&repo, "crates/demo/tests/red.rs", repo.seed())],
    );
    git(repo.path(), &["add", ".config/test-manifest.toml"]);
    let output = run(&repo, &["test-manifest", "check", "--staged"]);
    assert!(
        output.status.success(),
        "a staged manifest matching the staged test must pass:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn staged_check_ignores_unstaged_edits() {
    let repo = recorded_repo();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(true);\n}\n",
    );

    let output = run(&repo, &["test-manifest", "check", "--staged"]);

    assert!(
        output.status.success(),
        "`--staged` must inspect the index, not the working tree:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn staged_check_uses_the_index_manifest_not_the_working_tree() {
    let repo = recorded_repo();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(true);\n}\n",
    );
    git(repo.path(), &["add", "crates/demo/tests/red.rs"]);
    // The working tree claims the new hash, but the manifest is not staged.
    // Pre-commit must judge the index, where the old hash still lives.
    write_manifest(
        &repo,
        vec![entry(&repo, "crates/demo/tests/red.rs", repo.seed())],
    );

    let output = run(&repo, &["test-manifest", "check", "--staged"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-drift") && stderr.contains("crates/demo/tests/red.rs"),
        "a working-tree-only manifest update must not satisfy the staged check: {stderr}"
    );
}

#[test]
fn staged_check_requires_a_staged_manifest() {
    let repo = Repo::new();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(false);\n}\n",
    );
    write_manifest(
        &repo,
        vec![entry(&repo, "crates/demo/tests/red.rs", repo.seed())],
    );
    git(repo.path(), &["add", "crates/demo/tests/red.rs"]);

    let output = run(&repo, &["test-manifest", "check", "--staged"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("not staged"),
        "an unstaged manifest must fail closed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn manifest_check_is_registered_at_l1() {
    let check = CHECKS
        .iter()
        .find(|check| check.name == "test_manifest")
        .expect("`test_manifest` must be registered");
    assert_eq!(check.level, Level::L1);
}

#[test]
fn verify_wires_the_staged_manifest_check() {
    let repo = recorded_repo();
    repo.write(
        "crates/demo/tests/red.rs",
        "#[test]\nfn red() {\n    assert!(true);\n}\n",
    );
    git(repo.path(), &["add", "crates/demo/tests/red.rs"]);

    xtask()
        .args(["verify", "--only", "test_manifest", "--root"])
        .arg(repo.path())
        .assert()
        .code(1)
        .stderr(contains("test-drift").and(contains("crates/demo/tests/red.rs")));
}

#[test]
fn manifest_without_the_new_fields_reads_as_commit() {
    let text = r#"
version = 1

[[test]]
path = "crates/demo/tests/red.rs"
sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
kind = "integration"
invariant = "red"
"#;
    let parsed: Manifest = toml::from_str(text).unwrap();
    assert_eq!(parsed.tests[0].red_status, RedStatus::Commit);
    assert_eq!(parsed.tests[0].reason, "");
}

#[test]
fn not_applicable_requires_a_greenfield_reason() {
    let repo = Repo::new();
    repo.add_crate("fastform-api");
    tag_greenfield_base(&repo, repo.seed());
    repo.write(API_CONTRACT, TEST_BODY);

    for reason in ["", "contract test", "Greenfield: wrong case"] {
        write_manifest(&repo, vec![exempt_entry(&repo, API_CONTRACT, reason)]);
        let output = run(&repo, &["test-manifest", "check"]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "reason `{reason}` must be refused"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("test-not-applicable-reason"),
            "reason `{reason}` must fail the reason rule: {stderr}"
        );
    }
}

#[test]
fn not_applicable_rejects_an_existing_crate_outside_api_and_math() {
    let repo = Repo::new();
    repo.write("crates/demo/tests/shape.rs", TEST_BODY);
    tag_greenfield_base(&repo, repo.seed());
    write_manifest(
        &repo,
        vec![exempt_entry(
            &repo,
            "crates/demo/tests/shape.rs",
            "greenfield: shape",
        )],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-contract-not-greenfield"),
        "a behavioural test in an existing non-contract crate must be refused: {stderr}"
    );
}

#[test]
fn not_applicable_allows_a_new_test_in_an_empty_contract_crate() {
    // At the M0 head `api` and `math` exist but carry no tests: a contract
    // test added to them is greenfield through the file branch.
    for name in ["fastform-api", "fastform-math"] {
        let repo = Repo::new();
        repo.add_crate(name);
        let base = repo.commit("chore: the empty contract crate exists at the M0 head");
        tag_greenfield_base(&repo, &base);
        let path = format!("crates/{name}/tests/size_contract.rs");
        repo.write(&path, TEST_BODY);
        write_manifest(
            &repo,
            vec![exempt_entry(&repo, &path, "greenfield: size_of contract")],
        );

        let output = run(&repo, &["test-manifest", "check"]);

        assert!(
            output.status.success(),
            "a new test in the empty crate `{name}` must be exempt:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn not_applicable_allows_a_test_in_a_new_crate() {
    // At the M0 head only api/math exist; core/compose/ffi/render are new.
    for name in [
        "fastform-core",
        "fastform-compose",
        "fastform-ffi",
        "fastform-render",
    ] {
        let repo = Repo::new();
        repo.add_crate("fastform-api");
        repo.add_crate("fastform-math");
        let base = repo.commit("chore: the M0 head with empty contract crates");
        tag_greenfield_base(&repo, &base);
        repo.add_crate(name);
        let path = format!("crates/{name}/tests/apply_inverse.rs");
        repo.write(&path, TEST_BODY);
        write_manifest(
            &repo,
            vec![exempt_entry(&repo, &path, "greenfield: new M1 crate")],
        );

        let output = run(&repo, &["test-manifest", "check"]);

        assert!(
            output.status.success(),
            "a test in the new crate `{name}` must be exempt:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn m3_store_is_greenfield_but_an_unknown_crate_is_not() {
    // `fastform-store` is created by M3, so its tests have no product parent
    // at the M0 base: only the new-crate branch makes red evidence
    // inapplicable. A new crate the plan did not declare stays refused.
    let repo = Repo::new();
    tag_greenfield_base(&repo, repo.seed());
    repo.add_crate("fastform-store");
    let store_test = "crates/fastform-store/tests/boot.rs";
    repo.write(store_test, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(
            &repo,
            store_test,
            "greenfield: M3 store crate",
        )],
    );

    let output = run(&repo, &["test-manifest", "check"]);
    assert!(
        output.status.success(),
        "a test in the new crate `fastform-store` must be exempt:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let repo = Repo::new();
    tag_greenfield_base(&repo, repo.seed());
    repo.add_crate("fastform-unknown");
    let unknown_test = "crates/fastform-unknown/tests/boot.rs";
    repo.write(unknown_test, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(
            &repo,
            unknown_test,
            "greenfield: arbitrary crate",
        )],
    );

    let output = run(&repo, &["test-manifest", "check"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-contract-not-greenfield"),
        "an unknown new crate must not be exempt: {stderr}"
    );
}

#[test]
fn not_applicable_allows_a_greenfield_plugin_test() {
    let repo = Repo::with_members("[\"crates/*\", \"plugins/*\"]");
    tag_greenfield_base(&repo, repo.seed());
    repo.add_plugin("brush-pencil");
    let path = "plugins/brush-pencil/tests/contract.rs";
    repo.write(path, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(&repo, path, "greenfield: M2 brush plugin")],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert!(
        output.status.success(),
        "a greenfield plugin test must pass:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn not_applicable_rejects_an_arbitrary_plugin() {
    let repo = Repo::with_members("[\"crates/*\", \"plugins/*\"]");
    tag_greenfield_base(&repo, repo.seed());
    repo.add_plugin("evil");
    let path = "plugins/evil/tests/shape.rs";
    repo.write(path, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(&repo, path, "greenfield: arbitrary plugin")],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("only M2 greenfield plugins"),
        "an arbitrary plugin must be refused: {stderr}"
    );
}

#[test]
fn not_applicable_rejects_a_new_test_in_a_crate_that_existed_at_base() {
    let repo = Repo::new();
    repo.add_crate("fastform-core");
    let base = repo.commit("chore: the crate exists at the M1 base");
    tag_greenfield_base(&repo, &base);
    let path = "crates/fastform-core/tests/apply_inverse.rs";
    repo.write(path, TEST_BODY);
    write_manifest(&repo, vec![exempt_entry(&repo, path, "greenfield: core")]);

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-contract-not-greenfield"),
        "a test in a crate that existed at the M1 base is not greenfield: {stderr}"
    );
}

#[test]
fn not_applicable_rejects_a_new_crate_outside_the_m1_list() {
    let repo = Repo::new();
    tag_greenfield_base(&repo, repo.seed());
    repo.add_crate("fastform-extra");
    let path = "crates/fastform-extra/tests/shape.rs";
    repo.write(path, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(&repo, path, "greenfield: arbitrary crate")],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-contract-not-greenfield"),
        "an arbitrary new crate must not be exempt: {stderr}"
    );
}

#[test]
fn tooling_not_applicable_accepts_an_xtask_test() {
    let repo = Repo::new();
    let path = "xtask/tests/wit.rs";
    repo.write(path, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(&repo, path, "tooling: WIT contract check")],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert!(
        output.status.success(),
        "a recorded tooling test must pass:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn tooling_not_applicable_accepts_a_conformance_test() {
    let repo = Repo::new();
    write(
        &repo.path().join("crates/fastform-conformance/Cargo.toml"),
        "[package]\nname = \"fastform-conformance\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write(
        &repo.path().join("crates/fastform-conformance/src/lib.rs"),
        "",
    );
    let path = "crates/fastform-conformance/tests/scenario.rs";
    repo.write(path, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(&repo, path, "tooling: harness scenario")],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert!(
        output.status.success(),
        "a recorded conformance test must pass:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn tooling_reason_is_rejected_outside_the_tooling_directories() {
    let repo = Repo::new();
    let path = "crates/demo/tests/shape.rs";
    repo.write(path, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(&repo, path, "tooling: not a tooling test")],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-tooling-path"),
        "a `tooling:` reason outside the tooling dirs must be refused: {stderr}"
    );
}

#[test]
fn tooling_not_applicable_requires_an_empty_red_commit() {
    let repo = Repo::new();
    let path = "xtask/tests/wit.rs";
    repo.write(path, TEST_BODY);
    let mut entry = exempt_entry(&repo, path, "tooling: WIT contract check");
    entry.red_commit = repo.seed().to_owned();
    write_manifest(&repo, vec![entry]);

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-not-applicable-red-commit"),
        "a tooling entry must not carry red evidence: {stderr}"
    );
}

#[test]
fn mark_contract_records_a_tooling_test() {
    let repo = Repo::new();
    let path = "xtask/tests/wit.rs";
    repo.write(path, TEST_BODY);
    write_manifest(&repo, Vec::new());

    let output = run(
        &repo,
        &[
            "test-manifest",
            "mark-contract",
            "--test",
            path,
            "--reason",
            "tooling: WIT contract check",
        ],
    );
    assert!(
        output.status.success(),
        "mark-contract must record a tooling test:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let after = manifest(&repo);
    assert_eq!(after.tests.len(), 1);
    assert_eq!(after.tests[0].path, path);
    assert_eq!(after.tests[0].kind, Kind::Integration);
    assert_eq!(after.tests[0].red_status, RedStatus::NotApplicable);
    assert_eq!(after.tests[0].reason, "tooling: WIT contract check");
    assert_eq!(after.tests[0].red_commit, "");

    let check = run(&repo, &["test-manifest", "check"]);
    assert!(
        check.status.success(),
        "the recorded tooling test must pass the check:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn generate_preserves_a_tooling_entry() {
    let repo = Repo::new();
    let path = "xtask/tests/wit.rs";
    repo.write(path, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(&repo, path, "tooling: WIT contract check")],
    );

    assert!(run(&repo, &["test-manifest", "generate"]).status.success());

    let after = manifest(&repo);
    let entry = after
        .tests
        .iter()
        .find(|entry| entry.path == path)
        .expect("generation must keep hand-recorded tooling tests");
    assert_eq!(entry.red_status, RedStatus::NotApplicable);
    assert_eq!(entry.reason, "tooling: WIT contract check");

    let check = run(&repo, &["test-manifest", "check"]);
    assert!(
        check.status.success(),
        "a regenerated tooling entry must pass the check:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn not_applicable_rejects_a_harness_crate_with_test_markers_at_the_m0_head() {
    // The conformance harness exists at the M0 head and already carries tests,
    // so neither greenfield branch can apply to a test added there.
    let repo = Repo::new();
    write(
        &repo.path().join("crates/fastform-conformance/Cargo.toml"),
        "[package]\nname = \"fastform-conformance\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write(
        &repo.path().join("crates/fastform-conformance/src/lib.rs"),
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn harness() {}\n}\n",
    );
    let base = repo.commit("test: the harness exists with markers at the M0 head");
    tag_greenfield_base(&repo, &base);
    let path = "crates/fastform-conformance/tests/shape.rs";
    repo.write(path, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(&repo, path, "greenfield: harness")],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-contract-not-greenfield"),
        "a test added to an already-tested crate must be refused: {stderr}"
    );
}

#[test]
fn not_applicable_is_rejected_when_the_base_blob_has_test_markers() {
    let repo = Repo::new();
    repo.add_crate("fastform-api");
    repo.write(API_CONTRACT, TEST_BODY);
    let base = repo.commit("test: the contract test exists at the M1 base");
    tag_greenfield_base(&repo, &base);
    write_manifest(
        &repo,
        vec![exempt_entry(
            &repo,
            API_CONTRACT,
            "greenfield: size_of contract",
        )],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-contract-not-greenfield"),
        "a test that already existed at the M1 base is not greenfield: {stderr}"
    );
}

#[test]
fn not_applicable_allows_a_base_blob_without_test_markers() {
    // The file existed at the M1 base but carried no test: a contract test
    // added to it is still greenfield, even though the path is not new.
    let repo = Repo::new();
    repo.add_crate("fastform-api");
    repo.write(API_CONTRACT, "// no tests here yet\n");
    let base = repo.commit("chore: create the untested contract file");
    tag_greenfield_base(&repo, &base);
    repo.write(API_CONTRACT, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(
            &repo,
            API_CONTRACT,
            "greenfield: size_of contract",
        )],
    );

    let output = run(&repo, &["test-manifest", "check"]);

    assert!(
        output.status.success(),
        "a base blob without test markers must be greenfield:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn not_applicable_requires_an_empty_red_commit() {
    let repo = Repo::new();
    let base = tag_base_with_crates(&repo, &["fastform-api", "fastform-math"]);
    repo.write(API_CONTRACT, TEST_BODY);
    let mut exempt = exempt_entry(&repo, API_CONTRACT, "greenfield: size_of contract");
    exempt.red_commit = base;
    write_manifest(&repo, vec![exempt]);

    let output = run(&repo, &["test-manifest", "check"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-not-applicable-red-commit"),
        "a not-applicable entry must not carry red evidence: {stderr}"
    );
}

#[test]
fn not_applicable_allows_a_greenfield_contract_test() {
    for name in ["fastform-api", "fastform-math"] {
        let repo = Repo::new();
        tag_base_with_crates(&repo, &["fastform-api", "fastform-math"]);
        let path = format!("crates/{name}/tests/size_contract.rs");
        repo.write(&path, TEST_BODY);
        write_manifest(
            &repo,
            vec![exempt_entry(&repo, &path, "greenfield: size_of contract")],
        );

        let output = run(&repo, &["test-manifest", "check"]);

        assert!(
            output.status.success(),
            "a greenfield contract test in `{name}` must pass:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn mark_contract_marks_a_greenfield_test() {
    let repo = Repo::new();
    tag_base_with_crates(&repo, &["fastform-api", "fastform-math"]);
    repo.write(API_CONTRACT, TEST_BODY);
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());

    let output = run(
        &repo,
        &[
            "test-manifest",
            "mark-contract",
            "--test",
            API_CONTRACT,
            "--reason",
            "greenfield: size_of contract",
        ],
    );
    assert!(
        output.status.success(),
        "mark-contract failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let after = manifest(&repo);
    assert_eq!(after.tests[0].path, API_CONTRACT);
    assert_eq!(after.tests[0].red_status, RedStatus::NotApplicable);
    assert_eq!(after.tests[0].reason, "greenfield: size_of contract");
    assert_eq!(after.tests[0].red_commit, "");

    let check = run(&repo, &["test-manifest", "check"]);
    assert!(
        check.status.success(),
        "a marked greenfield test must pass the check:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn mark_contract_refuses_tests_outside_the_greenfield_rule() {
    // A behavioural test in a crate that is not greenfield.
    let repo = Repo::new();
    repo.write("crates/demo/tests/shape.rs", TEST_BODY);
    tag_greenfield_base(&repo, repo.seed());
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    let output = run(
        &repo,
        &[
            "test-manifest",
            "mark-contract",
            "--test",
            "crates/demo/tests/shape.rs",
            "--reason",
            "greenfield: shape",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("test-contract-not-greenfield"),
        "a non-greenfield crate must be refused: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // A reason without the `greenfield:` prefix.
    let repo = Repo::new();
    repo.add_crate("fastform-api");
    tag_greenfield_base(&repo, repo.seed());
    repo.write(API_CONTRACT, TEST_BODY);
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    let output = run(
        &repo,
        &[
            "test-manifest",
            "mark-contract",
            "--test",
            API_CONTRACT,
            "--reason",
            "because",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("test-not-applicable-reason"),
        "a reason without the prefix must be refused: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // A base blob that already contains test markers.
    let repo = Repo::new();
    repo.add_crate("fastform-api");
    repo.write(API_CONTRACT, TEST_BODY);
    let base = repo.commit("test: the contract test exists at the M1 base");
    tag_greenfield_base(&repo, &base);
    assert!(run(&repo, &["test-manifest", "generate"]).status.success());
    let output = run(
        &repo,
        &[
            "test-manifest",
            "mark-contract",
            "--test",
            API_CONTRACT,
            "--reason",
            "greenfield: size_of contract",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("test-contract-not-greenfield"),
        "a base blob with test markers must be refused: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // An entry that already carries red evidence.
    let repo = Repo::new();
    let base = tag_base_with_crates(&repo, &["fastform-api", "fastform-math"]);
    repo.write(API_CONTRACT, TEST_BODY);
    write_manifest(&repo, vec![entry(&repo, API_CONTRACT, &base)]);
    let output = run(
        &repo,
        &[
            "test-manifest",
            "mark-contract",
            "--test",
            API_CONTRACT,
            "--reason",
            "greenfield: size_of contract",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("test-not-applicable-red-commit"),
        "an entry with red evidence must be refused: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn record_refuses_a_not_applicable_entry() {
    let repo = Repo::new();
    repo.add_crate("fastform-api");
    tag_greenfield_base(&repo, repo.seed());
    repo.write(API_CONTRACT, TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(
            &repo,
            API_CONTRACT,
            "greenfield: size_of contract",
        )],
    );
    let evidence = write_evidence(&repo, API_CONTRACT, repo.seed(), true);

    let output = record(&repo, API_CONTRACT, &evidence);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("not-applicable"),
        "an exempt entry must not record red evidence: {stderr}"
    );
    let after = manifest(&repo);
    assert_eq!(after.tests[0].red_status, RedStatus::NotApplicable);
    assert_eq!(after.tests[0].red_commit, "");
}

#[test]
fn generate_preserves_red_status_and_reason() {
    let repo = Repo::new();
    repo.add_crate("fastform-api");
    tag_greenfield_base(&repo, repo.seed());
    repo.write(API_CONTRACT, TEST_BODY);
    repo.write("crates/demo/tests/behaviour.rs", TEST_BODY);
    write_manifest(
        &repo,
        vec![exempt_entry(
            &repo,
            API_CONTRACT,
            "greenfield: size_of contract",
        )],
    );

    assert!(run(&repo, &["test-manifest", "generate"]).status.success());

    let after = manifest(&repo);
    let contract = after
        .tests
        .iter()
        .find(|entry| entry.path == API_CONTRACT)
        .expect("the contract test must survive regeneration");
    assert_eq!(contract.red_status, RedStatus::NotApplicable);
    assert_eq!(contract.reason, "greenfield: size_of contract");

    let behaviour = after
        .tests
        .iter()
        .find(|entry| entry.path == "crates/demo/tests/behaviour.rs")
        .expect("the new test must be generated");
    assert_eq!(
        behaviour.red_status,
        RedStatus::Commit,
        "generation must never invent an exemption"
    );
    assert_eq!(behaviour.reason, "");
}
