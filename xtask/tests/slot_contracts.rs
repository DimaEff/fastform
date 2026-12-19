//! Task 11 slot contract gate: `contracts/ui/slot-contract.schema.json`,
//! fixture matrix, seeded invalid/spoof rejection, `xtask codegen --check`
//! drift and handler/mutation arch-check boundaries.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// Repository root derived from the `xtask` manifest.
fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .expect("repository root resolves")
}

fn read_json(path: &Path) -> Value {
    let text =
        fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("parse {}: {error}", path.display()))
}

fn json_files(directory: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("read {}: {error}", directory.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    files
}

fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).expect("create directory");
    for entry in fs::read_dir(source).expect("read directory") {
        let entry = entry.expect("directory entry");
        let destination = target.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &destination);
        } else {
            fs::copy(entry.path(), destination).expect("copy file");
        }
    }
}

/// Copies the UI contracts and generated tokens into a throwaway root.
fn ui_fixture_tree() -> tempfile::TempDir {
    let root = repository_root();
    let directory = tempfile::tempdir().expect("temporary directory");
    copy_tree(
        &root.join("contracts/ui"),
        &directory.path().join("contracts/ui"),
    );
    let tokens_source = root.join("apps/ios/Sources/Shared/UI/Tokens/UiTokens.swift");
    let tokens_target = directory
        .path()
        .join("apps/ios/Sources/Shared/UI/Tokens/UiTokens.swift");
    fs::create_dir_all(tokens_target.parent().expect("tokens parent")).expect("tokens dir");
    fs::copy(tokens_source, tokens_target).expect("copy generated tokens");
    directory
}

fn run_codegen_check(root: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["codegen", "--check", "--root"])
        .arg(root)
        .output()
        .expect("xtask runs")
}

fn write_source(root: &Path, relative: &str, contents: &str) {
    let path = root.join("apps/ios/Sources").join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("source directory");
    }
    fs::write(path, contents).expect("write source");
}

#[test]
fn slot_contract_fixtures_validate_against_schema() {
    let root = repository_root();
    let schema_path = root.join("contracts/ui/slot-contract.schema.json");
    let schema = read_json(&schema_path);
    fastform_compose::schema::json_schema_validator(&schema)
        .unwrap_or_else(|error| panic!("slot-contract.schema.json must compile: {error}"));

    let directory = root.join("contracts/ui/fixtures/slot");
    let positives = json_files(&directory);
    assert!(
        positives.len() >= 21,
        "slot fixture matrix is present: {positives:?}"
    );
    for path in &positives {
        let value = read_json(path);
        xtask::codegen::validate_slot_contract(&root, &value)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    }

    let invalids = json_files(&directory.join("invalid"));
    assert!(
        invalids.len() >= 10,
        "seeded invalid slot fixtures are present"
    );
    for path in &invalids {
        let value = read_json(path);
        assert!(
            xtask::codegen::validate_slot_contract(&root, &value).is_err(),
            "{}: seeded invalid fixture passed validation",
            path.display()
        );
    }
}

#[test]
fn slot_contract_fixture_matrix_covers_required_scenarios() {
    let directory = repository_root().join("contracts/ui/fixtures/slot");
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut names = Vec::new();
    let mut outcomes = BTreeMap::new();
    for path in json_files(&directory) {
        let value = read_json(&path);
        let kind = value["kind"].as_str().expect("fixture kind").to_owned();
        *kinds.entry(kind.clone()).or_insert(0) += 1;
        let name = value["name"].as_str().expect("fixture name").to_owned();
        names.push(name.clone());
        if kind == "invocation" {
            outcomes.insert(
                name,
                value["expectation"]["result"]
                    .as_str()
                    .expect("expectation result")
                    .to_owned(),
            );
        }
    }
    assert_eq!(kinds.get("invocation"), Some(&19));
    assert_eq!(kinds.get("command_route_registry"), Some(&1));
    assert_eq!(kinds.get("telemetry_matrix"), Some(&1));
    for expected in [
        "render-ok",
        "command-ok",
        "tool-ok",
        "query-ok",
        "panel-request-render",
        "plugin-command-ok",
        "redaction-safe-diagnostic",
        "invalid-output",
        "invalid-effect",
        "invalid-input",
        "limit",
        "deadline-exceeded",
        "unresponsive",
        "trap",
        "panel-denies-apply-edit",
        "panel-denies-open-dialog",
        "panel-denies-focus",
        "panel-denies-persist-preference",
        "two-apply-edit-invalid-effect",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "missing fixture {expected}"
        );
    }
    for (name, expected) in [
        ("panel-denies-apply-edit", "denied"),
        ("panel-denies-open-dialog", "denied"),
        ("panel-denies-focus", "denied"),
        ("panel-denies-persist-preference", "denied"),
        ("two-apply-edit-invalid-effect", "invalid_effect"),
        ("deadline-exceeded", "deadline_exceeded"),
        ("unresponsive", "unresponsive"),
        ("trap", "trap"),
    ] {
        assert_eq!(
            outcomes.get(name).map(String::as_str),
            Some(expected),
            "{name}"
        );
    }
    let telemetry = read_json(&directory.join("telemetry-matrix.json"));
    assert_eq!(telemetry["outcomes"].as_array().map(Vec::len), Some(10));
    assert_eq!(telemetry["fields"].as_array().map(Vec::len), Some(18));
    assert_eq!(telemetry["ring"]["max_spans"], 1024);
    assert_eq!(telemetry["ring"]["max_bytes"], 262_144);
    assert_eq!(telemetry["ring"]["drop_policy"], "oldest");
    assert_eq!(telemetry["ring"]["network"], false);
    assert_eq!(telemetry["sampling"]["errors_percent"], 100);
    assert_eq!(telemetry["sampling"]["ok_percent_release"], 1);
    assert_eq!(telemetry["sampling"]["ok_percent_debug"], 100);
    assert_eq!(telemetry["span_on_every_path"], true);
}

#[test]
fn slot_contract_seeded_invalids_and_spoof_handlers_rejected() {
    let root = repository_root();
    let invalids = root.join("contracts/ui/fixtures/slot/invalid");
    for name in [
        "handler-spoof-telemetry.json",
        "handler-spoof-mutation.json",
        "telemetry-extra-payload.json",
    ] {
        let path = invalids.join(name);
        let value = read_json(&path);
        assert!(
            xtask::codegen::validate_slot_contract(&root, &value).is_err(),
            "{name} must be rejected"
        );
    }

    let directory = ui_fixture_tree();
    let clean = run_codegen_check(directory.path());
    assert!(
        clean.status.success(),
        "clean slot fixtures must pass codegen --check:\n{}",
        String::from_utf8_lossy(&clean.stderr)
    );

    // A seeded spoof handler copied into the positive directory fails the
    // codegen gate.
    let spoof_dir = directory.path().join("contracts/ui/fixtures/slot");
    let mut restored =
        fs::read_to_string(spoof_dir.join("render-ok.json")).expect("read render-ok");
    fs::write(
        spoof_dir.join("handler-spoof-telemetry.json"),
        fs::read_to_string(invalids.join("handler-spoof-telemetry.json")).expect("read spoof"),
    )
    .expect("seed spoof");
    let spoof = run_codegen_check(directory.path());
    assert!(
        !spoof.status.success(),
        "seeded spoof handler must fail codegen"
    );
    fs::remove_file(spoof_dir.join("handler-spoof-telemetry.json")).expect("remove spoof");

    // Mutating a valid fixture (deadline 0) also fails the codegen gate.
    let mutated = restored.replace("\"deadline_us\": 16000", "\"deadline_us\": 0");
    assert_ne!(restored, mutated, "render-ok deadline fixture is mutated");
    restored = mutated;
    fs::write(spoof_dir.join("render-ok.json"), &restored).expect("seed mutation");
    let mutation = run_codegen_check(directory.path());
    assert!(
        !mutation.status.success(),
        "mutated fixture must fail codegen"
    );
}

#[test]
fn slot_handler_and_mutation_boundaries_enforced() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    seed_handler_boundary_sources(root);

    let violations = xtask::ios::arch_check(root);
    let bad_handler: Vec<_> = violations
        .iter()
        .filter(|violation| {
            violation
                .path
                .to_string_lossy()
                .contains("BadHandler.swift")
        })
        .collect();
    assert!(
        bad_handler.iter().any(|violation| violation.line == 1),
        "handler FFI import must be flagged: {violations:?}"
    );
    for line in [4, 5, 6, 15] {
        assert!(
            bad_handler.iter().any(|violation| violation.line == line),
            "BadHandler.swift line {line} must be flagged: {violations:?}"
        );
    }
    assert!(
        violations.iter().any(|violation| {
            violation.path.to_string_lossy().contains("BadPlugin.swift") && violation.line == 3
        }),
        "fatalError in a plugin must be flagged: {violations:?}"
    );
    assert!(
        !violations.iter().any(|violation| violation
            .path
            .to_string_lossy()
            .contains("GoodHandler.swift")),
        "a clean handler must pass: {violations:?}"
    );

    let repository = repository_root();
    let real = xtask::ios::arch_check(&repository);
    assert!(
        real.is_empty(),
        "repository arch-check must stay clean: {real:?}"
    );
    assert_repository_mutation_boundary(&repository);
}

fn seed_handler_boundary_sources(root: &Path) {
    write_source(
        root,
        "Shared/Contracts/SlotHandler.swift",
        "protocol SlotHandler {\n    func handle(_ input: Int)\n}\n",
    );
    write_source(
        root,
        "Shared/FFI/FastForm.swift",
        "final class FastForm {}\n",
    );
    write_source(
        root,
        "Shared/State/EffectApplier.swift",
        "final class EffectApplier {\n    let document: DocumentEditing\n    init(document: DocumentEditing) { self.document = document }\n}\n",
    );
    write_source(
        root,
        "Features/Tools/BadHandler.swift",
        "import Shared.FFI\n\nfinal class BadHandler {\n    let editing: DocumentEditing\n    let applier: EffectApplier\n    let telemetry: SlotTelemetry\n\n    init(editing: DocumentEditing, applier: EffectApplier, telemetry: SlotTelemetry) {\n        self.editing = editing\n        self.applier = applier\n        self.telemetry = telemetry\n    }\n\n    func crash() {\n        fatalError(\"boom\")\n    }\n}\n",
    );
    write_source(
        root,
        "Features/Tools/BadPlugin.swift",
        "final class BadPlugin {\n    func crash() {\n        fatalError(\"boom\")\n    }\n}\n",
    );
    write_source(
        root,
        "Features/Tools/GoodHandler.swift",
        "struct GoodHandler {\n    let count: Int\n}\n",
    );
}

/// Contracts/State never mention FFI or raw change-set types; only
/// `EffectApplier` invokes the `DocumentEditing` mutation boundary.
fn assert_repository_mutation_boundary(repository: &Path) {
    let mut apply_callers = Vec::new();
    for directory in ["Shared/Contracts", "Shared/State"] {
        for path in swift_files(&repository.join("apps/ios/Sources").join(directory)) {
            let text = fs::read_to_string(&path).expect("read Swift source");
            let relative = path
                .strip_prefix(repository)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let without_proposal = text
                .replace("ChangeSetProposal", "")
                .replace("requestChangeSet", "")
                .replace("allowsRequestChangeSet", "");
            for forbidden in [
                "FfEdit",
                "FfObjId",
                "FfTransform",
                "FfArrange",
                "FfTool",
                "commitStroke",
                "import Shared.FFI",
            ] {
                assert!(
                    !text.contains(forbidden),
                    "{relative} must not reference {forbidden}"
                );
            }
            assert!(
                !without_proposal.contains("ChangeSet"),
                "{relative} must not reference a raw host ChangeSet"
            );
            if text.contains("document.apply(") {
                apply_callers.push(relative);
            }
        }
    }
    assert_eq!(
        apply_callers,
        ["apps/ios/Sources/Shared/State/EffectApplier.swift"],
        "EffectApplier is the unique slot-effect mutation path"
    );
}

fn swift_files(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(directory) {
        let entry = entry.expect("source tree walks");
        if entry.file_type().is_file() && entry.path().extension().is_some_and(|ext| ext == "swift")
        {
            files.push(entry.into_path());
        }
    }
    files.sort();
    files
}
