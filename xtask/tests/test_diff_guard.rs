//! `xtask test-diff-guard`: reviewed tests are immutable unless the head
//! commit says `test-change`.
//!
//! Each fixture is a real git repository with a git history: the guard reads
//! the manifest at `--base`, the manifest in the working tree, and the test
//! files `cargo metadata` reports.

use std::fmt::Write as _;
use std::path::Path;
use std::process::{Command as StdCommand, Output};

use assert_cmd::Command;
use predicates::prelude::PredicateBooleanExt;
use predicates::str::contains;
use xtask::checks::{CHECKS, Level};
use xtask::manifest::{Entry, Kind, Manifest, RedStatus, sha256_file};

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
            "user.name=guard test",
            "-c",
            "user.email=guard@example.com",
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
    git(root, &["rev-parse", "HEAD"])
}

/// A recorded test the fixtures can read, modify, or delete.
const KEEP: &str = "crates/demo/tests/keep.rs";

/// One recorded test to write into the manifest.
struct Recorded<'a> {
    path: &'a str,
    kind: Kind,
    red_commit: &'a str,
}

/// A throwaway workspace with one product crate.
struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    /// Builds a `crates/demo` workspace with an empty manifest and commits it.
    fn plain() -> Self {
        Self::plain_on("main")
    }

    /// Same as [`Repo::plain`] but on the given initial branch.
    fn plain_on(branch: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("crates/demo/src")).unwrap();
        std::fs::create_dir_all(root.join("crates/demo/tests")).unwrap();
        std::fs::create_dir_all(root.join(".config")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n",
        )
        .unwrap();
        std::fs::write(
            root.join("crates/demo/Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::write(root.join("crates/demo/src/lib.rs"), "").unwrap();
        std::fs::write(root.join(".config/test-manifest.toml"), "version = 1\n").unwrap();
        git(root, &["init", "-q", "-b", branch]);
        Repo { dir }
    }

    /// Adds `crates/demo/tests/keep.rs`, records it, and returns the base
    /// commit that contains the recorded test.
    fn with_recorded_test() -> (Self, String) {
        let repo = Self::plain();
        std::fs::write(
            repo.path().join(KEEP),
            "#[test]\nfn keep() {\n    assert!(true);\n}\n",
        )
        .unwrap();
        let seed = commit_all(repo.path(), "seed the protected test");
        repo.record(&[Recorded {
            path: KEEP,
            kind: Kind::Integration,
            red_commit: &seed,
        }]);
        let base = commit_all(repo.path(), "test: record keep");
        (repo, base)
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Writes the manifest with one entry per recorded test.
    fn record(&self, tests: &[Recorded<'_>]) {
        let entries = tests
            .iter()
            .map(|recorded| Entry {
                path: recorded.path.to_owned(),
                sha256: sha256_file(&self.path().join(recorded.path)).unwrap(),
                kind: recorded.kind,
                invariant: file_stem(recorded.path),
                red_commit: recorded.red_commit.to_owned(),
                red_status: RedStatus::Commit,
                reason: String::new(),
            })
            .collect();
        Manifest {
            version: 1,
            tests: entries,
        }
        .save(self.path())
        .unwrap();
    }

    fn commit(&self, message: &str) -> String {
        commit_all(self.path(), message)
    }
}

/// File stem without the `.rs` suffix, used as the M0 invariant name.
fn file_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or(path)
        .to_owned()
}

/// Records one greenfield contract test as `not-applicable`.
fn record_contract(repo: &Repo, path: &str) {
    let entry = Entry {
        path: path.to_owned(),
        sha256: sha256_file(&repo.path().join(path)).unwrap(),
        kind: Kind::Integration,
        invariant: file_stem(path),
        red_commit: String::new(),
        red_status: RedStatus::NotApplicable,
        reason: "greenfield: size_of contract".to_owned(),
    };
    Manifest {
        version: 1,
        tests: vec![entry],
    }
    .save(repo.path())
    .unwrap();
}

/// Runs the guard against `base` in `repo` and returns the raw output.
fn run_guard(repo: &Repo, base: &str) -> Output {
    xtask()
        .args(["test-diff-guard", "--base", base, "--root"])
        .arg(repo.path())
        .output()
        .unwrap()
}

#[test]
fn added_test_is_allowed_when_recorded() {
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    std::fs::write(
        repo.path().join("crates/demo/tests/new.rs"),
        "#[test]\nfn new_test() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    // `record` binds `red_commit` to a commit that contains the test, so the
    // addition itself is the red commit and lies outside the range.
    let red = repo.commit("test: add new test");
    repo.record(&[Recorded {
        path: "crates/demo/tests/new.rs",
        kind: Kind::Integration,
        red_commit: &red,
    }]);
    repo.commit("test: record new test");

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "a recorded new test must be allowed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_recorded_plugin_test_is_not_stale() {
    let repo = Repo::plain();
    let root = repo.path();
    std::fs::create_dir_all(root.join("plugins/demo/src")).unwrap();
    std::fs::create_dir_all(root.join("plugins/demo/tests")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\", \"plugins/*\"]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("plugins/demo/Cargo.toml"),
        "[package]\nname = \"fastform-plugin-demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(root.join("plugins/demo/src/lib.rs"), "").unwrap();
    let plugin_test = "plugins/demo/tests/plugin.rs";
    std::fs::write(
        root.join(plugin_test),
        "#[test]\nfn plugin_test() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    let base = repo.commit("seed the workspace with a plugin test");
    repo.record(&[Recorded {
        path: plugin_test,
        kind: Kind::Integration,
        red_commit: &base,
    }]);
    repo.commit("test: record the plugin test");

    let output = run_guard(&repo, &base);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.success(),
        "a recorded plugin test must not be stale:\n{stderr}"
    );
    assert!(
        !stderr.contains("test-stale"),
        "unexpected stale entry:\n{stderr}"
    );
}

#[test]
fn a_test_weakened_after_its_red_commit_is_rejected() {
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(false, \"seeded\");\n}\n",
    )
    .unwrap();
    let red = repo.commit("test: add the protected test");
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &red,
    }]);
    repo.commit("test: record keep");

    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &red,
    }]);
    repo.commit("fix: weaken the protected test");

    let output = run_guard(&repo, &base);

    assert_eq!(
        output.status.code(),
        Some(1),
        "a test rewritten after its red commit must be rejected:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-modified-after-red") && stderr.contains(KEEP),
        "the post-red violation must name the test: {stderr}"
    );
}

#[test]
fn an_integration_test_rewritten_on_a_non_marker_line_is_rejected() {
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    std::fs::write(
        repo.path().join(KEEP),
        "const EXPECTED: i32 = 1;\n#[test]\nfn keep() {\n    assert_eq!(EXPECTED, 1);\n}\n",
    )
    .unwrap();
    let red = repo.commit("test: add the protected test");
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &red,
    }]);
    repo.commit("test: record keep");

    // Integration files are test-only: changing the constant (not an
    // assert/test attribute) is still a test rewrite and needs `test-change`.
    std::fs::write(
        repo.path().join(KEEP),
        "const EXPECTED: i32 = 2;\n#[test]\nfn keep() {\n    assert_eq!(EXPECTED, 2);\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &red,
    }]);
    repo.commit("fix: change the constant");

    let output = run_guard(&repo, &base);

    assert_eq!(
        output.status.code(),
        Some(1),
        "an integration test rewrite must be rejected even without a marker line:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("test-modified-after-red"));
}

#[test]
fn a_test_change_commit_after_the_red_commit_is_allowed() {
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(false, \"seeded\");\n}\n",
    )
    .unwrap();
    let red = repo.commit("test: add the protected test");
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &red,
    }]);
    repo.commit("test: record keep");

    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &red,
    }]);
    repo.commit("fix: correct the protected test (test-change)");

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "a `test-change` commit may rewrite a test after its red commit:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_test_untouched_after_its_red_commit_passes() {
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(false, \"seeded\");\n}\n",
    )
    .unwrap();
    let red = repo.commit("test: add the protected test");
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &red,
    }]);
    repo.commit("test: record keep");

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "the red commit and later non-touching commits must not fail:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_unit_test_implementation_commit_is_allowed() {
    // A unit test shares its file with the implementation, so the commit after
    // the red commit is normally the implementation. R25 does not apply to it.
    let path = "crates/demo/src/x.rs";
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    std::fs::write(
        repo.path().join(path),
        "pub fn value() -> i32 {\n    0\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn value_is_one() {\n        assert_eq!(super::value(), 1);\n    }\n}\n",
    )
    .unwrap();
    let red = repo.commit("test: add the failing unit test");
    repo.record(&[Recorded {
        path,
        kind: Kind::Unit,
        red_commit: &red,
    }]);
    repo.commit("test: record the unit test");

    std::fs::write(
        repo.path().join(path),
        "pub fn value() -> i32 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn value_is_one() {\n        assert_eq!(super::value(), 1);\n    }\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path,
        kind: Kind::Unit,
        red_commit: &red,
    }]);
    repo.commit("feat: implement value");

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "an implementation commit for a co-located unit test must be allowed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_unit_test_weakened_after_its_red_commit_is_rejected() {
    let path = "crates/demo/src/x.rs";
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    std::fs::write(
        repo.path().join(path),
        "pub fn value() -> i32 {\n    0\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn value_is_one() {\n        assert_eq!(super::value(), 1);\n    }\n}\n",
    )
    .unwrap();
    let red = repo.commit("test: add the failing unit test");
    repo.record(&[Recorded {
        path,
        kind: Kind::Unit,
        red_commit: &red,
    }]);
    repo.commit("test: record the unit test");

    // The implementation changes, but the assertion is weakened in the same
    // commit. The changed lines carry test code, so `test-change` is required.
    std::fs::write(
        repo.path().join(path),
        "pub fn value() -> i32 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn value_is_one() {\n        assert!(true);\n    }\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path,
        kind: Kind::Unit,
        red_commit: &red,
    }]);
    repo.commit("fix: weaken the unit test");

    let output = run_guard(&repo, &base);

    assert_eq!(
        output.status.code(),
        Some(1),
        "a weakened unit test must be rejected:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-modified-after-red") && stderr.contains(path),
        "the post-red violation must name the unit test: {stderr}"
    );
}

#[test]
fn a_unit_test_change_commit_after_its_red_commit_is_allowed() {
    let path = "crates/demo/src/x.rs";
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    std::fs::write(
        repo.path().join(path),
        "pub fn value() -> i32 {\n    0\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn value_is_one() {\n        assert_eq!(super::value(), 1);\n    }\n}\n",
    )
    .unwrap();
    let red = repo.commit("test: add the failing unit test");
    repo.record(&[Recorded {
        path,
        kind: Kind::Unit,
        red_commit: &red,
    }]);
    repo.commit("test: record the unit test");

    std::fs::write(
        repo.path().join(path),
        "pub fn value() -> i32 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn value_is_one() {\n        assert!(true);\n    }\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path,
        kind: Kind::Unit,
        red_commit: &red,
    }]);
    repo.commit("fix: correct the unit test (test-change)");

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "a `test-change` commit may rewrite a unit test:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_new_conformance_harness_file_is_not_unrecorded() {
    // `manifest::discover` excludes the harness; the guard must agree, or a
    // new harness scenario becomes permanently unrecordable.
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    std::fs::create_dir_all(repo.path().join("crates/fastform-conformance/src")).unwrap();
    std::fs::write(
        repo.path().join("crates/fastform-conformance/Cargo.toml"),
        "[package]\nname = \"fastform-conformance\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(
        repo.path()
            .join("crates/fastform-conformance/src/scenario.rs"),
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn scenario() {}\n}\n",
    )
    .unwrap();
    repo.commit("test: add a harness scenario");

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "the conformance harness is tooling and must not be recorded:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_non_ancestor_red_commit_is_rejected() {
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    let body = "#[test]\nfn keep() {\n    assert!(false, \"seeded\");\n}\n";
    std::fs::write(repo.path().join(KEEP), body).unwrap();
    let red = repo.commit("test: add the protected test");

    // Record the red commit on a side branch that does not contain it. The
    // `test-change` marker would satisfy the range check, so only the missing
    // ancestry can reject this.
    git(repo.path(), &["checkout", "-q", "-b", "side", &base]);
    std::fs::create_dir_all(repo.path().join("crates/demo/tests")).unwrap();
    std::fs::write(repo.path().join(KEEP), body).unwrap();
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &red,
    }]);
    repo.commit("test: record keep on a side branch (test-change)");

    let output = run_guard(&repo, &base);

    assert_eq!(
        output.status.code(),
        Some(1),
        "a non-ancestor red_commit must fail closed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-red-ancestor") && stderr.contains(KEEP),
        "the violation must name the red-commit ancestry: {stderr}"
    );
}

#[test]
fn legacy_test_without_an_entry_is_allowed() {
    // The base manifest exists but does not cover a test that already existed
    // there. M0 does not invent red evidence for pre-mechanism tests.
    let repo = Repo::plain();
    std::fs::write(
        repo.path().join("crates/demo/tests/legacy.rs"),
        "#[test]\nfn legacy() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    let base = repo.commit("seed an unrecorded legacy test");

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "a test that predates the manifest must not be forced into it:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn bootstrap_without_a_base_manifest_allows_new_tests() {
    // `main` predates the manifest: M0 bootstraps the mechanism with an empty
    // manifest, so the first comparison cannot demand recording.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("crates/demo/src")).unwrap();
    std::fs::create_dir_all(root.join("crates/demo/tests")).unwrap();
    std::fs::create_dir_all(root.join(".config")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("crates/demo/Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(root.join("crates/demo/src/lib.rs"), "").unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    let base = commit_all(root, "seed before the manifest existed");
    std::fs::write(
        root.join("crates/demo/tests/new.rs"),
        "#[test]\nfn new_test() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    std::fs::write(root.join(".config/test-manifest.toml"), "version = 1\n").unwrap();
    commit_all(root, "test: add a first test");

    let output = xtask()
        .args(["test-diff-guard", "--base", &base, "--root"])
        .arg(root)
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "the bootstrap comparison must not require recording:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn unrecorded_new_test_is_rejected() {
    let repo = Repo::plain();
    let base = repo.commit("seed the workspace");
    std::fs::write(
        repo.path().join("crates/demo/tests/new.rs"),
        "#[test]\nfn new_test() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    repo.commit("test: add unrecorded test");

    let output = run_guard(&repo, &base);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-unrecorded") && stderr.contains("crates/demo/tests/new.rs"),
        "a new test missing from the manifest must be rejected: {stderr}"
    );
}

#[test]
fn modified_test_is_rejected() {
    let (repo, base) = Repo::with_recorded_test();
    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(false);\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &base,
    }]);
    repo.commit("fix: weaken the protected test");

    let output = run_guard(&repo, &base);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-modified") && stderr.contains(KEEP),
        "a modified reviewed test must be rejected: {stderr}"
    );
}

#[test]
fn dirty_working_tree_does_not_influence_the_guard() {
    let (repo, base) = Repo::with_recorded_test();
    // Both the test and the manifest are weakened, but neither is committed.
    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(false);\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &base,
    }]);

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "the guard must judge HEAD, not the dirty working tree:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn untracked_test_in_the_working_tree_is_ignored() {
    let (repo, base) = Repo::with_recorded_test();
    std::fs::write(
        repo.path().join("crates/demo/tests/dirty.rs"),
        "#[test]\nfn dirty() {\n    assert!(true);\n}\n",
    )
    .unwrap();

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "an untracked test is not part of the guarded commit:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn head_modification_is_rejected_even_when_the_working_tree_is_reverted() {
    let (repo, base) = Repo::with_recorded_test();
    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(false);\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &base,
    }]);
    repo.commit("fix: weaken the protected test");

    // Put the working tree back to the base contents; HEAD still holds the
    // weakening and must decide the verdict.
    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &base,
    }]);

    let output = run_guard(&repo, &base);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-modified") && stderr.contains(KEEP),
        "a committed weakening must not be hidden by a clean working tree: {stderr}"
    );
}

#[test]
fn test_change_message_allows_modification() {
    let (repo, base) = Repo::with_recorded_test();
    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(false);\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &base,
    }]);
    repo.commit("fix: correct keep (test-change)");

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "an explicit `test-change` commit may modify a reviewed test:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn deleted_test_is_rejected() {
    let (repo, base) = Repo::with_recorded_test();
    std::fs::remove_file(repo.path().join(KEEP)).unwrap();
    repo.record(&[]);
    repo.commit("chore: delete the protected test");

    let output = run_guard(&repo, &base);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-deleted") && stderr.contains(KEEP),
        "a deleted reviewed test must be rejected: {stderr}"
    );
}

#[test]
fn unavailable_base_is_a_violation() {
    let repo = Repo::plain_on("trunk");
    repo.commit("seed the workspace");

    let output = run_guard(&repo, "main");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("main") && stderr.contains("revision"),
        "an unavailable base must fail closed, not pass: {stderr}"
    );
}

#[test]
fn a_not_applicable_contract_test_is_still_protected() {
    // The exemption waives red evidence, not immutability: once reviewed, a
    // contract test must not change without a `test-change` commit.
    let path = "crates/fastform-api/tests/size_contract.rs";
    let repo = Repo::plain();
    std::fs::create_dir_all(repo.path().join("crates/fastform-api/src")).unwrap();
    std::fs::write(
        repo.path().join("crates/fastform-api/Cargo.toml"),
        "[package]\nname = \"fastform-api\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(repo.path().join("crates/fastform-api/src/lib.rs"), "").unwrap();
    std::fs::create_dir_all(repo.path().join("crates/fastform-api/tests")).unwrap();
    std::fs::write(
        repo.path().join(path),
        "#[test]\nfn size_of_contract() {\n    assert_eq!(core::mem::size_of::<u64>(), 8);\n}\n",
    )
    .unwrap();
    repo.commit("test: add the greenfield contract test");
    record_contract(&repo, path);
    let base = repo.commit("test: record the contract test");

    std::fs::write(
        repo.path().join(path),
        "#[test]\nfn size_of_contract() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    record_contract(&repo, path);
    repo.commit("fix: weaken the contract test");

    let output = run_guard(&repo, &base);

    assert_eq!(
        output.status.code(),
        Some(1),
        "a rewritten contract test must be rejected:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("test-modified") && stderr.contains(path),
        "the guard must protect a not-applicable entry: {stderr}"
    );
}

/// A tooling test the fixtures can modify or delete.
const TOOLING: &str = "xtask/tests/seed.rs";

/// A repository whose base commit contains one `xtask/tests` seed.
fn tooling_repo() -> (Repo, String) {
    let repo = Repo::plain();
    let dir = repo.path().join("xtask/tests");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("seed.rs"),
        "#[test]\nfn seed() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    let base = repo.commit("seed the tooling test");
    (repo, base)
}

#[test]
fn deleting_a_tooling_seed_is_rejected() {
    let (repo, base) = tooling_repo();
    std::fs::remove_file(repo.path().join(TOOLING)).unwrap();
    repo.commit("remove the tooling seed");

    let output = run_guard(&repo, &base);

    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("tooling-test-deleted") && stderr.contains(TOOLING),
        "a deleted tooling seed must be a violation: {stderr}"
    );
}

#[test]
fn weakening_a_tooling_seed_is_rejected() {
    let (repo, base) = tooling_repo();
    std::fs::write(
        repo.path().join(TOOLING),
        "#[test]\nfn seed() {\n    assert!(false, \"weakened\");\n}\n",
    )
    .unwrap();
    repo.commit("weaken the tooling seed");

    let output = run_guard(&repo, &base);

    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("tooling-test-modified") && stderr.contains(TOOLING),
        "a modified tooling seed must be a violation: {stderr}"
    );
}

#[test]
fn test_change_allows_a_tooling_edit() {
    let (repo, base) = tooling_repo();
    std::fs::write(
        repo.path().join(TOOLING),
        "#[test]\nfn seed() {\n    assert!(true);\n}\n\n#[test]\nfn extra() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    repo.commit("test-change: strengthen the tooling seed");

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "a `test-change` commit must allow the edit:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn adding_a_tooling_test_is_allowed_and_reported() {
    let (repo, base) = tooling_repo();
    std::fs::write(
        repo.path().join("xtask/tests/extra.rs"),
        "#[test]\nfn extra() {\n    assert!(true);\n}\n",
    )
    .unwrap();
    repo.commit("add a tooling seed");

    let output = run_guard(&repo, &base);

    assert!(
        output.status.success(),
        "an added tooling test must be allowed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("added tooling test") && stdout.contains("xtask/tests/extra.rs"),
        "the report must list the addition: {stdout}"
    );
}

#[test]
fn guard_is_registered_at_l2() {
    let check = CHECKS
        .iter()
        .find(|check| check.name == "test_diff_guard")
        .expect("`test_diff_guard` must be registered");
    assert_eq!(check.level, Level::L2);
}

#[test]
fn verify_wires_the_guard() {
    let (repo, base) = Repo::with_recorded_test();
    // The registry compares against `main`, so the unreviewed change must live
    // on a branch; committing it on `main` would move the baseline itself.
    git(repo.path(), &["checkout", "-q", "-b", "feature"]);
    std::fs::write(
        repo.path().join(KEEP),
        "#[test]\nfn keep() {\n    assert!(false);\n}\n",
    )
    .unwrap();
    repo.record(&[Recorded {
        path: KEEP,
        kind: Kind::Integration,
        red_commit: &base,
    }]);
    repo.commit("fix: weaken the protected test");

    xtask()
        .args(["verify", "--only", "test_diff_guard", "--root"])
        .arg(repo.path())
        .assert()
        .code(1)
        .stderr(contains("test-modified").and(contains(KEEP)));
}

/// Swift test manifest protection (`design/50 §10.6`, `plan/60` Task 5):
/// modified/deleted entries require `test-change` in the HEAD commit message;
/// new entries with assertions are allowed; a base without the Swift manifest
/// is bootstrap and skipped.
const SWIFT_MANIFEST: &str = "apps/ios/test-manifest.toml";
const SWIFT_TEST_FILE: &str = "apps/ios/Tests/DemoTests.swift";

/// Writes a Swift test file and returns its source.
fn swift_source(keep_body: &str, extra: &str) -> String {
    format!(
        "import XCTest\n@testable import FastFormDemo\n\nfinal class DemoTests: XCTestCase {{\n    func testKeep() {{\n        {keep_body}\n    }}\n{extra}}}\n"
    )
}

/// Writes a Swift test manifest with `(file, name, sha256)` entries.
fn write_swift_manifest(root: &Path, entries: &[(&str, &str, String)]) {
    std::fs::create_dir_all(root.join("apps/ios")).unwrap();
    let mut text = String::from("version = 1\n");
    for (file, name, sha) in entries {
        write!(
            text,
            "\n[[test]]\ntarget = \"FastFormDemoTests\"\nfile = \"{file}\"\nname = \"{name}\"\nsha256 = \"{sha}\"\n"
        )
        .unwrap();
    }
    std::fs::write(root.join(SWIFT_MANIFEST), text).unwrap();
}

/// SHA-256 of a trimmed Swift test body, matching `xtask ios test-guard`.
fn body_sha(body: &str) -> String {
    xtask::manifest::sha256_bytes(body.trim().as_bytes())
}

/// A throwaway workspace with one Swift test recorded at the base commit.
fn swift_repo() -> (Repo, String) {
    let repo = Repo::plain();
    let root = repo.path();
    let body = "XCTAssertTrue(true)";
    let source = swift_source(body, "");
    std::fs::create_dir_all(root.join("apps/ios/Tests")).unwrap();
    std::fs::write(root.join(SWIFT_TEST_FILE), source).unwrap();
    write_swift_manifest(root, &[(SWIFT_TEST_FILE, "testKeep", body_sha(body))]);
    let base = repo.commit("seed the Swift test manifest");
    (repo, base)
}

#[test]
#[allow(non_snake_case, reason = "named xtask test required by plan/60 Task 5")]
#[allow(
    clippy::too_many_lines,
    reason = "one named test covers every Swift manifest modification, deletion, new, weak and bootstrap case"
)]
fn testSwiftTestDiffGuardRequiresTestChange() {
    // 1. Modified entry without `test-change` is rejected.
    let (repo, base) = swift_repo();
    let new_body = "XCTAssertEqual(1, 1)";
    let new_source = swift_source(new_body, "");
    std::fs::write(repo.path().join(SWIFT_TEST_FILE), &new_source).unwrap();
    write_swift_manifest(
        repo.path(),
        &[(SWIFT_TEST_FILE, "testKeep", body_sha(new_body))],
    );
    repo.commit("fix: rewrite the Swift test");

    let output = run_guard(&repo, &base);
    assert_eq!(
        output.status.code(),
        Some(1),
        "a modified Swift entry without test-change must fail:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ios-test-modified") && stderr.contains(SWIFT_TEST_FILE),
        "the violation must name the modified Swift entry: {stderr}"
    );

    // 2. The same modification passes with `test-change` in HEAD.
    let (repo, base) = swift_repo();
    std::fs::write(repo.path().join(SWIFT_TEST_FILE), &new_source).unwrap();
    write_swift_manifest(
        repo.path(),
        &[(SWIFT_TEST_FILE, "testKeep", body_sha(new_body))],
    );
    repo.commit("fix: rewrite the Swift test (test-change)");
    let output = run_guard(&repo, &base);
    assert!(
        output.status.success(),
        "a `test-change` HEAD allows the Swift modification:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // 3. Deleted entry without `test-change` is rejected.
    let (repo, base) = swift_repo();
    std::fs::write(
        repo.path().join(SWIFT_TEST_FILE),
        swift_source("XCTAssertTrue(true)", ""),
    )
    .unwrap();
    write_swift_manifest(repo.path(), &[]);
    repo.commit("fix: drop the Swift test");
    let output = run_guard(&repo, &base);
    assert_eq!(
        output.status.code(),
        Some(1),
        "a deleted Swift entry without test-change must fail:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ios-test-deleted") && stderr.contains(SWIFT_TEST_FILE),
        "the violation must name the deleted Swift entry: {stderr}"
    );

    // 4. New entry with an assertion is allowed without `test-change`.
    let (repo, base) = swift_repo();
    let extra = "\n    func testAdded() {\n        XCTAssertEqual(2, 2)\n    }\n";
    std::fs::write(
        repo.path().join(SWIFT_TEST_FILE),
        swift_source("XCTAssertTrue(true)", extra),
    )
    .unwrap();
    write_swift_manifest(
        repo.path(),
        &[
            (SWIFT_TEST_FILE, "testKeep", body_sha("XCTAssertTrue(true)")),
            (
                SWIFT_TEST_FILE,
                "testAdded",
                body_sha("XCTAssertEqual(2, 2)"),
            ),
        ],
    );
    repo.commit("test: add a Swift test");
    let output = run_guard(&repo, &base);
    assert!(
        output.status.success(),
        "a new asserted Swift entry is allowed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // 5. New entry without an assertion is rejected.
    let (repo, base) = swift_repo();
    let weak_extra = "\n    func testWeak() {\n        _ = 1 + 1\n    }\n";
    std::fs::write(
        repo.path().join(SWIFT_TEST_FILE),
        swift_source("XCTAssertTrue(true)", weak_extra),
    )
    .unwrap();
    write_swift_manifest(
        repo.path(),
        &[
            (SWIFT_TEST_FILE, "testKeep", body_sha("XCTAssertTrue(true)")),
            (SWIFT_TEST_FILE, "testWeak", body_sha("_ = 1 + 1")),
        ],
    );
    repo.commit("test: add an unasserted Swift test");
    let output = run_guard(&repo, &base);
    assert_eq!(
        output.status.code(),
        Some(1),
        "a new Swift entry without assertion must fail:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ios-test-weak") && stderr.contains("testWeak"),
        "the violation must name the weak Swift entry: {stderr}"
    );

    // 6. Bootstrap: base without the Swift manifest is skipped.
    let repo = Repo::plain();
    std::fs::create_dir_all(repo.path().join("apps/ios/Tests")).unwrap();
    std::fs::write(
        repo.path().join(SWIFT_TEST_FILE),
        swift_source("XCTAssertTrue(true)", ""),
    )
    .unwrap();
    let base = repo.commit("seed without a Swift manifest");
    let new_body = "XCTAssertEqual(3, 3)";
    std::fs::write(
        repo.path().join(SWIFT_TEST_FILE),
        swift_source(new_body, ""),
    )
    .unwrap();
    write_swift_manifest(
        repo.path(),
        &[(SWIFT_TEST_FILE, "testKeep", body_sha(new_body))],
    );
    repo.commit("test: introduce the Swift manifest");
    let output = run_guard(&repo, &base);
    assert!(
        output.status.success(),
        "a base without the Swift manifest must bootstrap-skip:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
