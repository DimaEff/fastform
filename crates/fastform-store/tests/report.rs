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

mod diagnostics {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use fastform_api::{PluginId, PrefixVersion};
    use fastform_store::{
        BundleInventory, FixedClock, GenerationId, GenerationManifest, GenerationPlugin, Hash,
        ManifestPlugin, OpenOptions, ProfileName, Reason, SourceClass, Store, StoreError,
        bytes_hash, target_set_hash,
    };

    const NOW: u64 = 1_790_000_000;
    const SENTINEL: &str = "SENTINEL-SECRET-42";

    struct Fixture {
        root: tempfile::TempDir,
        store: Store,
    }

    impl Fixture {
        fn root(&self) -> &Path {
            self.root.path()
        }

        fn profile(&self) -> &Path {
            self.store.profile_dir()
        }

        fn state(&self) -> PathBuf {
            self.profile().join("state")
        }
    }

    fn open() -> Fixture {
        let root = tempfile::tempdir().expect("tempdir");
        let clock = Arc::new(FixedClock::new(NOW));
        let store = Store::open_with_clock(
            root.path(),
            ProfileName::new("default").expect("profile"),
            BundleInventory::empty(),
            &OpenOptions {
                allow_local_sources: true,
            },
            clock,
        )
        .expect("open store");
        Fixture { root, store }
    }

    fn hash(byte: u8) -> Hash {
        Hash::from_bytes([byte; 32])
    }

    fn manifest_plugin(
        id: &str,
        version: PrefixVersion,
        source: SourceClass,
        enabled: bool,
    ) -> ManifestPlugin {
        ManifestPlugin {
            id: PluginId::new(id).expect("plugin id"),
            version,
            source,
            tier_label: String::from("local"),
            required: false,
            enabled,
            api_level: 1,
            artifact_hash: hash(90),
            tree_hash: hash(91),
            interfaces: Vec::new(),
            capabilities: Vec::new(),
            dependencies: Vec::new(),
            optional_dependencies: Vec::new(),
            settings_hash: hash(92),
            signature_key_id: None,
            signature_hash: None,
        }
    }

    fn seed_generation(
        fixture: &Fixture,
        value: u32,
        plugin_id: &str,
        source: SourceClass,
        enabled: bool,
    ) {
        let id = GenerationId::new(value).expect("generation");
        let plugins = vec![manifest_plugin(
            plugin_id,
            PrefixVersion::new(1, 0, 0),
            source,
            enabled,
        )];
        let target: Vec<GenerationPlugin> = plugins.iter().map(GenerationPlugin::from).collect();
        let manifest = GenerationManifest {
            gen_version: 1,
            r#gen: id,
            parent_gen: None,
            created_at: String::from("2026-09-21T00:00:00Z"),
            host_api: 1,
            config_hash: hash(1),
            lock_hash: hash(2),
            config_bytes_hash: bytes_hash(b"config"),
            lock_bytes_hash: bytes_hash(b"lock"),
            quarantine_hash: hash(3),
            target_set_hash: target_set_hash(&target),
            reason: Reason::Boot,
            plugins,
        };
        let dir = fixture.profile().join("generations").join(id.to_string());
        std::fs::create_dir_all(&dir).expect("generation dir");
        std::fs::write(
            dir.join("generation.toml"),
            manifest.to_toml().expect("generation toml"),
        )
        .expect("generation.toml");
        std::fs::write(dir.join("config.toml"), b"config").expect("config");
        std::fs::write(dir.join("lock.toml"), b"lock").expect("lock");
    }

    fn seed_quarantine(fixture: &Fixture, entries: &serde_json::Value) {
        std::fs::write(
            fixture.state().join("quarantine.json"),
            serde_json::to_vec(entries).expect("quarantine json"),
        )
        .expect("quarantine.json");
    }

    fn seed_broken(fixture: &Fixture, value: u32, code: &str, detail: &str) {
        let record = serde_json::json!({
            "generation": value,
            "code": code,
            "detail": detail,
        });
        std::fs::write(
            fixture
                .state()
                .join("broken")
                .join(format!("{value:06}.json")),
            serde_json::to_vec(&record).expect("broken json"),
        )
        .expect("broken record");
    }

    fn seed_sentinel_marker(fixture: &Fixture) {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/diagnostics_sentinel.json");
        std::fs::copy(source, fixture.state().join("boot.json")).expect("boot.json");
    }

    fn export(fixture: &Fixture, directory: &Path, name: &str) -> PathBuf {
        let out = directory.join(name);
        fixture
            .store
            .export_diagnostics(&out)
            .expect("export diagnostics");
        out
    }

    fn export_text(fixture: &Fixture, directory: &Path) -> String {
        let out = export(fixture, directory, "diagnostics.json");
        std::fs::read_to_string(out).expect("diagnostics text")
    }

    fn assert_keys(value: &serde_json::Value, allowed: &[&str], context: &str) {
        for key in value.as_object().expect("object").keys() {
            assert!(
                allowed.contains(&key.as_str()),
                "{context}: unexpected key `{key}`"
            );
        }
    }

    fn assert_allowed_keys(json: &serde_json::Value) {
        assert_document_keys(json);
        assert_boot_keys(json);
        assert_generation_keys(json);
        assert_error_keys(json);
    }

    fn assert_document_keys(json: &serde_json::Value) {
        assert_keys(
            json,
            &[
                "diagnostics_version",
                "generated_at_unix",
                "generated_at",
                "versions",
                "boot",
                "generations",
                "quarantine",
                "last_failure",
                "broken",
                "inventory",
            ],
            "document",
        );
        assert_keys(
            &json["versions"],
            &["boot", "generation", "manifest_schema"],
            "versions",
        );
    }

    fn assert_boot_keys(json: &serde_json::Value) {
        assert_keys(
            &json["boot"],
            &[
                "marker",
                "boot_version",
                "activation",
                "pointers",
                "current",
                "last_good",
                "trial",
                "safe_mode",
            ],
            "boot",
        );
        if !json["boot"]["trial"].is_null() {
            assert_keys(
                &json["boot"]["trial"],
                &[
                    "target",
                    "attempt",
                    "max_attempts",
                    "started_at_unix",
                    "cause",
                    "rollback_to",
                ],
                "trial",
            );
        }
        if !json["boot"]["safe_mode"].is_null() {
            assert_keys(
                &json["boot"]["safe_mode"],
                &["reason", "since_unix", "source", "attempts"],
                "safe_mode",
            );
        }
    }

    fn assert_generation_keys(json: &serde_json::Value) {
        for generation in json["generations"].as_array().expect("generations") {
            assert_keys(
                generation,
                &[
                    "generation",
                    "gen_version",
                    "created_at",
                    "reason",
                    "target_set_hash",
                    "broken",
                    "plugins",
                    "plugins_truncated",
                ],
                "generation",
            );
            for plugin in generation["plugins"].as_array().expect("plugins") {
                assert_keys(
                    plugin,
                    &["id", "version", "source", "enabled", "required"],
                    "plugin",
                );
            }
        }
    }

    fn assert_error_keys(json: &serde_json::Value) {
        assert_keys(&json["quarantine"], &["status", "entries"], "quarantine");
        for entry in json["quarantine"]["entries"]
            .as_array()
            .expect("quarantine entries")
        {
            assert_keys(
                entry,
                &["id", "version", "reason", "first_seen_at_unix", "failures"],
                "quarantine entry",
            );
        }
        if !json["last_failure"].is_null() {
            assert_keys(
                &json["last_failure"],
                &[
                    "code",
                    "i18n_key",
                    "plugin",
                    "generation",
                    "attempts",
                    "at_unix",
                    "at",
                    "detail",
                ],
                "last_failure",
            );
            if !json["last_failure"]["plugin"].is_null() {
                assert_keys(
                    &json["last_failure"]["plugin"],
                    &["id", "version"],
                    "last_failure.plugin",
                );
            }
        }
        for broken in json["broken"].as_array().expect("broken") {
            assert_keys(
                broken,
                &["generation", "code", "i18n_key", "detail"],
                "broken",
            );
        }
        assert_keys(
            &json["inventory"],
            &[
                "generations",
                "plugins",
                "quarantined",
                "broken",
                "third_party",
                "truncated",
                "unreadable",
            ],
            "inventory",
        );
        assert_keys(
            &json["inventory"]["truncated"],
            &["generations", "plugins", "broken"],
            "inventory.truncated",
        );
        assert_keys(
            &json["inventory"]["unreadable"],
            &["generations", "broken"],
            "inventory.unreadable",
        );
    }

    #[test]
    fn diagnostics_redacts_sentinel_secret() {
        let fixture = open();
        seed_sentinel_marker(&fixture);
        let out_dir = tempfile::tempdir().expect("out dir");

        let text = export_text(&fixture, out_dir.path());
        assert!(!text.contains(SENTINEL), "{text}");
        assert!(text.contains("[redacted]"), "{text}");

        let json: serde_json::Value = serde_json::from_str(&text).expect("diagnostics json");
        assert_eq!(json["last_failure"]["detail"], "[redacted]");
    }

    #[test]
    fn diagnostics_rejects_free_text_codes() {
        let fixture = open();
        let marker = serde_json::json!({
            "boot_version": 1,
            "trial": null,
            "last_good": null,
            "safe_mode": null,
            "last_failure": {
                "code": SENTINEL,
                "plugin": null,
                "generation": null,
                "attempts": 1,
                "detail": SENTINEL,
                "at_unix": NOW,
                "at": SENTINEL,
                "private_key": SENTINEL
            }
        });
        std::fs::write(
            fixture.state().join("boot.json"),
            serde_json::to_vec(&marker).expect("marker json"),
        )
        .expect("boot.json");
        std::fs::write(
            fixture.state().join("broken/000001.json"),
            serde_json::to_vec(&serde_json::json!({
                "generation": 1,
                "code": SENTINEL,
                "detail": SENTINEL,
                "private_key": SENTINEL
            }))
            .expect("broken json"),
        )
        .expect("broken record");
        let out_dir = tempfile::tempdir().expect("out dir");

        let text = export_text(&fixture, out_dir.path());
        let json: serde_json::Value = serde_json::from_str(&text).expect("diagnostics json");
        assert!(!text.contains(SENTINEL), "{text}");
        assert!(!text.contains("private_key"), "{text}");
        assert_allowed_keys(&json);
        assert_eq!(json["last_failure"]["code"], "store.unknown");
        assert_eq!(json["last_failure"]["i18n_key"], "error.store.unknown");
        assert!(json["last_failure"]["at"].is_null(), "{text}");
        assert_eq!(json["broken"][0]["code"], "store.unknown");
    }

    #[test]
    fn diagnostics_keeps_structural_tombstone_codes() {
        let fixture = open();
        seed_broken(
            &fixture,
            4,
            "store.tree_hash_mismatch",
            "tree bytes differ from the manifest",
        );
        let out_dir = tempfile::tempdir().expect("out dir");

        let text = export_text(&fixture, out_dir.path());
        let json: serde_json::Value = serde_json::from_str(&text).expect("diagnostics json");
        assert_eq!(json["broken"][0]["code"], "store.tree_hash_mismatch");
        assert_eq!(
            json["broken"][0]["i18n_key"],
            "error.store.tree_hash_mismatch"
        );
        assert_eq!(json["inventory"]["broken"], 1);
    }

    #[test]
    fn diagnostics_counters_cover_all_generations() {
        let fixture = open();
        for value in 1..=257 {
            seed_generation(&fixture, value, "com.example.a", SourceClass::Builtin, true);
        }
        let out_dir = tempfile::tempdir().expect("out dir");

        let text = export_text(&fixture, out_dir.path());
        let json: serde_json::Value = serde_json::from_str(&text).expect("diagnostics json");
        let generations = json["generations"].as_array().expect("generations");
        assert_eq!(generations.len(), 256, "the array is bounded");
        assert_eq!(generations[0]["generation"], 2, "the newest 256 are kept");
        assert_eq!(json["inventory"]["generations"], 257);
        assert_eq!(json["inventory"]["plugins"], 257, "counters are not capped");
        assert_eq!(json["inventory"]["third_party"], 0);
        assert_eq!(json["inventory"]["truncated"]["generations"], true);
        assert_eq!(json["inventory"]["truncated"]["plugins"], false);
    }

    #[test]
    fn diagnostics_survives_unreadable_sources() {
        let fixture = open();
        let broken = fixture.state().join("broken");
        std::fs::remove_dir_all(&broken).expect("remove broken dir");
        std::fs::write(&broken, b"not a directory").expect("broken file");
        let generations = fixture.profile().join("generations");
        std::fs::remove_dir_all(&generations).expect("remove generations dir");
        std::fs::write(&generations, b"not a directory").expect("generations file");
        let out_dir = tempfile::tempdir().expect("out dir");

        let text = export_text(&fixture, out_dir.path());
        let json: serde_json::Value = serde_json::from_str(&text).expect("diagnostics json");
        assert_eq!(json["inventory"]["unreadable"]["generations"], true);
        assert_eq!(json["inventory"]["unreadable"]["broken"], true);
        assert_eq!(
            json["generations"].as_array().expect("generations").len(),
            0
        );
        assert_eq!(json["broken"].as_array().expect("broken").len(), 0);
    }

    #[test]
    fn diagnostics_allowlisted_fields_only() {
        let fixture = open();
        seed_generation(&fixture, 1, "com.example.a", SourceClass::Builtin, true);
        seed_generation(&fixture, 2, "com.example.b", SourceClass::File, false);
        seed_quarantine(
            &fixture,
            &serde_json::json!([
                {
                    "id": "com.example.b",
                    "version": "1.0.0",
                    "reason": "manual",
                    "first_seen_at_unix": NOW,
                    "failures": 1
                }
            ]),
        );
        seed_broken(&fixture, 2, "store.broken_generation", "DETAIL-SECRET-99");
        seed_sentinel_marker(&fixture);
        let out_dir = tempfile::tempdir().expect("out dir");

        let text = export_text(&fixture, out_dir.path());
        let json: serde_json::Value = serde_json::from_str(&text).expect("diagnostics json");
        assert_allowed_keys(&json);

        for forbidden in ["config_toml", "lock_toml", "private_key", "health_log"] {
            assert!(json.get(forbidden).is_none(), "{forbidden} leaked: {text}");
        }
        assert!(!text.contains("DETAIL-SECRET-99"), "{text}");
        assert!(!text.contains(SENTINEL), "{text}");
        assert!(
            !text.contains(fixture.root().to_str().expect("utf-8 root")),
            "diagnostics must not leak the $APP_DATA path: {text}"
        );
    }

    #[test]
    fn diagnostics_export_refuses_app_data_path() {
        let fixture = open();
        for inside in [
            fixture.root().join("diagnostics.json"),
            fixture.profile().join("diagnostics.json"),
            fixture.state().join("diagnostics.json"),
            fixture.root().join("data").join("diagnostics.json"),
            fixture.root().join("sub/../diagnostics.json"),
        ] {
            assert_eq!(
                fixture.store.export_diagnostics(&inside),
                Err(StoreError::DiagnosticsRefused),
                "{}",
                inside.display()
            );
            assert!(!inside.exists(), "{}", inside.display());
        }
        assert_eq!(
            fixture.store.export_diagnostics(fixture.root()),
            Err(StoreError::DiagnosticsRefused)
        );
    }

    #[cfg(unix)]
    #[test]
    fn diagnostics_file_mode_0600() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = open();
        let out_dir = tempfile::tempdir().expect("out dir");
        let out = export(&fixture, out_dir.path(), "diagnostics.json");
        let mode = std::fs::metadata(out)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn diagnostics_refuses_existing_file() {
        let fixture = open();
        let out_dir = tempfile::tempdir().expect("out dir");
        let occupied = out_dir.path().join("diagnostics.json");
        std::fs::write(&occupied, b"occupied").expect("occupied");

        assert_eq!(
            fixture.store.export_diagnostics(&occupied),
            Err(StoreError::DiagnosticsRefused)
        );
        assert_eq!(
            std::fs::read(&occupied).expect("unchanged"),
            b"occupied",
            "an existing file must never be overwritten"
        );

        let missing_parent = out_dir.path().join("missing/diagnostics.json");
        assert_eq!(
            fixture.store.export_diagnostics(&missing_parent),
            Err(StoreError::DiagnosticsRefused)
        );
        assert!(!missing_parent.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = out_dir.path().join("link.json");
            symlink(out_dir.path().join("elsewhere.json"), &link).expect("symlink");
            assert_eq!(
                fixture.store.export_diagnostics(&link),
                Err(StoreError::DiagnosticsRefused)
            );
        }
    }

    #[test]
    fn diagnostics_last_errors_source_defined() {
        let fixture = open();
        seed_generation(&fixture, 7, "com.example.a", SourceClass::Builtin, true);
        seed_broken(
            &fixture,
            3,
            "store.broken_generation",
            "BROKEN-DETAIL-SECRET-77",
        );
        seed_sentinel_marker(&fixture);
        std::fs::write(fixture.state().join("health.log"), b"HEALTH-LOG-SECRET-77")
            .expect("health.log");
        let out_dir = tempfile::tempdir().expect("out dir");

        let text = export_text(&fixture, out_dir.path());
        let json: serde_json::Value = serde_json::from_str(&text).expect("diagnostics json");
        assert!(json["last_failure"].is_object(), "{text}");
        assert_eq!(json["broken"].as_array().expect("broken").len(), 1);
        assert!(json.get("health_log").is_none(), "{text}");
        assert!(!text.contains("HEALTH-LOG-SECRET-77"), "{text}");
        assert!(!text.contains("BROKEN-DETAIL-SECRET-77"), "{text}");
        assert_eq!(json["broken"][0]["generation"], 3);
    }

    #[test]
    fn diagnostics_are_deterministic_and_ordered() {
        let fixture = open();
        seed_generation(&fixture, 3, "com.example.c", SourceClass::File, true);
        seed_generation(&fixture, 1, "com.example.a", SourceClass::Builtin, true);
        seed_generation(&fixture, 2, "com.example.b", SourceClass::Local, true);
        seed_quarantine(
            &fixture,
            &serde_json::json!([
                {
                    "id": "com.example.z",
                    "version": "1.0.0",
                    "reason": "manual",
                    "first_seen_at_unix": NOW,
                    "failures": 1
                },
                {
                    "id": "com.example.a",
                    "version": "1.0.0",
                    "reason": "health_failed",
                    "first_seen_at_unix": NOW,
                    "failures": 2
                }
            ]),
        );
        let first_dir = tempfile::tempdir().expect("first out");
        let second_dir = tempfile::tempdir().expect("second out");

        let first = std::fs::read(export(&fixture, first_dir.path(), "diagnostics.json"))
            .expect("first export");
        let second = std::fs::read(export(&fixture, second_dir.path(), "diagnostics.json"))
            .expect("second export");
        assert_eq!(first, second, "diagnostics must be deterministic");

        let json: serde_json::Value = serde_json::from_slice(&first).expect("json");
        let generations: Vec<u64> = json["generations"]
            .as_array()
            .expect("generations")
            .iter()
            .map(|entry| entry["generation"].as_u64().expect("generation id"))
            .collect();
        assert_eq!(generations, vec![1, 2, 3]);
        let quarantined: Vec<&str> = json["quarantine"]["entries"]
            .as_array()
            .expect("quarantine entries")
            .iter()
            .map(|entry| entry["id"].as_str().expect("id"))
            .collect();
        assert_eq!(quarantined, vec!["com.example.a", "com.example.z"]);
    }

    #[test]
    fn diagnostics_report_mode_can_export() {
        let fixture = open();
        seed_generation(&fixture, 1, "com.example.a", SourceClass::Builtin, true);
        let report = Store::open_for_report(
            fixture.root(),
            ProfileName::new("default").expect("profile"),
        )
        .expect("report mode");
        let out_dir = tempfile::tempdir().expect("out dir");
        let out = out_dir.path().join("diagnostics.json");

        report.export_diagnostics(&out).expect("export from report");
        let text = std::fs::read_to_string(out).expect("diagnostics text");
        assert!(text.contains("com.example.a"), "{text}");
    }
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
