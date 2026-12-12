//! `AGENTS.md` path map: every referenced repository path must exist.

use std::path::Path;

use xtask::checks::agents;

#[test]
fn missing_referenced_path_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join("AGENTS.md"),
        "Read `design/44-missing.md` first.\n",
    )
    .unwrap();

    let violations = agents::check(dir.path());

    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].rule, "agents");
    assert!(
        violations[0]
            .path
            .to_string_lossy()
            .contains("design/44-missing.md"),
        "{violations:?}"
    );
}

#[test]
fn existing_paths_and_commands_pass() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::create_dir(dir.path().join("design")).unwrap();
    std::fs::write(dir.path().join("design/44.md"), "# standard\n").unwrap();
    std::fs::write(
        dir.path().join("AGENTS.md"),
        "Read `design/44.md`, run `mise run verify`, see https://example.com/a.\n",
    )
    .unwrap();

    assert!(agents::check(dir.path()).is_empty());
}

#[test]
fn non_git_fixture_without_agents_md_is_a_no_op() {
    let dir = tempfile::tempdir().unwrap();

    assert!(agents::check(dir.path()).is_empty());
}

#[test]
fn repository_without_agents_md_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();

    let violations = agents::check(dir.path());

    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].rule, "agents");
}

#[test]
fn fenced_code_blocks_are_not_scanned() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join("AGENTS.md"),
        "```\ncat design/missing.md\n```\n",
    )
    .unwrap();

    assert!(agents::check(dir.path()).is_empty());
}

#[test]
fn real_agents_md_is_valid() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives inside the workspace");

    let violations = agents::check(root);

    assert!(violations.is_empty(), "{violations:?}");
}
