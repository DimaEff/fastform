//! `kill -9` crash matrix: thirty declared points, SIGKILL, recovery boot and
//! the per-point invariants of `design/47 §10.2–10.6`.
//!
//! Every iteration spawns the crash binary on a fresh root, waits for
//! `READY <point>` (watchdog: 10 s), kills the child with `Child::kill()` and
//! then opens the store in this process. The row is written only after the
//! recovery boot, its commit and its second boot have been checked, so the CSV
//! cannot contain a row that did not come from a real iteration.
//!
//! `KILL9_POINTS` selects a comma-separated subset (smoke), `KILL9_ITERATIONS`
//! overrides the default 100. The CSV is written only for the full set.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::Duration;

use fastform_store::fixtures::{self, Scenario};
use fastform_store::{
    Activation, BootInput, BootOptions, BootReport, OpenOptions, ProfileName, SafeMode,
    SafeModeReason, Store,
};
use tempfile::TempDir;

/// Watchdog for one `READY` line.
const READY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    Normal(u32),
    Trial(u32, u8),
    Safe(&'static str, u8),
}

impl Expect {
    fn text(self) -> String {
        match self {
            Self::Normal(generation) => format!("Normal({generation})"),
            Self::Trial(generation, attempt) => format!("Trial({generation};{attempt})"),
            Self::Safe(reason, attempts) => format!("SafeMode({reason};{attempts})"),
        }
    }
}

#[derive(Clone, Copy)]
struct Point {
    name: &'static str,
    op: &'static str,
    scenario: Scenario,
    expected: Expect,
}

const fn point(
    name: &'static str,
    op: &'static str,
    scenario: Scenario,
    expected: Expect,
) -> Point {
    Point {
        name,
        op,
        scenario,
        expected,
    }
}

/// The thirty points of `design/47 §10.3`, with the concrete recovery outcome
/// this seed declares. `Old` from the table is expanded to `Normal(1)`; the
/// boot path expands to the trial the recovery boot actually returns.
const POINTS: [Point; 30] = [
    point(
        "BeforeStagingExtract",
        "install",
        Scenario::Default,
        Expect::Normal(1),
    ),
    point(
        "AfterStagingExtractFsync",
        "install",
        Scenario::Default,
        Expect::Normal(1),
    ),
    point(
        "BeforeTreePublish",
        "install",
        Scenario::Default,
        Expect::Normal(1),
    ),
    point(
        "AfterTreePublish",
        "install",
        Scenario::Default,
        Expect::Normal(1),
    ),
    point(
        "AfterArtifactPublish",
        "install",
        Scenario::Default,
        Expect::Normal(1),
    ),
    point(
        "BeforeGenerationTmpWrite",
        "boot",
        Scenario::Default,
        Expect::Normal(1),
    ),
    point(
        "AfterGenerationTmpFsync",
        "boot",
        Scenario::Default,
        Expect::Normal(1),
    ),
    point(
        "AfterGenerationRename",
        "boot",
        Scenario::Default,
        Expect::Normal(1),
    ),
    point(
        "BeforeTrialWrite",
        "boot",
        Scenario::Default,
        Expect::Normal(1),
    ),
    point(
        "AfterTrialWrite",
        "boot",
        Scenario::Default,
        Expect::Trial(2, 1),
    ),
    point(
        "BeforeCurrentSwap",
        "boot",
        Scenario::Default,
        Expect::Trial(2, 1),
    ),
    point(
        "AfterCurrentSwap",
        "boot",
        Scenario::Default,
        Expect::Trial(2, 1),
    ),
    point(
        "AfterBootReturn",
        "boot",
        Scenario::Default,
        Expect::Trial(2, 1),
    ),
    point(
        "AfterAbortCounterWrite",
        "abort",
        Scenario::Default,
        Expect::Safe("CrashLoop", 2),
    ),
    point(
        "BeforeCommitMarker",
        "commit",
        Scenario::Default,
        Expect::Trial(2, 1),
    ),
    point(
        "AfterCommitMarker",
        "commit",
        Scenario::Default,
        Expect::Normal(2),
    ),
    point(
        "BeforeLastGoodPointer",
        "commit",
        Scenario::Default,
        Expect::Normal(2),
    ),
    point(
        "AfterLastGoodPointer",
        "commit",
        Scenario::Default,
        Expect::Normal(2),
    ),
    point(
        "BeforeGcTombstoneWrite",
        "gc",
        Scenario::Gc,
        Expect::Normal(1),
    ),
    point("AfterGcDelete", "gc", Scenario::Gc, Expect::Normal(1)),
    point(
        "AfterRollbackConfigRestore",
        "rollback",
        Scenario::Rollback,
        Expect::Trial(1, 1),
    ),
    point(
        "AfterRollbackLockRestore",
        "rollback",
        Scenario::Rollback,
        Expect::Trial(1, 1),
    ),
    point(
        "AfterRollbackTrialWrite",
        "rollback",
        Scenario::Rollback,
        Expect::Trial(1, 1),
    ),
    point(
        "AfterReleaseJournalWrite",
        "release",
        Scenario::Release,
        Expect::Trial(2, 1),
    ),
    point(
        "AfterRollbackQuarantineWrite",
        "rollback",
        Scenario::Rollback,
        Expect::Trial(1, 1),
    ),
    point(
        "AfterReleaseDecisionWrite",
        "release",
        Scenario::Release,
        Expect::Trial(2, 1),
    ),
    point(
        "AfterQuarantineJournalWrite",
        "quarantine",
        Scenario::Quarantine,
        Expect::Trial(3, 0),
    ),
    point(
        "AfterAutoQuarantineWrite",
        "abort",
        Scenario::Default,
        Expect::Safe("CrashLoop", 2),
    ),
    point(
        "AfterDisableDecisionWrite",
        "disable",
        Scenario::Disable,
        Expect::Trial(3, 0),
    ),
    point(
        "AfterQuarantineDecisionWrite",
        "quarantine",
        Scenario::Quarantine,
        Expect::Trial(3, 0),
    ),
];

fn point_index(name: &str) -> usize {
    POINTS
        .iter()
        .position(|point| point.name == name)
        .unwrap_or_else(|| panic!("unknown point {name}"))
}

fn kill9_iterations() -> usize {
    std::env::var("KILL9_ITERATIONS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(100)
}

fn selected_points() -> Vec<&'static Point> {
    match std::env::var("KILL9_POINTS") {
        Ok(value) if !value.trim().is_empty() => value
            .split(',')
            .map(|name| &POINTS[point_index(name.trim())])
            .collect(),
        _ => POINTS.iter().collect(),
    }
}

fn is_full_set(selected: &[&'static Point]) -> bool {
    selected.len() == POINTS.len()
}

/// The workspace root above `crates/fastform-conformance`.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate lives under crates/")
        .to_path_buf()
}

/// Builds the crash binary once per test process and returns its path.
fn crash_binary() -> &'static Path {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY.get_or_init(|| {
        let root = workspace_root();
        let mut command = Command::new("cargo");
        command.current_dir(&root).args([
            "build",
            "--locked",
            "-p",
            "fastform-store",
            "--features",
            "crash-harness",
            "--bin",
            "fastform-store-crash",
        ]);
        if !cfg!(debug_assertions) {
            command.arg("--release");
        }
        let output = command
            .output()
            .expect("run cargo build for the crash binary");
        assert!(
            output.status.success(),
            "building fastform-store-crash failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let target =
            std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
        let binary = target.join(profile).join("fastform-store-crash");
        assert!(
            binary.is_file(),
            "crash binary missing at {}",
            binary.display()
        );
        binary
    })
}

/// Spawns one child, waits for its `READY` line under the watchdog, then
/// SIGKILLs it.
fn kill_at(root: &Path, point: &Point) -> Result<(), String> {
    let mut child = Command::new(crash_binary())
        .args([
            "--root",
            root.to_str().ok_or("root is not UTF-8")?,
            "--profile",
            "default",
            "--op",
            point.op,
            "--failpoint",
            point.name,
            "--host-outcome",
            if point.op == "abort" {
                "fail-twice"
            } else {
                "success"
            },
            "--scenario",
            scenario_name(point.scenario),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("spawn: {error}"))?;
    // Keep the stdin pipe open: the child blocks on it until the kill.
    let _stdin = child.stdin.take();
    let stdout = child.stdout.take().ok_or("stdout pipe missing")?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = sender.send(line);
    });
    let Ok(line) = receiver.recv_timeout(READY_TIMEOUT) else {
        terminate(&mut child);
        return Err(format!("watchdog: no READY {} in 10 s", point.name));
    };
    let expected = format!("READY {}", point.name);
    if line.trim() != expected {
        let error = stderr_of(&mut child);
        terminate(&mut child);
        return Err(format!(
            "point {}: expected `{expected}`, got `{}` {error}",
            point.name,
            line.trim()
        ));
    }
    terminate(&mut child);
    Ok(())
}

fn scenario_name(scenario: Scenario) -> &'static str {
    match scenario {
        Scenario::Default => "default",
        Scenario::TrialOne => "trial-one",
        Scenario::Rollback => "rollback",
        Scenario::Quarantine => "quarantine",
        Scenario::Release => "release",
        Scenario::Disable => "disable",
        Scenario::Gc => "gc",
    }
}

fn terminate(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn stderr_of(child: &mut Child) -> String {
    use std::io::Read as _;

    let mut text = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut text);
    }
    text
}

fn open(root: &Path) -> Store {
    Store::open_harness(
        root,
        ProfileName::new("default").expect("valid profile"),
        fixtures::bundle(),
        &OpenOptions {
            allow_local_sources: true,
        },
    )
    .expect("open store for recovery")
}

fn boot(store: &mut Store) -> BootReport {
    let spec = fixtures::recovery_spec(store).expect("host resolution");
    store
        .boot(&BootOptions::default(), BootInput::Resolved(&spec))
        .expect("recovery boot returns Ok")
}

fn classify(report: &BootReport) -> Expect {
    match &report.activation {
        Activation::Normal { generation } => Expect::Normal(generation.get()),
        Activation::Trial {
            generation,
            attempt,
            ..
        } => Expect::Trial(generation.get(), *attempt),
        Activation::SafeMode(SafeMode {
            reason, attempts, ..
        }) => Expect::Safe(reason_name(*reason), *attempts),
        Activation::FirstRun | Activation::Retry { .. } => {
            panic!("recovery boot returned {:?}", report.activation)
        }
    }
}

const fn reason_name(reason: SafeModeReason) -> &'static str {
    match reason {
        SafeModeReason::Explicit => "Explicit",
        SafeModeReason::CrashLoop => "CrashLoop",
        SafeModeReason::CorruptBootMarker => "CorruptBootMarker",
        SafeModeReason::CorruptConfig => "CorruptConfig",
        SafeModeReason::ConfigInvalid => "ConfigInvalid",
        SafeModeReason::LockMissing => "LockMissing",
        SafeModeReason::ArtifactUnavailable => "ArtifactUnavailable",
        SafeModeReason::NoUsableGeneration => "NoUsableGeneration",
        SafeModeReason::CorruptJournal => "CorruptJournal",
        SafeModeReason::CorruptQuarantine => "CorruptQuarantine",
        SafeModeReason::QuarantineConflict => "QuarantineConflict",
        SafeModeReason::VersionTooNew => "VersionTooNew",
    }
}

#[derive(Debug)]
struct Run {
    point: &'static str,
    iteration: usize,
    expected: Expect,
    actual: Expect,
    current: Option<u32>,
    last_good: Option<u32>,
    config_unchanged: bool,
    commit_ok: Option<bool>,
    next_boot: Option<Expect>,
    next_boot_new_generation: Option<bool>,
    safe_mode_reason: Option<String>,
    trial_attempt: Option<u8>,
}

impl Run {
    fn csv_row(&self) -> String {
        let current = self.current.map_or_else(String::new, |id| id.to_string());
        let last_good = self.last_good.map_or_else(String::new, |id| id.to_string());
        let commit = self.commit_ok.map_or_else(String::new, |ok| ok.to_string());
        let next_boot = self.next_boot.map_or_else(String::new, Expect::text);
        let next_new = self
            .next_boot_new_generation
            .map_or_else(String::new, |created| created.to_string());
        let reason = self.safe_mode_reason.clone().unwrap_or_default();
        let attempt = self
            .trial_attempt
            .map_or_else(String::new, |attempt| attempt.to_string());
        [
            self.point.to_owned(),
            self.iteration.to_string(),
            self.actual.text(),
            self.expected.text(),
            kind_name(self.actual).to_owned(),
            current,
            last_good,
            self.config_unchanged.to_string(),
            commit,
            next_boot,
            next_new,
            reason,
            attempt,
        ]
        .join(",")
    }
}

fn kind_name(kind: Expect) -> &'static str {
    match kind {
        Expect::Normal(_) => "Normal",
        Expect::Trial(..) => "Trial",
        Expect::Safe(..) => "SafeMode",
    }
}

fn generation_count(root: &Path) -> usize {
    let generations = root.join("profiles/default/generations");
    std::fs::read_dir(generations).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.file_name().to_str().is_some_and(|name| {
                    name.len() == 6 && name.bytes().all(|byte| byte.is_ascii_digit())
                })
            })
            .count()
    })
}

/// The exact number of generation directories a point's recovery produces.
fn expected_generations(point: &Point) -> usize {
    match point.name {
        "BeforeStagingExtract"
        | "AfterStagingExtractFsync"
        | "BeforeTreePublish"
        | "AfterTreePublish"
        | "AfterArtifactPublish"
        | "BeforeGenerationTmpWrite"
        | "AfterGenerationTmpFsync"
        | "AfterAbortCounterWrite"
        | "AfterAutoQuarantineWrite" => 1,
        "BeforeGcTombstoneWrite"
        | "AfterQuarantineJournalWrite"
        | "AfterDisableDecisionWrite"
        | "AfterQuarantineDecisionWrite" => 3,
        _ => 2,
    }
}

/// A recursive, sorted snapshot of a directory: relative path and bytes.
fn snapshot_dir(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                walk(root, &path, out);
            } else if metadata.is_file() {
                let relative = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
                if let Ok(bytes) = std::fs::read(&path) {
                    out.push((relative, bytes));
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn live_bytes(root: &Path) -> (Vec<u8>, Vec<u8>) {
    let profile = root.join("profiles/default");
    (
        std::fs::read(profile.join("config.toml")).unwrap_or_default(),
        std::fs::read(profile.join("lock.toml")).unwrap_or_default(),
    )
}

fn marker_trial(root: &Path) -> Option<(u32, u8)> {
    let bytes = std::fs::read(root.join("profiles/default/state/boot.json")).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let trial = value.get("trial")?.as_object()?;
    Some((
        u32::try_from(trial.get("target_gen")?.as_u64()?).ok()?,
        u8::try_from(trial.get("attempt")?.as_u64()?).ok()?,
    ))
}

fn quarantine_keys(root: &Path) -> BTreeSet<(String, String)> {
    let path = root.join("profiles/default/state/quarantine.json");
    let Ok(bytes) = std::fs::read(path) else {
        return BTreeSet::new();
    };
    let values: Vec<serde_json::Value> = serde_json::from_slice(&bytes).expect("quarantine json");
    values
        .into_iter()
        .map(|value| {
            (
                value["id"].as_str().expect("id").to_owned(),
                value["version"].as_str().expect("version").to_owned(),
            )
        })
        .collect()
}

/// §10.4 invariants that hold for every point, checked on the opened store.
fn check_common_invariants(
    root: &Path,
    store: &Store,
    rollback: bool,
    before: &(Vec<u8>, Vec<u8>),
) {
    // 2: both pointers parse.
    store.current().expect("current parses");
    store.last_good().expect("last-good parses");
    // 3: every numeric generation directory still parses.
    let generations = root.join("profiles/default/generations");
    for entry in std::fs::read_dir(&generations).expect("generations dir") {
        let entry = entry.expect("entry");
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.len() == 6 && name.bytes().all(|byte| byte.is_ascii_digit()) {
            let id = fastform_store::GenerationId::new(name.parse::<u32>().expect("digits"))
                .expect("valid generation");
            store
                .load_generation(id)
                .unwrap_or_else(|error| panic!("generation {name} does not parse: {error}"));
        }
    }
    // 4: a durable trial names a readable generation.
    if let Some((target, _attempt)) = marker_trial(root) {
        let id = fastform_store::GenerationId::new(target).expect("valid generation");
        store
            .load_generation(id)
            .unwrap_or_else(|error| panic!("trial target {target} is broken: {error}"));
    }
    // 5: live snapshots unchanged (rollback restores its target instead).
    let after = live_bytes(root);
    if rollback {
        assert_eq!(
            after.0,
            fixtures::OLD_CONFIG,
            "rollback must restore config"
        );
        assert_eq!(after.1, fixtures::OLD_LOCK, "rollback must restore lock");
    } else {
        assert_eq!(after, *before, "a kill must not change the live snapshots");
    }
    // 9: no crash litter after `open`.
    assert_no_litter(root);
}

fn assert_no_litter(root: &Path) {
    let profile = root.join("profiles/default");
    let store = root.join("store");
    let mut dirs = vec![
        profile.clone(),
        profile.join("generations"),
        profile.join("state"),
        profile.join("state/trust/keys"),
        store.clone(),
    ];
    for entry in std::fs::read_dir(profile.join("generations")).expect("generations") {
        let entry = entry.expect("entry");
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            dirs.push(entry.path());
        }
    }
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let entry = entry.expect("entry");
            let name = entry.file_name();
            let name = name.to_string_lossy();
            assert!(
                !name.contains(".tmp-"),
                "leftover temp entry {} in {}",
                name,
                dir.display()
            );
        }
    }
    for name in ["staging", "trash"] {
        let dir = store.join(name);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        assert_eq!(
            entries.count(),
            0,
            "{} must be empty after open",
            dir.display()
        );
    }
}

/// Runs one iteration and returns a row only after every assertion passed.
#[allow(
    clippy::too_many_lines,
    reason = "one linear kill -> recovery -> commit -> second-boot checklist from design/47 §10.4"
)]
fn run_one(point: &'static Point, iteration: usize) -> Run {
    let expected = point.expected;
    let root = TempDir::new().expect("temp root");
    kill_at(root.path(), point).unwrap_or_else(|error| panic!("{error} (#{iteration})"));
    let before = live_bytes(root.path());
    let data_before = snapshot_dir(&root.path().join("data"));
    let rollback = point.op == "rollback";
    let mut store = open(root.path());
    let report = boot(&mut store);
    check_common_invariants(root.path(), &store, rollback, &before);
    assert_gc_invariants(point, root.path(), &store);
    let actual = classify(&report);
    // §10.6/N5: the CSV trial column is evidence read back from `boot.json`,
    // not a copy of the returned activation.
    let trial_attempt = marker_trial(root.path()).map(|(_, attempt)| attempt);
    assert_eq!(
        generation_count(root.path()),
        expected_generations(point),
        "{}: exact generation set after recovery",
        point.name
    );
    let current = store.current().expect("current");
    let last_good = store.last_good().expect("last-good");
    if point.name == "AfterAutoQuarantineWrite" {
        assert_eq!(
            marker_trial(root.path()),
            Some((1, 2)),
            "point 28 keeps the trial evidence with attempt 2"
        );
    }

    let mut commit_ok = None;
    let mut next_boot = None;
    let mut next_boot_new_generation = None;
    match actual {
        Expect::Trial(generation, attempt) => {
            let committed = store
                .commit(&report.activation)
                .unwrap_or_else(|error| panic!("commit after Trial failed: {error}"));
            assert!(
                matches!(committed, Activation::Normal { generation: committed } if committed.get() == generation)
            );
            commit_ok = Some(true);
            let after_commit_generations = generation_count(root.path());
            let second = boot(&mut store);
            let second_kind = classify(&second);
            assert_eq!(
                second_kind,
                Expect::Normal(generation),
                "second boot must be Normal{{{generation}}}"
            );
            assert_eq!(
                marker_trial(root.path()),
                None,
                "second boot leaves no trial"
            );
            next_boot_new_generation =
                Some(generation_count(root.path()) != after_commit_generations);
            next_boot = Some(second_kind);
            assert_eq!(
                trial_attempt,
                Some(attempt),
                "activation attempt equals the durable trial"
            );
        }
        Expect::Normal(generation) => {
            let committed = store.commit(&report.activation);
            assert!(
                committed.is_ok(),
                "commit of Normal({generation}) must be Ok"
            );
            commit_ok = Some(true);
            let after_commit_generations = generation_count(root.path());
            let second = boot(&mut store);
            let second_kind = classify(&second);
            assert_eq!(second_kind, Expect::Normal(generation));
            next_boot_new_generation =
                Some(generation_count(root.path()) != after_commit_generations);
            next_boot = Some(second_kind);
        }
        Expect::Safe(reason, attempts) => {
            // §10.4.8: without a durable explicit-action journal the latch is
            // sticky; the next boot returns the same reason.
            let second = boot(&mut store);
            assert_eq!(
                classify(&second),
                Expect::Safe(reason, attempts),
                "safe mode must be sticky across a plain boot"
            );
        }
    }

    assert_eq!(
        snapshot_dir(&root.path().join("data")),
        data_before,
        "{}: data/ must stay byte-for-byte",
        point.name
    );
    if point.name == "AfterGenerationRename" || point.name == "BeforeTrialWrite" {
        // The table's "orphan G is reused": a later boot with the new host
        // resolution must consume the orphan instead of creating another one.
        let before = generation_count(root.path());
        let base = fixtures::recovery_spec(&store).expect("host resolution");
        let spec = fixtures::new_spec_like(&base);
        let orphan = store
            .boot(&BootOptions::default(), BootInput::Resolved(&spec))
            .expect("new-resolution boot");
        assert_eq!(
            classify(&orphan),
            Expect::Trial(2, 0),
            "{}: orphan G is reused",
            point.name
        );
        assert_eq!(generation_count(root.path()), before, "no extra generation");
    }
    check_release_and_quarantine(point, root.path());
    let reason = match actual {
        Expect::Safe(reason, _) => Some(reason.to_owned()),
        Expect::Trial(..) | Expect::Normal(_) => None,
    };

    Run {
        point: point.name,
        iteration,
        expected,
        actual,
        current: current.map(fastform_store::GenerationId::get),
        last_good: last_good.map(fastform_store::GenerationId::get),
        config_unchanged: true,
        commit_ok,
        next_boot,
        next_boot_new_generation,
        safe_mode_reason: reason,
        trial_attempt,
    }
}

fn assert_gc_invariants(point: &Point, root: &Path, store: &Store) {
    if point.op != "gc" {
        return;
    }
    let last_good = store.last_good().expect("last-good").expect("gc keeps one");
    let manifest = store.load_generation(last_good).expect("last-good loads");
    for plugin in &manifest.plugins {
        assert!(
            store
                .tree_path(plugin.tree_hash)
                .expect("tree path")
                .is_dir(),
            "GC removed a tree the last-good generation needs"
        );
    }
    let generations = root.join("profiles/default/generations");
    let count = std::fs::read_dir(&generations)
        .expect("generations")
        .count();
    if point.name == "BeforeGcTombstoneWrite" {
        assert_eq!(count, 3, "a kill before the tombstone deletes nothing");
    } else {
        assert_eq!(count, 2, "the unreachable generation is gone");
        assert!(!generations.join("000002").exists());
    }
}

fn check_release_and_quarantine(point: &Point, root: &Path) {
    let keys = quarantine_keys(root);
    if point.op == "release" {
        let released = fixtures::release_target();
        assert!(
            !keys.contains(&(released.id.as_str().to_owned(), "1.0.0".to_owned())),
            "release removed exactly the requested key"
        );
        for retained in fixtures::retained_quarantine() {
            assert!(
                keys.contains(&(
                    retained.id.as_str().to_owned(),
                    version_text(retained.version)
                )),
                "release must keep {} quarantined",
                retained.id.as_str()
            );
        }
    }
    if point.name == "AfterAutoQuarantineWrite" {
        let demo = fixtures::demo_ref();
        assert!(
            keys.contains(&(demo.id.as_str().to_owned(), version_text(demo.version))),
            "auto-quarantine must be durable before the counter write"
        );
    }
    if point.op == "disable" {
        let demo = fixtures::demo_ref();
        assert!(
            keys.contains(&(demo.id.as_str().to_owned(), version_text(demo.version))),
            "disable quarantines every non-bundled plugin"
        );
        for retained in fixtures::retained_quarantine() {
            assert!(keys.contains(&(
                retained.id.as_str().to_owned(),
                version_text(retained.version)
            )));
        }
    }
    if point.op == "quarantine" {
        let target = fixtures::quarantine_target();
        assert!(
            keys.contains(&(target.id.as_str().to_owned(), version_text(target.version))),
            "the quarantine decision is durable"
        );
    }
}

fn version_text(version: fastform_api::PrefixVersion) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
}

#[test]
fn kill9_seed_installs_the_bundle_and_three_community_plugins() {
    let root = TempDir::new().expect("temp root");
    fixtures::seed(root.path(), Scenario::Default).expect("seed");
    let store = open(root.path());
    let generation = fastform_store::GenerationId::new(1).expect("valid generation");
    let manifest = store
        .load_generation(generation)
        .expect("baseline generation");
    let ids: BTreeSet<&str> = manifest
        .plugins
        .iter()
        .map(|plugin| plugin.id.as_str())
        .collect();
    assert_eq!(
        manifest.plugins.len(),
        5,
        "descriptor + four community plugins"
    );
    assert!(ids.contains("com.fastform.descriptor"));
    assert!(ids.contains("com.example.demo"));
    for community in fixtures::community_refs() {
        assert!(
            ids.contains(community.id.as_str()),
            "{} is installed and in the target set",
            community.id.as_str()
        );
    }
    for plugin in &manifest.plugins {
        store
            .verify_tree(plugin.tree_hash)
            .unwrap_or_else(|error| panic!("{} tree: {error}", plugin.id.as_str()));
    }
    assert!(
        quarantine_keys(root.path()).is_empty(),
        "the default scenario needs no quarantine records"
    );
}

#[test]
fn crash_binary_report_renders_durable_safe_mode() {
    let root = TempDir::new().expect("temp root");
    fixtures::seed(root.path(), Scenario::Default).expect("seed");
    {
        let mut store = open(root.path());
        store.enter_safe_mode().expect("enter safe mode");
    }
    let output = Command::new(crash_binary())
        .args([
            "--report",
            "--root",
            root.path().to_str().expect("UTF-8 root"),
        ])
        .output()
        .expect("run --report");
    assert!(
        output.status.success(),
        "--report failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("Безопасный режим"), "{text}");

    // Unreadable state must exit non-zero, not print a fabricated report.
    let broken = TempDir::new().expect("temp root");
    std::fs::create_dir_all(broken.path().join("profiles/default")).expect("profile dir");
    std::fs::write(
        broken.path().join("profiles/default/state"),
        b"not a directory",
    )
    .expect("broken state");
    let output = Command::new(crash_binary())
        .args([
            "--report",
            "--root",
            broken.path().to_str().expect("UTF-8 root"),
        ])
        .output()
        .expect("run --report on broken root");
    assert!(
        !output.status.success(),
        "--report must fail on unreadable state"
    );
}

#[test]
fn kill9_matrix_covers_all_30_points() {
    assert_eq!(POINTS.len(), 30);
    let ops: BTreeSet<&str> = POINTS.iter().map(|point| point.op).collect();
    assert_eq!(ops.len(), 9, "nine operations: {ops:?}");
    for point in &POINTS {
        let owners: Vec<&Point> = POINTS
            .iter()
            .filter(|candidate| candidate.name == point.name)
            .collect();
        assert_eq!(owners.len(), 1, "{} belongs to exactly one op", point.name);
    }
    let names: BTreeSet<&str> = POINTS.iter().map(|point| point.name).collect();
    assert_eq!(names.len(), 30);
}

#[test]
#[ignore = "L3 crash matrix (30 points x 100 processes); run via mise run store-kill9"]
fn kill9_every_point_recovers_to_old_new_or_safe() {
    let iterations = kill9_iterations();
    let selected = selected_points();
    let mut rows = Vec::new();
    for point in &selected {
        for iteration in 0..iterations {
            let run = run_one(point, iteration);
            assert_eq!(
                run.actual, run.expected,
                "{} #{iteration}: {:?}",
                point.name, run
            );
            rows.push(run);
        }
    }
    // The declared re-run of point 11: first recovery boot writes attempt=1 and
    // dies before the swap; the second boot exhausts the counter.
    if selected
        .iter()
        .any(|point| point.name == "BeforeCurrentSwap")
    {
        for iteration in 0..iterations {
            let root = TempDir::new().expect("temp root");
            kill_rerun(root.path(), iteration);
            let before = live_bytes(root.path());
            let mut store = open(root.path());
            let report = boot(&mut store);
            check_common_invariants(root.path(), &store, false, &before);
            let actual = classify(&report);
            let expected = Expect::Safe("CrashLoop", 2);
            assert_eq!(actual, expected, "BeforeCurrentSwap re-run #{iteration}");
            assert_eq!(
                store.current().expect("current"),
                Some(fastform_store::GenerationId::new(1).expect("valid"))
            );
            assert_eq!(marker_trial(root.path()), Some((2, 2)));
            assert_eq!(generation_count(root.path()), 2, "exact re-run state");
            rows.push(Run {
                point: "BeforeCurrentSwap",
                iteration,
                expected,
                actual,
                current: store
                    .current()
                    .expect("current")
                    .map(fastform_store::GenerationId::get),
                last_good: store
                    .last_good()
                    .expect("last-good")
                    .map(fastform_store::GenerationId::get),
                config_unchanged: true,
                commit_ok: None,
                next_boot: None,
                next_boot_new_generation: None,
                safe_mode_reason: Some(String::from("CrashLoop")),
                trial_attempt: marker_trial(root.path()).map(|(_, attempt)| attempt),
            });
        }
    }
    if is_full_set(&selected) {
        write_csv(&rows, iterations);
    }
}

/// The two-child re-run for point 11: seed `trial(2,0), current=1`, run
/// `--op boot`, kill at the recovery swap, then boot again in `run_one`.
fn kill_rerun(root: &Path, iteration: usize) {
    let point = Point {
        name: "BeforeCurrentSwap",
        op: "boot",
        scenario: Scenario::TrialOne,
        expected: Expect::Safe("CrashLoop", 2),
    };
    kill_at(root, &point).unwrap_or_else(|error| panic!("re-run #{iteration}: {error}"));
}

fn target_triple() -> &'static str {
    if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(target_arch = "x86_64", target_os = "macos")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_arch = "aarch64", target_os = "linux")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        "x86_64-unknown-linux-gnu"
    } else {
        "unknown-target"
    }
}

fn write_csv(rows: &[Run], iterations: usize) {
    let report = workspace_root().join("reports/store");
    std::fs::create_dir_all(&report).expect("reports dir");
    let path = report.join(format!("kill9_{}.csv", target_triple()));
    let mut text = String::from(
        "point,iteration,outcome,expected,activation,current,last_good,config_unchanged,\
         commit_ok,next_boot,next_boot_new_generation,safe_mode_reason,trial_attempt\n",
    );
    for row in rows {
        let line = row.csv_row();
        assert_eq!(line.split(',').count(), 13, "13 columns: {line}");
        text.push_str(&line);
        text.push('\n');
    }
    std::fs::write(&path, text).expect("write kill9 csv");
    // Gate: every declared point has exactly N rows, and the re-run adds N
    // rows under the same point key.
    for point in &POINTS {
        let count = rows.iter().filter(|row| row.point == point.name).count();
        let expected = if point.name == "BeforeCurrentSwap" {
            iterations * 2
        } else {
            iterations
        };
        assert_eq!(count, expected, "{} rows", point.name);
    }
    assert_eq!(rows.len(), POINTS.len() * iterations + iterations);
    eprintln!("kill9: wrote {} rows to {}", rows.len(), path.display());
}
