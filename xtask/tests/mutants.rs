//! `xtask mutants-gate`: a cargo-mutants report is triaged, not waved through.
//!
//! The fixture below mirrors the JSON written by cargo-mutants 27.1.0
//! (`LabOutcome`/`ScenarioOutcome` in `src/outcome.rs`, `Mutant` in
//! `src/mutant.rs`). Counters are derived from the outcomes the same way the
//! tool derives them, so an inconsistent report is itself a failure.

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::str::contains;
use serde_json::{Value, json};

/// Returns a command for the compiled `xtask` binary.
fn xtask() -> Command {
    Command::cargo_bin("xtask").unwrap()
}

/// One baseline `Success` outcome, as cargo-mutants writes it.
fn baseline() -> Value {
    json!({
        "scenario": "Baseline",
        "summary": "Success",
        "log_path": "log/baseline.log",
        "diff_path": null,
        "phase_results": [
            {
                "phase": "Build",
                "duration": 0.64,
                "process_status": "Success",
                "argv": ["cargo", "test", "--no-run"]
            },
            {
                "phase": "Test",
                "duration": 0.48,
                "process_status": "Success",
                "argv": ["cargo", "test"]
            }
        ]
    })
}

/// One mutant outcome with the given package, mutant name, and summary.
fn mutant(package: &str, name: &str, summary: &str) -> Value {
    json!({
        "scenario": {
            "Mutant": {
                "name": name,
                "package": package,
                "file": "src/lib.rs",
                "function": {
                    "function_name": "add",
                    "return_type": "-> i32",
                    "span": {
                        "start": {"line": 1, "column": 1},
                        "end": {"line": 3, "column": 2}
                    }
                },
                "span": {
                    "start": {"line": 2, "column": 5},
                    "end": {"line": 2, "column": 10}
                },
                "replacement": "0",
                "genre": "FnValue"
            }
        },
        "summary": summary,
        "log_path": "log/src__lib.rs_line_2_col_5.log",
        "diff_path": "diff/src__lib.rs_line_2_col_5.diff",
        "phase_results": [
            {
                "phase": "Build",
                "duration": 0.16,
                "process_status": "Success",
                "argv": ["cargo", "test", "--no-run"]
            },
            {
                "phase": "Test",
                "duration": 0.32,
                "process_status": {"Failure": 101},
                "argv": ["cargo", "test"]
            }
        ]
    })
}

/// A complete report whose counters match its outcomes.
fn report(outcomes: Vec<Value>) -> Value {
    let mutants = outcomes
        .iter()
        .filter(|outcome| outcome["scenario"] != "Baseline");
    let count = |summary: &str| {
        mutants
            .clone()
            .filter(|outcome| outcome["summary"] == summary)
            .count()
    };
    let total = mutants.clone().count();
    let missed = count("MissedMutant");
    let caught = count("CaughtMutant");
    let timeout = count("Timeout");
    let unviable = count("Unviable");
    let success = count("Success");
    json!({
        "outcomes": Value::Array(outcomes),
        "total_mutants": total,
        "missed": missed,
        "caught": caught,
        "timeout": timeout,
        "unviable": unviable,
        "success": success,
        "start_time": "2026-12-12T17:47:09.296925Z",
        "end_time": "2026-12-12T17:47:12.652271Z",
        "cargo_mutants_version": "27.1.0"
    })
}

/// Writes the report JSON and nothing else.
fn write_report_raw(dir: &Path, report: &Value) -> PathBuf {
    let path = dir.join("mutants.out/outcomes.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_string_pretty(report).unwrap()).unwrap();
    path
}

/// Creates the log and diff files the report references, relative to the
/// report's `mutants.out` directory.
fn write_artifacts(dir: &Path, report: &Value) {
    let output = dir.join("mutants.out");
    let Some(outcomes) = report["outcomes"].as_array() else {
        return;
    };
    for outcome in outcomes {
        for key in ["log_path", "diff_path"] {
            let Some(relative) = outcome[key].as_str() else {
                continue;
            };
            let path = output.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "artifact\n").unwrap();
        }
    }
}

/// Writes a report and the artifacts it references, returning the report path.
fn write_report(dir: &Path, report: &Value) -> PathBuf {
    let path = write_report_raw(dir, report);
    write_artifacts(dir, report);
    path
}

/// Writes a review file and returns its path.
fn write_review(dir: &Path, review: &Value) -> PathBuf {
    let path = dir.join("mutants/review.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_string_pretty(review).unwrap()).unwrap();
    path
}

/// An empty review file.
fn no_review(dir: &Path) -> PathBuf {
    write_review(dir, &json!([]))
}

/// Rules reported by `check`.
fn rules(report: &Path, review: &Path) -> Vec<&'static str> {
    xtask::mutants::check(report, review)
        .iter()
        .map(|violation| violation.rule)
        .collect()
}

/// Paths reported by `check`, as display strings.
fn paths(report: &Path, review: &Path) -> Vec<String> {
    xtask::mutants::check(report, review)
        .iter()
        .map(|violation| violation.path.display().to_string())
        .collect()
}

#[test]
fn caught_mutant_passes() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant(
                "fastform-api",
                "src/lib.rs:2:5: replace add -> i32 with 0",
                "CaughtMutant",
            ),
        ]),
    );

    assert!(xtask::mutants::check(&path, &no_review(dir.path())).is_empty());
}

#[test]
fn missed_api_mutant_fails() {
    let dir = tempfile::tempdir().unwrap();
    let name = "src/lib.rs:2:5: replace add -> i32 with 0";
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant("fastform-api", name, "MissedMutant"),
        ]),
    );

    let violations = xtask::mutants::check(&path, &no_review(dir.path()));
    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-missed"]);
    assert!(
        violations[0]
            .path
            .to_string_lossy()
            .contains("fastform-api")
    );
    assert!(violations[0].path.to_string_lossy().contains(name));
}

#[test]
fn missed_math_mutant_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant(
                "fastform-math",
                "src/lib.rs:4:9: replace + with - in norm",
                "MissedMutant",
            ),
        ]),
    );

    assert_eq!(
        rules(&path, &no_review(dir.path())),
        ["mutants-missed"],
        "{:?}",
        paths(&path, &no_review(dir.path()))
    );
}

#[test]
fn missed_core_mutant_without_review_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant(
                "fastform-core",
                "src/lib.rs:8:1: replace body with 0",
                "MissedMutant",
            ),
        ]),
    );

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-unapproved"]);
    assert!(
        paths(&path, &no_review(dir.path()))[0].contains("fastform-core"),
        "the finding must name the package"
    );
}

#[test]
fn missed_core_mutant_with_approved_review_passes() {
    let dir = tempfile::tempdir().unwrap();
    let name = "src/lib.rs:8:1: replace body with 0";
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant("fastform-core", name, "MissedMutant"),
        ]),
    );
    let review = write_review(
        dir.path(),
        &json!([{
            "mutant": name,
            "reason": "the branch is a deliberate ABI fallback; covered by the iOS contract test",
            "approved_by": "Dmitry Fominenkov"
        }]),
    );

    assert!(xtask::mutants::check(&path, &review).is_empty());
}

#[test]
fn core_review_entry_needs_reason_and_approver() {
    let dir = tempfile::tempdir().unwrap();
    let name = "src/lib.rs:8:1: replace body with 0";
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant("fastform-core", name, "MissedMutant"),
        ]),
    );
    let review = write_review(
        dir.path(),
        &json!([{
            "mutant": name,
            "reason": " ",
            "approved_by": ""
        }]),
    );

    assert_eq!(rules(&path, &review), ["mutants-unapproved"]);
}

#[test]
fn review_with_unknown_field_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let name = "src/lib.rs:8:1: replace body with 0";
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant("fastform-core", name, "MissedMutant"),
        ]),
    );
    let review = write_review(
        dir.path(),
        &json!([{
            "mutant": name,
            "reason": "approved",
            "approved_by": "a human",
            "expires": "never"
        }]),
    );

    assert_eq!(rules(&path, &review), ["mutants-review"]);
}

#[test]
fn missed_mutant_outside_the_gated_crates_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant(
                "xtask",
                "src/lib.rs:1:1: replace body with 0",
                "MissedMutant",
            ),
        ]),
    );

    assert!(xtask::mutants::check(&path, &no_review(dir.path())).is_empty());
}

#[test]
fn timeout_fails_even_in_core() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant(
                "fastform-core",
                "src/lib.rs:8:1: replace body with 0",
                "Timeout",
            ),
        ]),
    );

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-timeout"]);
}

#[test]
fn a_report_without_a_baseline_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_report(dir.path(), &report(vec![]));

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn a_second_baseline_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            baseline(),
            mutant(
                "fastform-api",
                "src/lib.rs:2:5: replace add with 0",
                "CaughtMutant",
            ),
        ]),
    );

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn reversed_timestamps_fail() {
    let dir = tempfile::tempdir().unwrap();
    let mut value = report(vec![baseline()]);
    value["start_time"] = json!("2026-12-12T18:00:00Z");
    value["end_time"] = json!("2026-12-12T17:00:00Z");
    let path = write_report(dir.path(), &value);

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn fabricated_caught_report_without_artifacts_fails() {
    let dir = tempfile::tempdir().unwrap();
    // A hand-written report that hedges nothing: every mutant "caught", but
    // no log or diff exists to back it.
    let value = report(vec![
        baseline(),
        mutant(
            "fastform-api",
            "src/lib.rs:2:5: replace add with 0",
            "CaughtMutant",
        ),
    ]);
    let path = write_report_raw(dir.path(), &value);

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn missing_diff_for_a_caught_mutant_fails() {
    let dir = tempfile::tempdir().unwrap();
    let value = report(vec![
        baseline(),
        mutant(
            "fastform-api",
            "src/lib.rs:2:5: replace add with 0",
            "CaughtMutant",
        ),
    ]);
    let path = write_report_raw(dir.path(), &value);
    // Only the log exists; the diff the report references was never written.
    let log = dir
        .path()
        .join("mutants.out/log/src__lib.rs_line_2_col_5.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, "log\n").unwrap();

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn an_artifact_path_escaping_mutants_out_fails() {
    let dir = tempfile::tempdir().unwrap();
    let mut caught = mutant(
        "fastform-api",
        "src/lib.rs:2:5: replace add with 0",
        "CaughtMutant",
    );
    // Both files exist, but outside `mutants.out`: a fabricated report must not
    // be able to point the gate at an arbitrary file.
    caught["log_path"] = json!("../outside.log");
    caught["diff_path"] = json!("../outside.diff");
    let path = write_report_raw(dir.path(), &report(vec![baseline(), caught]));
    std::fs::write(dir.path().join("outside.log"), "log\n").unwrap();
    std::fs::write(dir.path().join("outside.diff"), "diff\n").unwrap();

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn an_absolute_artifact_path_fails() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("outside.log");
    let diff = dir.path().join("outside.diff");
    std::fs::write(&log, "log\n").unwrap();
    std::fs::write(&diff, "diff\n").unwrap();
    let mut caught = mutant(
        "fastform-api",
        "src/lib.rs:2:5: replace add with 0",
        "CaughtMutant",
    );
    caught["log_path"] = json!(log.to_string_lossy());
    caught["diff_path"] = json!(diff.to_string_lossy());
    let path = write_report_raw(dir.path(), &report(vec![baseline(), caught]));

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn a_report_with_real_artifacts_passes() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant(
                "fastform-api",
                "src/lib.rs:2:5: replace add with 0",
                "CaughtMutant",
            ),
        ]),
    );

    assert!(xtask::mutants::check(&path, &no_review(dir.path())).is_empty());
}

#[test]
fn failure_in_api_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant(
                "fastform-api",
                "src/lib.rs:2:5: replace add with 0",
                "Failure",
            ),
        ]),
    );

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-failure"]);
}

#[test]
fn missing_report_fails() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("mutants.out/outcomes.json");

    let violations = xtask::mutants::check(&missing, &no_review(dir.path()));
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert_eq!(violations[0].rule, "mutants-report");
    assert!(
        violations[0]
            .path
            .to_string_lossy()
            .contains("outcomes.json")
    );
}

#[test]
fn unparsable_report_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mutants.out/outcomes.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{ not json").unwrap();

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn unknown_report_field_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut value = report(vec![baseline()]);
    value["unexpected"] = json!(true);
    let path = write_report(dir.path(), &value);

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn unknown_summary_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_report(
        dir.path(),
        &report(vec![baseline(), mutant("fastform-api", "m", "Exploded")]),
    );

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn version_mismatch_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut value = report(vec![baseline()]);
    value["cargo_mutants_version"] = json!("27.0.0");
    let path = write_report(dir.path(), &value);

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-version"]);
}

#[test]
fn counter_mismatch_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut value = report(vec![
        baseline(),
        mutant(
            "fastform-api",
            "src/lib.rs:2:5: replace add with 0",
            "CaughtMutant",
        ),
    ]);
    value["missed"] = json!(1);
    let path = write_report(dir.path(), &value);

    assert_eq!(rules(&path, &no_review(dir.path())), ["mutants-report"]);
}

#[test]
fn cli_missing_report_fails() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("mutants.out/outcomes.json");

    xtask()
        .args(["mutants-gate", "--report"])
        .arg(&missing)
        .args(["--review"])
        .arg(no_review(dir.path()))
        .assert()
        .code(1)
        .stderr(contains("mutants-report"))
        .stderr(contains("outcomes.json"));
}

#[test]
fn cli_missed_api_fails_with_the_mutant_name() {
    let dir = tempfile::tempdir().unwrap();
    let name = "src/lib.rs:2:5: replace add -> i32 with 0";
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant("fastform-api", name, "MissedMutant"),
        ]),
    );

    xtask()
        .args(["mutants-gate", "--report"])
        .arg(&path)
        .args(["--review"])
        .arg(no_review(dir.path()))
        .assert()
        .code(1)
        .stderr(contains("mutants-missed"))
        .stderr(contains(name));
}

#[test]
fn cli_approved_core_passes() {
    let dir = tempfile::tempdir().unwrap();
    let name = "src/lib.rs:8:1: replace body with 0";
    let path = write_report(
        dir.path(),
        &report(vec![
            baseline(),
            mutant("fastform-core", name, "MissedMutant"),
        ]),
    );
    let review = write_review(
        dir.path(),
        &json!([{
            "mutant": name,
            "reason": "deliberate fallback, covered by the contract test",
            "approved_by": "a human"
        }]),
    );

    xtask()
        .args(["mutants-gate", "--report"])
        .arg(&path)
        .args(["--review"])
        .arg(&review)
        .assert()
        .success()
        .stdout(contains("mutants-gate: ok"));
}
