//! `xtask red-check`: a test must fail on the revision named by `--parent`,
//! and the JSON evidence must carry the fields the manifest records.
//!
//! Every fixture is a real, throwaway git repository: `git worktree add`
//! refuses to run outside a repository, and the command's contract is about
//! git revisions, not just a source tree.

use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Output};

use assert_cmd::Command;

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
fn commit_all(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(
        root,
        &[
            "-c",
            "user.name=red-check test",
            "-c",
            "user.email=red-check@example.com",
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
}

/// One throwaway repository with a single integration test file.
struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    /// Builds a minimal crate whose `tests/red.rs` contains `body`.
    fn with_test(body: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("tests")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"red-check-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::write(root.join("src/lib.rs"), "").unwrap();
        std::fs::write(root.join("tests/red.rs"), body).unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        commit_all(root, "seed red-check fixture");
        Fixture { dir }
    }

    /// Builds a minimal crate whose unit tests live in `src/lib.rs`.
    fn with_unit_test(body: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"red-check-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::write(root.join("src/lib.rs"), body).unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        commit_all(root, "seed red-check fixture");
        Fixture { dir }
    }

    /// Builds a crate with a `src/lib.rs` test and a sibling `src/a.rs` test,
    /// each of which can be made to fail independently.
    fn with_root_and_module(root_fails: bool, module_fails: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"red-check-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        let root_test = if root_fails {
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn root_fails() {\n        assert!(false, \"seeded at root\");\n    }\n}\n"
        } else {
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn root_passes() {\n        assert!(true);\n    }\n}\n"
        };
        std::fs::write(root.join("src/lib.rs"), format!("mod a;\n{root_test}")).unwrap();
        let module_test = if module_fails {
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a_fails() {\n        assert!(false, \"seeded in a\");\n    }\n}\n"
        } else {
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a_passes() {\n        assert!(true);\n    }\n}\n"
        };
        std::fs::write(root.join("src/a.rs"), module_test).unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        commit_all(root, "seed red-check fixture");
        Fixture { dir }
    }

    /// Builds a crate with two unit-test modules: `a` fails, `b` passes.
    fn with_failing_module_a() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"red-check-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::write(root.join("src/lib.rs"), "mod a;\nmod b;\n").unwrap();
        std::fs::write(
            root.join("src/a.rs"),
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a_fails() {\n        assert!(false, \"seeded in a\");\n    }\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("src/b.rs"),
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn b_passes() {\n        assert!(true);\n    }\n}\n",
        )
        .unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        commit_all(root, "seed red-check fixture");
        Fixture { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn evidence_path(&self) -> PathBuf {
        self.dir.path().join("red-evidence.json")
    }
}

/// Runs `xtask red-check` for the fixture and returns the whole output.
fn run_red_check(fixture: &Fixture, test: &str, parent: &str) -> Output {
    xtask()
        .args(["red-check", "--test", test, "--parent", parent, "--out"])
        .arg(fixture.evidence_path())
        .arg("--root")
        .arg(fixture.path())
        .output()
        .unwrap()
}

/// Reads and parses the evidence JSON the command wrote.
fn evidence(fixture: &Fixture) -> serde_json::Value {
    let text = std::fs::read_to_string(fixture.evidence_path()).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// True when `text` is exactly 64 lowercase hexadecimal characters.
fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// True when `text` is a full git commit hash.
fn is_commit_sha(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[test]
fn passing_on_parent_is_rejected() {
    let fixture = Fixture::with_test("#[test]\nfn red() {\n    assert!(true);\n}\n");

    let output = run_red_check(&fixture, "tests/red.rs", "HEAD");

    assert!(
        !output.status.success(),
        "a test that passes on the parent must be rejected:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("passed on the parent"),
        "the rejection must name the reason: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let evidence = evidence(&fixture);
    assert_eq!(evidence["accepted"], false);
    assert_eq!(evidence["exit_code"], 0);
    assert!(
        evidence["reason"]
            .as_str()
            .unwrap()
            .contains("passed on the parent")
    );
}

#[test]
fn failing_on_parent_is_accepted() {
    let fixture = Fixture::with_test("#[test]\nfn red() {\n    assert!(false, \"seeded\");\n}\n");
    let parent_sha = git(fixture.path(), &["rev-parse", "HEAD"]);

    let output = run_red_check(&fixture, "tests/red.rs", "HEAD");

    assert!(
        output.status.success(),
        "a test that fails on the parent must be accepted:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let evidence = evidence(&fixture);
    assert_eq!(evidence["accepted"], true);
    assert_eq!(evidence["test"], "tests/red.rs");
    assert_eq!(evidence["parent_sha"], parent_sha.as_str());
    assert_eq!(evidence["exit_code"], 100);
    assert_eq!(
        evidence["command"],
        "cargo nextest run -p red-check-fixture --test red"
    );
    assert!(
        evidence["assertion"]
            .as_str()
            .unwrap()
            .contains("red-check-fixture::red"),
        "the failing test id must be recorded: {}",
        evidence["assertion"]
    );
    assert!(
        is_sha256(evidence["stderr_sha256"].as_str().unwrap()),
        "stderr_sha256 must be a SHA-256: {}",
        evidence["stderr_sha256"]
    );
    assert!(
        !evidence["toolchain"].as_str().unwrap().is_empty(),
        "the toolchain version must be recorded"
    );
    assert!(
        is_commit_sha(evidence["parent_sha"].as_str().unwrap()),
        "parent_sha must be a full commit hash: {}",
        evidence["parent_sha"]
    );
}

#[test]
fn unit_test_failing_on_parent_is_accepted() {
    let fixture = Fixture::with_unit_test(
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn red() {\n        assert!(false, \"seeded\");\n    }\n}\n",
    );

    let output = run_red_check(&fixture, "src/lib.rs", "HEAD");

    assert!(
        output.status.success(),
        "a failing unit test must be accepted:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let evidence = evidence(&fixture);
    assert_eq!(evidence["accepted"], true);
    assert_eq!(
        evidence["command"],
        "cargo nextest run -p red-check-fixture --lib"
    );
    assert!(
        evidence["assertion"]
            .as_str()
            .unwrap()
            .contains("red-check-fixture tests::red"),
        "the library target must be named: {}",
        evidence["assertion"]
    );
}

#[test]
fn unit_failure_in_the_selected_module_is_accepted() {
    let fixture = Fixture::with_failing_module_a();

    let output = run_red_check(&fixture, "src/a.rs", "HEAD");

    assert!(
        output.status.success(),
        "`src/a.rs` owns the failing test:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let evidence = evidence(&fixture);
    assert_eq!(evidence["accepted"], true);
    assert!(
        evidence["assertion"]
            .as_str()
            .unwrap()
            .contains("a::tests::a_fails"),
        "the selected module's test must be recorded: {}",
        evidence["assertion"]
    );
}

#[test]
fn unit_failure_in_another_module_is_rejected() {
    let fixture = Fixture::with_failing_module_a();

    let output = run_red_check(&fixture, "src/b.rs", "HEAD");

    assert_eq!(
        output.status.code(),
        Some(1),
        "a failure in `a` is not evidence for `b`:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("matching test failure"),
        "the rejection must say no selected failure matched: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let evidence = evidence(&fixture);
    assert_eq!(evidence["accepted"], false);
    assert_eq!(evidence["assertion"], "");
}

#[test]
fn root_selector_accepts_only_the_root_failure() {
    // Both `src/lib.rs` and `src/a.rs` fail. The root file owns only its own
    // test, so the recorded assertion must not be `a`'s failure.
    let fixture = Fixture::with_root_and_module(true, true);

    let output = run_red_check(&fixture, "src/lib.rs", "HEAD");

    assert!(
        output.status.success(),
        "the root test itself failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let evidence = evidence(&fixture);
    assert_eq!(evidence["accepted"], true);
    let assertion = evidence["assertion"].as_str().unwrap();
    assert!(
        assertion.contains("tests::root_fails"),
        "the root failure must be recorded: {assertion}"
    );
    assert!(
        !assertion.contains("a::"),
        "a sibling module's failure is not root evidence: {assertion}"
    );
}

#[test]
fn root_selector_rejects_a_sibling_module_failure() {
    // Force the sibling `src/a.rs` failure while the root test passes.
    let fixture = Fixture::with_root_and_module(false, true);

    let output = run_red_check(&fixture, "src/lib.rs", "HEAD");

    assert_eq!(
        output.status.code(),
        Some(1),
        "`src/lib.rs` must not accept `src/a.rs`'s failure:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("matching test failure"),
        "the rejection must say no selected failure matched: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let evidence = evidence(&fixture);
    assert_eq!(evidence["accepted"], false);
    assert_eq!(evidence["assertion"], "");
}

#[test]
fn compile_error_is_not_red_evidence() {
    let fixture = Fixture::with_test("#[test]\nfn red() {\n    let value: u32 = \"nope\";\n}\n");

    let output = run_red_check(&fixture, "tests/red.rs", "HEAD");

    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("compile"),
        "a compile error must be rejected as the wrong kind of failure: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let evidence = evidence(&fixture);
    assert_eq!(evidence["accepted"], false);
    assert_eq!(evidence["exit_code"], 101);
    assert!(
        evidence["reason"].as_str().unwrap().contains("compile"),
        "the evidence must explain the rejection: {}",
        evidence["reason"]
    );
}

#[test]
fn missing_test_file_is_rejected_with_evidence() {
    let fixture = Fixture::with_test("#[test]\nfn red() {\n    assert!(false);\n}\n");

    let output = run_red_check(&fixture, "tests/missing.rs", "HEAD");

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("tests/missing.rs") && stderr.contains("does not exist"),
        "the rejection must name the missing file: {stderr}"
    );

    let evidence = evidence(&fixture);
    assert_eq!(evidence["accepted"], false);
}

#[test]
fn unknown_parent_is_rejected_with_evidence() {
    let fixture = Fixture::with_test("#[test]\nfn red() {\n    assert!(false);\n}\n");

    let output = run_red_check(&fixture, "tests/red.rs", "no-such-revision");

    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("no-such-revision"),
        "the rejection must name the bad revision: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let evidence = evidence(&fixture);
    assert_eq!(evidence["accepted"], false);
    assert_eq!(evidence["parent_sha"], "");
}

#[test]
fn worktree_is_removed_after_the_run() {
    let fixture = Fixture::with_test("#[test]\nfn red() {\n    assert!(false, \"seeded\");\n}\n");

    let output = run_red_check(&fixture, "tests/red.rs", "HEAD");
    assert!(output.status.success());

    let worktrees = git(fixture.path(), &["worktree", "list", "--porcelain"]);
    let entries = worktrees
        .lines()
        .filter(|line| line.starts_with("worktree "))
        .count();
    assert_eq!(
        entries, 1,
        "the temporary worktree must be removed, git reports:\n{worktrees}"
    );
}
