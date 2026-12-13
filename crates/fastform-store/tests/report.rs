//! The human-facing report model and its pure renderer (`design/47 §5.4`).
//!
//! The golden snapshot is committed as JSON. It deliberately does not use
//! `insta`'s external `.snap`: the project forbids an agent from blessing a
//! snapshot, while a golden `.json` fixture under `tests/fixtures` is reviewed
//! in the pull request exactly like any other test asset.

use fastform_api::{PluginId, PluginRef, PrefixVersion};
use fastform_store::{
    Activation, AvailableAction, BootReport, DisabledPlugin, DisabledReason, FailureRecord,
    GenerationId, QuarantineEntry, QuarantineReason, Recovery, RecoveryKind, SafeAction, SafeMode,
    SafeModeReason, StoreWarning, render_report,
};

const GOLDEN: &str = include_str!("fixtures/boot_report_safe_mode.json");
/// BLAKE3 of the golden JSON fixture.
///
/// The pin turns every edit of the fixture into a two-place diff a reviewer
/// can see. It is not a bless: before the M3 package closes a human must
/// re-bless the golden (`GOLDEN_BLESS=human`), and an agent must never update
/// this constant on its own.
const GOLDEN_BLAKE3: &str = "cee35dd580a8f44d32cf1e5a84f47e8f4d2ebc0f76c3986f6c36bac1faf16c0a";
/// Exact expected renderer output for the golden report.
const GOLDEN_TEXT: &str = include_str!("fixtures/boot_report_safe_mode.txt");

fn gid(value: u32) -> GenerationId {
    GenerationId::new(value).expect("valid generation")
}

fn plugin_id(text: &str) -> PluginId {
    PluginId::new(text).expect("valid plugin id")
}

fn version() -> PrefixVersion {
    PrefixVersion::new(1, 3, 0)
}

fn plugin_ref() -> PluginRef {
    PluginRef {
        id: plugin_id("com.example.brush.pencil-texture"),
        version: version(),
    }
}

fn actions() -> Vec<AvailableAction> {
    vec![
        AvailableAction {
            action: SafeAction::DisableThirdParty,
            available: true,
            unavailable_reason: None,
        },
        AvailableAction {
            action: SafeAction::RollbackLastGood,
            available: true,
            unavailable_reason: None,
        },
        AvailableAction {
            action: SafeAction::ExportDiagnostics,
            available: true,
            unavailable_reason: None,
        },
    ]
}

/// A deterministic safe-mode report: fixed ids, fixed timestamps, no paths.
fn fixture_safe_mode_report() -> BootReport {
    let failed = gid(7);
    let last_good = gid(6);
    BootReport {
        boot_version: 1,
        activation: Activation::SafeMode(SafeMode {
            reason: SafeModeReason::CrashLoop,
            failed_generation: Some(failed),
            last_good: Some(last_good),
            disabled: vec![DisabledPlugin {
                id: plugin_id("com.example.brush.pencil-texture"),
                version: version(),
                reason: DisabledReason::Quarantined,
            }],
            attempts: 2,
            available_actions: actions(),
        }),
        generation: Some(failed),
        last_good: Some(last_good),
        recovered: vec![Recovery {
            kind: RecoveryKind::FellBackToLastGood,
            generation: Some(last_good),
            plugin: None,
            detail: String::from("fallback to last-good; current repaired"),
        }],
        quarantined: vec![QuarantineEntry {
            id: plugin_id("com.example.brush.pencil-texture"),
            version: version(),
            reason: QuarantineReason::HealthFailed,
            first_seen_at_unix: 1_790_000_000,
            failures: 2,
        }],
        skipped: Vec::new(),
        warnings: vec![StoreWarning::new(
            "store.dir_fsync",
            "directory fsync is unsupported on this filesystem",
        )],
        last_failure: Some(FailureRecord {
            code: "store.activation.health",
            plugin: Some(plugin_ref()),
            generation: Some(failed),
            attempts: 2,
            detail: String::from("health check failed"),
            at_unix: 1_790_000_000,
            at: String::from("2026-09-21T00:00:00Z"),
        }),
        available_actions: actions(),
        rollback: None,
    }
}

#[test]
fn golden_boot_report_safe_mode() {
    let report = fixture_safe_mode_report();

    let golden: serde_json::Value = serde_json::from_str(GOLDEN).expect("golden json");
    let actual = serde_json::to_value(&report).expect("report json");
    assert_eq!(actual, golden);

    let text = render_report(&report);
    assert_eq!(text, GOLDEN_TEXT, "the rendered report drifted");
    // Substring checks remain as readable supplements to the exact match.
    assert!(text.contains("Поколение 7 не запустилось"), "{text}");
    assert!(text.contains("Безопасный режим"), "{text}");
    assert!(text.contains("Доступно:"), "{text}");
}

#[test]
fn golden_fixture_is_pinned_for_human_bless() {
    let digest = blake3::hash(GOLDEN.as_bytes()).to_hex().to_string();
    assert_eq!(
        digest, GOLDEN_BLAKE3,
        "the golden JSON changed; only a human may re-bless it (GOLDEN_BLESS=human)"
    );
}

#[test]
fn report_fields_are_derived_from_state_not_free_text() {
    let report = fixture_safe_mode_report();
    let Activation::SafeMode(safe_mode) = &report.activation else {
        panic!("not safe mode");
    };
    assert_eq!(report.generation, safe_mode.failed_generation);
    assert_eq!(safe_mode.reason, SafeModeReason::CrashLoop);
    assert!(report.last_failure.is_some());
    assert_ne!(report.available_actions.len(), 0);
}

#[test]
fn boot_report_roundtrips_through_json() {
    let report = fixture_safe_mode_report();
    let text = serde_json::to_string(&report).expect("serialize report");
    let back: BootReport = serde_json::from_str(&text).expect("deserialize report");
    assert_eq!(back, report);
}

#[test]
fn render_report_lists_disabled_plugins_and_actions() {
    let text = render_report(&fixture_safe_mode_report());
    assert!(
        text.contains("com.example.brush.pencil-texture 1.3.0"),
        "{text}"
    );
    assert!(text.contains("отключить все сторонние"), "{text}");
    assert!(text.contains("откатиться на 6"), "{text}");
    assert!(text.contains("экспорт диагностики"), "{text}");
}

#[test]
fn render_report_marks_unavailable_actions() {
    let mut report = fixture_safe_mode_report();
    let mut safe_mode = SafeMode {
        reason: SafeModeReason::NoUsableGeneration,
        failed_generation: None,
        last_good: None,
        disabled: Vec::new(),
        attempts: 0,
        available_actions: vec![
            AvailableAction {
                action: SafeAction::RollbackLastGood,
                available: false,
                unavailable_reason: Some(fastform_store::ActionUnavailable::NoLastGood),
            },
            AvailableAction {
                action: SafeAction::DisableThirdParty,
                available: false,
                unavailable_reason: Some(fastform_store::ActionUnavailable::NoThirdParty),
            },
        ],
    };
    safe_mode.available_actions.push(AvailableAction {
        action: SafeAction::ExportDiagnostics,
        available: true,
        unavailable_reason: None,
    });
    report.activation = Activation::SafeMode(safe_mode.clone());
    report
        .available_actions
        .clone_from(&safe_mode.available_actions);
    report.last_good = None;
    report.generation = None;

    let text = render_report(&report);
    assert!(text.contains("нет last-good"), "{text}");
    assert!(text.contains("нет сторонних плагинов"), "{text}");
}
