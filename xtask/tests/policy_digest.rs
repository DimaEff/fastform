//! `policy_digest`: the gate's own configuration is pinned and re-pinning is
//! a deliberate, human, `gate-change` commit.

use std::path::Path;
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

/// Commits everything with a fixed identity and returns the new HEAD.
fn commit_all(root: &Path, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(
        root,
        &[
            "-c",
            "user.name=policy test",
            "-c",
            "user.email=policy@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            message,
        ],
    );
    git(root, &["rev-parse", "HEAD"])
}

/// A throwaway repository with a pinned policy digest.
struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    /// Creates the protected files, commits them, pins the digest, and
    /// commits the pin with the required marker.
    fn pinned() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("xtask")).unwrap();
        std::fs::create_dir_all(root.join(".config")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[workspace]\nresolver = \"3\"\n").unwrap();
        std::fs::write(
            root.join("xtask/Cargo.toml"),
            "[package]\nname = \"xtask\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".config/nextest.toml"),
            "[profile.default]\nslow-timeout = { period = \"30s\" }\n",
        )
        .unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        commit_all(root, "seed the gate");

        let write = doctor(root, &["--write-policy"]);
        assert!(
            write.status.success(),
            "pinning the digest failed:\n{}",
            String::from_utf8_lossy(&write.stderr)
        );
        commit_all(root, "gate-change: pin the policy digest");
        Self { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn doctor(&self) -> Output {
        doctor(self.path(), &[])
    }
}

/// Runs `xtask doctor --root <root>` with extra arguments.
fn doctor(root: &Path, extra: &[&str]) -> Output {
    xtask()
        .arg("doctor")
        .arg("--root")
        .arg(root)
        .args(extra)
        .env_remove("CI")
        .output()
        .unwrap()
}

#[test]
fn changing_a_protected_file_is_a_violation() {
    let repo = Repo::pinned();
    std::fs::write(
        repo.path().join("Cargo.toml"),
        "[workspace]\nresolver = \"3\"\n# weakened\n",
    )
    .unwrap();

    let output = repo.doctor();

    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("policy-digest"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn write_policy_re_pins_and_then_passes() {
    let repo = Repo::pinned();
    let before = std::fs::read_to_string(repo.path().join(".config/policy.blake3")).unwrap();
    std::fs::write(
        repo.path().join("xtask/Cargo.toml"),
        "[package]\nname = \"xtask\"\nversion = \"0.2.0\"\n",
    )
    .unwrap();

    let write = repo.doctor();
    assert_eq!(
        write.status.code(),
        Some(1),
        "the stale digest must fail first"
    );
    let write = doctor(repo.path(), &["--write-policy"]);
    assert!(
        write.status.success(),
        "{}",
        String::from_utf8_lossy(&write.stderr)
    );
    let after = std::fs::read_to_string(repo.path().join(".config/policy.blake3")).unwrap();
    assert_ne!(before, after, "the digest must change");

    let check = repo.doctor();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    assert!(String::from_utf8_lossy(&check.stdout).contains("policy: ok"));
}

#[test]
fn write_policy_refuses_ci() {
    let repo = Repo::pinned();
    std::fs::write(
        repo.path().join("Cargo.toml"),
        "[workspace]\nresolver = \"3\"\n# changed\n",
    )
    .unwrap();

    let output = xtask()
        .arg("doctor")
        .arg("--root")
        .arg(repo.path())
        .arg("--write-policy")
        .env("CI", "true")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("CI=true"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn re_pinning_without_gate_change_is_rejected() {
    let repo = Repo::pinned();
    std::fs::write(
        repo.path().join("Cargo.toml"),
        "[workspace]\nresolver = \"3\"\n# new policy\n",
    )
    .unwrap();
    let write = doctor(repo.path(), &["--write-policy"]);
    assert!(write.status.success());
    commit_all(repo.path(), "policy: update the digest");

    let rejected = repo.doctor();
    assert_eq!(rejected.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("gate-change"),
        "{}",
        String::from_utf8_lossy(&rejected.stderr)
    );

    commit_all(repo.path(), "gate-change: acknowledge the policy update");
    let accepted = repo.doctor();
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
}

#[test]
fn mutable_manifests_are_outside_the_digest_and_hooks_are_inside() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mutable = [
        (".config/test-manifest.toml", "version = 1\n"),
        ("golden/manifest.blake3", "golden digest\n"),
        ("tasks/index.md", "# tasks\n"),
    ];
    for (path, contents) in [
        ("Cargo.toml", "[workspace]\nresolver = \"3\"\n"),
        ("xtask/Cargo.toml", "[package]\nname = \"xtask\"\n"),
        (".config/nextest.toml", "[profile.default]\n"),
        (".config/tool-versions.toml", "[tools]\n"),
        (".config/supply-chain.toml", "[policy]\n"),
        (".config/policy.blake3", "self\n"),
        (".githooks/pre-push", "#!/bin/sh\n"),
    ]
    .into_iter()
    .chain(mutable)
    {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    let before = xtask::checks::policy_digest::current_digest(root).unwrap();

    // Ordinary reviewed work moves these files, not the policy digest.
    for (path, contents) in mutable {
        std::fs::write(root.join(path), format!("{contents}# moved\n")).unwrap();
    }
    assert_eq!(
        xtask::checks::policy_digest::current_digest(root).unwrap(),
        before,
        "mutable manifests must not be part of the policy digest"
    );

    // Hooks are gate inputs: editing one must move the digest.
    std::fs::write(
        root.join(".githooks/pre-push"),
        "#!/bin/sh\nexec mise run ci\n",
    )
    .unwrap();
    assert_ne!(
        xtask::checks::policy_digest::current_digest(root).unwrap(),
        before,
        "`.githooks/**` must be part of the policy digest"
    );

    // So are the two individual `.config` policy files.
    let after_hook = xtask::checks::policy_digest::current_digest(root).unwrap();
    std::fs::write(
        root.join(".config/supply-chain.toml"),
        "[policy]\nstrict = true\n",
    )
    .unwrap();
    assert_ne!(
        xtask::checks::policy_digest::current_digest(root).unwrap(),
        after_hook,
        "`.config/supply-chain.toml` must be part of the policy digest"
    );
}

#[test]
fn policy_digest_is_registered_at_l2() {
    let check = xtask::checks::CHECKS
        .iter()
        .find(|check| check.name == "policy_digest")
        .expect("`policy_digest` must be registered");
    assert_eq!(check.level, xtask::checks::Level::L2);
}
