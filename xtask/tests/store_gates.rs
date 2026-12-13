//! M3 store landing gates (`design/47-store-generations.md` §10.6–§10.7).
//!
//! These are repository-level gates, not unit tests of one function: they read
//! the real CSVs, the real manifests, and the real dependency graph, so a
//! change that quietly drops a suite, weakens a feature boundary, or reports a
//! failed run as green is caught by the same command a reviewer runs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use assert_cmd::Command;
use predicates::prelude::PredicateBooleanExt;
use predicates::str::contains;
use xtask::manifest::{MANIFEST_PATH, Manifest, discover};

/// Repository root: the parent of the `xtask` package this test belongs to.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask is directly under the repository root")
        .to_path_buf()
}

/// Returns a command for the compiled `xtask` binary.
fn xtask() -> Command {
    Command::cargo_bin("xtask").unwrap()
}

/// Reads a repository-relative text file.
fn read(path: &str) -> String {
    std::fs::read_to_string(root().join(path)).unwrap_or_else(|_| panic!("read {path}"))
}

/// Reads and parses a repository-relative TOML file.
fn read_toml(path: &str) -> toml::Value {
    toml::from_str(&read(path)).unwrap_or_else(|error| panic!("parse {path}: {error}"))
}

/// Every `reports/store/<prefix>_*.csv` file, sorted by name.
fn store_csvs(prefix: &str) -> Vec<PathBuf> {
    let directory = root().join("reports/store");
    let mut files = std::fs::read_dir(&directory)
        .unwrap_or_else(|_| panic!("read {}", directory.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"))
                && path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| stem.starts_with(&format!("{prefix}_")))
        })
        .collect::<Vec<_>>();
    files.sort();
    files
}

/// One parsed CSV table: header plus rows keyed by column name.
struct Csv {
    header: String,
    rows: Vec<BTreeMap<String, String>>,
}

impl Csv {
    fn parse(path: &Path) -> Self {
        let text =
            std::fs::read_to_string(path).unwrap_or_else(|_| panic!("read {}", path.display()));
        let mut lines = text.lines();
        let header = lines.next().unwrap_or_default().to_owned();
        let columns = header.split(',').map(str::to_owned).collect::<Vec<_>>();
        let mut rows = Vec::new();
        for (index, line) in lines.enumerate() {
            if line.is_empty() {
                continue;
            }
            let fields = line.split(',').collect::<Vec<_>>();
            assert_eq!(
                fields.len(),
                columns.len(),
                "{}:{}: expected {} fields, got {}",
                path.display(),
                index + 2,
                columns.len(),
                fields.len()
            );
            rows.push(
                columns
                    .iter()
                    .cloned()
                    .zip(fields.iter().map(|field| (*field).to_owned()))
                    .collect(),
            );
        }
        Self { header, rows }
    }

    fn column(&self, name: &str) -> Vec<String> {
        self.rows
            .iter()
            .map(|row| row.get(name).cloned().unwrap_or_default())
            .collect()
    }
}

/// Writes a file, creating its parent directories.
fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, contents).unwrap();
}

/// A git repository with one empty commit, so `rev-parse HEAD` resolves.
fn init_repo(dir: &Path) {
    let git = |args: &[&str]| {
        let status = StdCommand::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed in {}", dir.display());
    };
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=store gates",
        "-c",
        "user.email=store@example.com",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "seed",
    ]);
}

/// Two passing suites: one integration target and the library.
const PASSING_EVENTS: &str = concat!(
    r#"{"type":"suite","event":"started","test_count":2,"nextest":{"crate":"fastform-store","test_binary":"boot","kind":"test"}}"#,
    "\n",
    r#"{"type":"test","event":"started","name":"fastform-store::boot first"}"#,
    "\n",
    r#"{"type":"test","event":"ok","name":"fastform-store::boot first","exec_time":0.1}"#,
    "\n",
    r#"{"type":"test","event":"started","name":"fastform-store::boot second"}"#,
    "\n",
    r#"{"type":"test","event":"ok","name":"fastform-store::boot second","exec_time":0.1}"#,
    "\n",
    r#"{"type":"suite","event":"ok","passed":2,"failed":0,"ignored":0,"measured":0,"filtered_out":0,"exec_time":0.1,"nextest":{"crate":"fastform-store","test_binary":"boot","kind":"test"}}"#,
    "\n",
    r#"{"type":"suite","event":"started","test_count":1,"nextest":{"crate":"fastform-store","test_binary":"fastform_store","kind":"lib"}}"#,
    "\n",
    r#"{"type":"test","event":"started","name":"fastform-store::fastform_store$hash roundtrip"}"#,
    "\n",
    r#"{"type":"test","event":"ok","name":"fastform-store::fastform_store$hash roundtrip","exec_time":0.1}"#,
    "\n",
    r#"{"type":"suite","event":"ok","passed":1,"failed":0,"ignored":0,"measured":0,"filtered_out":0,"exec_time":0.1,"nextest":{"crate":"fastform-store","test_binary":"fastform_store","kind":"lib"}}"#,
    "\n",
);

/// One suite with a failing test.
const FAILING_EVENTS: &str = concat!(
    r#"{"type":"suite","event":"started","test_count":1,"nextest":{"crate":"fastform-store","test_binary":"gc","kind":"test"}}"#,
    "\n",
    r#"{"type":"test","event":"started","name":"fastform-store::gc fails"}"#,
    "\n",
    r#"{"type":"test","event":"failed","name":"fastform-store::gc fails","exec_time":0.1}"#,
    "\n",
    r#"{"type":"suite","event":"failed","passed":0,"failed":1,"ignored":0,"measured":0,"filtered_out":0,"exec_time":0.1,"nextest":{"crate":"fastform-store","test_binary":"gc","kind":"test"}}"#,
    "\n",
);

#[test]
fn store_manifest_covers_every_new_test() {
    let repository = root();
    let manifest = Manifest::load(&repository).expect("read the test manifest");
    let discovered = discover(&repository).expect("discover the workspace tests");
    let store = discovered
        .keys()
        .filter(|path| path.starts_with("crates/fastform-store/"))
        .collect::<Vec<_>>();
    assert!(!store.is_empty(), "no store tests were discovered");

    for path in &store {
        let entry = manifest
            .tests
            .iter()
            .find(|entry| &entry.path == *path)
            .unwrap_or_else(|| panic!("{path}: store test is missing from {MANIFEST_PATH}"));
        assert!(
            !entry.invariant.trim().is_empty(),
            "{path}: empty invariant"
        );
        assert!(
            repository.join(path).is_file(),
            "{path}: recorded but absent"
        );
    }

    let violations = xtask::manifest::check(&repository, false);
    assert!(violations.is_empty(), "{violations:?}");
}

#[test]
fn crash_harness_is_not_a_default_feature() {
    let cargo = read_toml("crates/fastform-store/Cargo.toml");
    let features = cargo
        .get("features")
        .and_then(toml::Value::as_table)
        .expect("fastform-store has a [features] table");

    let default: &[toml::Value] = features
        .get("default")
        .and_then(toml::Value::as_array)
        .map_or(&[], Vec::as_slice);
    assert!(
        default.is_empty(),
        "default features must stay empty: {default:?}"
    );
    assert!(
        features.contains_key("crash-harness"),
        "the crash-harness feature must exist"
    );
    for (name, value) in features {
        if name == "crash-harness" {
            continue;
        }
        assert!(
            !value.to_string().contains("crash-harness"),
            "feature {name} must not enable crash-harness"
        );
    }

    let bins = cargo
        .get("bin")
        .and_then(toml::Value::as_array)
        .expect("[bin] table");
    let crash_bin = bins
        .iter()
        .find(|bin| bin.get("name").and_then(toml::Value::as_str) == Some("fastform-store-crash"))
        .expect("the crash binary is declared");
    let required = crash_bin
        .get("required-features")
        .and_then(toml::Value::as_array)
        .expect("the crash binary requires the feature");
    assert!(
        required
            .iter()
            .any(|value| value.as_str() == Some("crash-harness"))
    );

    // Release and CI commands must never select the feature. Only the
    // conformance harness may, through its dev-dependency.
    for file in ["mise.toml", ".github/workflows/ci.yml"] {
        let text = read(file);
        assert!(
            !text.contains("crash-harness"),
            "{file}: release/CI text must not name the crash-harness feature"
        );
        assert!(
            !text.contains("--all-features"),
            "{file}: --all-features would build the crash harness"
        );
    }
}

#[test]
fn normal_dependencies_exclude_compose_and_plugins() {
    let output = StdCommand::new("cargo")
        .args(["tree", "--locked", "-p", "fastform-store", "-e", "normal"])
        .current_dir(root())
        .output()
        .expect("run cargo tree");
    assert!(
        output.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let tree = String::from_utf8_lossy(&output.stdout);
    assert!(
        tree.contains("fastform-store"),
        "unexpected cargo tree:\n{tree}"
    );
    assert!(
        tree.contains("fastform-api"),
        "store must depend on fastform-api:\n{tree}"
    );
    for forbidden in [
        "fastform-compose",
        "fastform-core",
        "fastform-render",
        "fastform-ffi",
        "fastform-wasm",
        "fastform-plugin-",
    ] {
        assert!(
            !tree.contains(forbidden),
            "fastform-store's normal dependencies contain {forbidden}:\n{tree}"
        );
    }
}

/// Suites `design/47 §11` requires in the tests CSV.
const SUITES: [&str; 11] = [
    "boot",
    "corrupt",
    "gc",
    "identity",
    "signature",
    "path",
    "report",
    "properties",
    "fresh_root",
    "locking",
    "host_adapter",
];

#[test]
fn store_test_csv_schema() {
    let files = store_csvs("tests");
    assert!(
        !files.is_empty(),
        "no reports/store/tests_<target>.csv exists"
    );

    for file in files {
        let csv = Csv::parse(&file);
        assert_eq!(
            csv.header,
            "suite,command,test_count,passed,failed,sha",
            "{}: wrong header",
            file.display()
        );
        assert!(!csv.rows.is_empty(), "{}: no rows", file.display());

        let mut seen = BTreeSet::new();
        let mut hashes = BTreeSet::new();
        for row in &csv.rows {
            let suite = &row["suite"];
            assert!(
                seen.insert(suite.clone()),
                "{}: duplicate suite {suite}",
                file.display()
            );
            assert!(
                !row["command"].is_empty(),
                "{}: {suite}: empty command",
                file.display()
            );
            let count = row["test_count"].parse::<usize>().expect("test_count");
            let passed = row["passed"].parse::<usize>().expect("passed");
            let failed = row["failed"].parse::<usize>().expect("failed");
            assert_eq!(
                count,
                passed + failed,
                "{}: {suite}: count mismatch",
                file.display()
            );
            assert_eq!(
                failed,
                0,
                "{}: {suite}: a failed suite was reported as evidence",
                file.display()
            );
            assert!(count > 0, "{}: {suite}: empty suite", file.display());
            hashes.insert(row["sha"].clone());
        }
        assert_eq!(
            hashes.len(),
            1,
            "{}: rows disagree on the commit",
            file.display()
        );
        let sha = hashes.iter().next().unwrap();
        assert!(
            sha.len() == 40
                && sha
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
            "{}: {sha} is not a 40-character lowercase commit hash",
            file.display()
        );
        for suite in SUITES {
            assert!(
                csv.rows.iter().filter(|row| row["suite"] == suite).count() == 1,
                "{}: expected exactly one {suite} row",
                file.display()
            );
        }
    }
}

#[test]
fn kill9_csv_one_row_per_point_iteration() {
    let files = store_csvs("kill9");
    assert!(
        !files.is_empty(),
        "no reports/store/kill9_<target>.csv exists"
    );

    for file in files {
        let csv = Csv::parse(&file);
        let points = csv.column("point");
        let distinct = points.iter().collect::<BTreeSet<_>>();
        assert_eq!(distinct.len(), 30, "{}: expected 30 points", file.display());

        let mut counts = BTreeMap::new();
        for point in &points {
            *counts.entry(point.clone()).or_insert(0usize) += 1;
        }
        for point in &distinct {
            let expected = if *point == "BeforeCurrentSwap" {
                200
            } else {
                100
            };
            assert_eq!(
                counts[*point],
                expected,
                "{}: {point}: expected {expected} rows (100 per iteration, 200 for the declared re-run)",
                file.display()
            );
        }
    }
}

#[test]
fn purge_is_unsupported() {
    // Deviation (recorded in task-15-report): `cargo-public-api` has no
    // confirmed pin, so the public surface is checked by symbol spelling
    // instead of a snapshot. The check still fails if an operation is added.
    let mut source = String::new();
    for entry in walk(&root().join("crates/fastform-store/src")) {
        if entry.extension().is_some_and(|extension| extension == "rs") {
            source.push_str(&std::fs::read_to_string(&entry).unwrap());
            source.push('\n');
        }
    }
    assert!(!source.contains("fn purge"), "M3 must not expose purge");
    assert!(
        !source.contains("fn restore_data"),
        "M3 must not expose restore_data"
    );
}

/// Every file under `directory`, recursively.
fn walk(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![directory.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

#[test]
fn unreachable_pub_is_denied() {
    let cargo = read_toml("Cargo.toml");
    let lints = cargo
        .get("workspace")
        .and_then(|workspace| workspace.get("lints"))
        .expect("workspace lints");
    assert_eq!(
        lints
            .get("rust")
            .and_then(|rust| rust.get("unreachable_pub"))
            .and_then(toml::Value::as_str),
        Some("warn"),
        "unreachable_pub must be enabled workspace-wide"
    );
    let clippy = read("xtask/src/checks/clippy.rs");
    assert!(
        clippy.contains("\"-D\"") && clippy.contains("\"warnings\""),
        "the clippy gate must turn warnings into errors"
    );
    assert!(
        read("crates/fastform-store/Cargo.toml").contains("[lints]\nworkspace = true"),
        "fastform-store must inherit the workspace lints"
    );
}

#[test]
fn store_tests_csv_writes_one_row_per_suite() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    write(&dir.path().join("events.jsonl"), PASSING_EVENTS);

    xtask()
        .args(["store-tests-csv", "--root"])
        .arg(dir.path())
        .args([
            "--input",
            "events.jsonl",
            "--target",
            "test-triple",
            "--command",
            "cargo nextest run --locked -p fastform-store",
        ])
        .assert()
        .success();

    let csv = Csv::parse(&dir.path().join("reports/store/tests_test-triple.csv"));
    assert_eq!(csv.header, "suite,command,test_count,passed,failed,sha");
    let suites = csv.column("suite");
    assert_eq!(suites, ["boot", "lib"]);
    assert_eq!(csv.column("test_count"), ["2", "1"]);
    assert_eq!(csv.column("passed"), ["2", "1"]);
    assert_eq!(csv.column("failed"), ["0", "0"]);
    assert_eq!(
        csv.column("command"),
        [
            "cargo nextest run --locked -p fastform-store",
            "cargo nextest run --locked -p fastform-store"
        ]
    );
    let sha = dir_csv_sha(dir.path());
    assert_eq!(csv.column("sha"), [sha.clone(), sha]);
}

/// The commit the fixture run was recorded against.
fn dir_csv_sha(dir: &Path) -> String {
    let output = StdCommand::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn store_tests_csv_reports_a_failed_suite_without_greening_it() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    write(&dir.path().join("events.jsonl"), FAILING_EVENTS);

    xtask()
        .args(["store-tests-csv", "--root"])
        .arg(dir.path())
        .args(["--input", "events.jsonl", "--target", "test-triple"])
        .assert()
        .code(1)
        .stderr(contains("1 failed").or(contains("failed")));

    let csv = Csv::parse(&dir.path().join("reports/store/tests_test-triple.csv"));
    assert_eq!(csv.column("suite"), ["gc"]);
    assert_eq!(csv.column("failed"), ["1"]);
}

#[test]
fn store_tests_csv_rejects_an_incomplete_run() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    // A suite started but never reported a terminal event: the run was cut
    // short, so the reporter must not invent a green row for it.
    write(
        &dir.path().join("events.jsonl"),
        concat!(
            r#"{"type":"suite","event":"started","test_count":1,"nextest":{"crate":"fastform-store","test_binary":"boot","kind":"test"}}"#,
            "\n",
            r#"{"type":"test","event":"started","name":"fastform-store::boot first"}"#,
            "\n",
        ),
    );

    xtask()
        .args(["store-tests-csv", "--root"])
        .arg(dir.path())
        .args(["--input", "events.jsonl", "--target", "test-triple"])
        .assert()
        .code(1)
        .stderr(contains("boot"));
    assert!(
        !dir.path()
            .join("reports/store/tests_test-triple.csv")
            .exists()
    );
}

#[test]
fn store_tests_csv_rejects_an_empty_run() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    write(&dir.path().join("events.jsonl"), "");

    xtask()
        .args(["store-tests-csv", "--root"])
        .arg(dir.path())
        .args(["--input", "events.jsonl", "--target", "test-triple"])
        .assert()
        .code(1)
        .stderr(contains("no suites"));
}
