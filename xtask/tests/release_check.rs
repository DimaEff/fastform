//! `xtask release-check` gates (`design/50 §12.4`, WP M5b-04).
//!
//! Every test builds a throwaway repository tree under a `TempDir`; no device
//! numbers or human artifacts are fabricated in the real repository.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tempfile::TempDir;
use walkdir::WalkDir;

use xtask::release_check::{External, HONESTY, Report, Signature, Status, check};

/// Repository root of the real checkout (for copying committed contract files).
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask is directly under the repository root")
        .to_path_buf()
}

fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn tree_digest_and_size(dir: &Path) -> (String, usize) {
    let mut files = WalkDir::new(dir)
        .into_iter()
        .map(|entry| entry.expect("walk fixture tree"))
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            let relative = entry
                .path()
                .strip_prefix(dir)
                .expect("relative")
                .to_string_lossy()
                .replace('\\', "/");
            (relative, entry.path().to_path_buf())
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let mut bytes = Vec::new();
    let mut size = 0usize;
    for (relative, file) in files {
        bytes.extend_from_slice(relative.as_bytes());
        bytes.push(0);
        let content = std::fs::read(&file).expect("read tree file");
        size += content.len();
        bytes.extend_from_slice(&content);
        bytes.push(0);
    }
    (sha256_hex(&bytes), size)
}

fn status(report: &Report, id: &str) -> Status {
    report
        .gate(id)
        .unwrap_or_else(|| {
            panic!(
                "gate `{id}` missing; present: {:?}",
                report.gates.iter().map(|gate| gate.id).collect::<Vec<_>>()
            )
        })
        .status
}

fn assert_gate_no_go(report: &Report, id: &str) {
    assert_eq!(
        status(report, id),
        Status::NoGo,
        "gate `{id}` must be NO-GO; detail: {}",
        report
            .gate(id)
            .map_or("missing", |gate| gate.detail.as_str())
    );
    assert!(!report.is_go(), "report must not be GO");
}

fn assert_gate_ok(report: &Report, id: &str) {
    let gate = report
        .gate(id)
        .unwrap_or_else(|| panic!("gate `{id}` missing"));
    assert_eq!(
        gate.status,
        Status::Ok,
        "gate `{id}` must be ok; detail: {}",
        gate.detail
    );
}

fn assert_go(report: &Report) {
    assert!(
        report.is_go(),
        "fixture baseline must be GO; failed gates: {:#?}",
        report
            .gates
            .iter()
            .filter(|gate| gate.status != Status::Ok)
            .collect::<Vec<_>>()
    );
}

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let fixture = Self { dir };
        fixture.populate();
        fixture
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) {
        let path = self.root().join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, bytes).unwrap_or_else(|error| panic!("write {rel}: {error}"));
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root().join(rel))
            .unwrap_or_else(|error| panic!("read {rel}: {error}"))
    }

    fn report(&self) -> Report {
        check(self.root(), false, &External::all_ok())
    }

    fn report_with(&self, external: &External) -> Report {
        check(self.root(), false, external)
    }

    fn populate(&self) {
        self.write_abi();
        self.write_golden();
        self.write_device();
        self.write_host();
        self.write_milestone();
        self.write_app_bundle();
        self.write_mutants(&baseline_report());
    }

    fn write_abi(&self) {
        self.write(
            "crates/fastform-ffi/src/lib.rs",
            "pub const FF_API_VERSION: u32 = 3;\n",
        );
        self.write(
            "contracts/ffi/fastform.h",
            r#"#ifndef FASTFORM_FFI_H
#define FASTFORM_FFI_H
uint32_t ff_api_version(void);
_Static_assert(sizeof(FfSample) == 32, "FfSample must be 32 bytes");
_Static_assert(sizeof(FfVertex) == 24, "FfVertex must be 24 bytes");
_Static_assert(sizeof(FfObjId) == 16, "FfObjId must be 16 bytes");
_Static_assert(sizeof(FfBrushParams) == 16, "FfBrushParams must be 16 bytes");
_Static_assert(sizeof(FfDrawBatch) == 16, "FfDrawBatch must be 16 bytes");
#endif
"#,
        );
        self.write(
            "contracts/wit/document.wit",
            r"package fastform:api@1.1.0;

interface types {
  variant tool-error {
    invalid-argument,
    limit-exceeded,
    unsupported,
    internal,
  }
}
",
        );
        self.write(
            "contracts/wit/selection.wit",
            r"package fastform:api@1.1.0;

interface selection {
  use types.{tool-error};

  resource selection-session {
    commit: func() -> result<u32, tool-error>;
  }
}
",
        );
        let crash = repo_root().join("contracts/schema/crash.json");
        self.write(
            "contracts/schema/crash.json",
            std::fs::read(&crash).expect("read committed crash schema"),
        );
        self.write(
            "crates/fastform-api/src/cbor/decode.rs",
            "fn check(format_version: u16) {\n    if format_version > 1 {}\n    if format_version != 1 {}\n}\n",
        );
        self.write(
            "crates/fastform-api/src/cbor/container.rs",
            "const CONTAINER_VERSION: u16 = 1;\n",
        );
    }

    fn write_golden(&self) {
        let doc = b"fixture-golden-document-v1\n";
        let doc_hash = blake3_hex(doc);
        self.write("golden/documents/doc.fastform", doc);
        let manifest = format!("{doc_hash}  documents/doc.fastform\n");
        self.write("golden/manifest.blake3", &manifest);
        let canvas =
            r#"{"schema":"fastform.canvas.golden/1","backend":"ios","human_bless":"blessed"}"#;
        self.write("apps/ios/Tests/Conformance/canvas-golden-ios.json", canvas);
        let record = json!({
            "schema": "fastform.golden-bless/1",
            "blessed_by": "human",
            "blessed_at": "2026-12-21",
            "manifest_blake3": blake3_hex(manifest.as_bytes()),
            "documents": { "documents/doc.fastform": doc_hash },
            "canvas_human_bless": "blessed",
            "canvas_golden_sha256": sha256_hex(canvas.as_bytes()),
        });
        self.write(
            "reports/ios/golden-bless.json",
            serde_json::to_string_pretty(&record).expect("golden bless json"),
        );
    }

    fn write_device(&self) {
        let mut metrics = String::from("run,target,metric,scope,sample,duration_ns\n");
        let groups: &[(&str, &str, usize, u64)] = &[
            ("w1a.latency", "w1a.cold", 100, 1_000_000),
            ("w1a.latency", "w1a.warm", 100, 1_000_000),
            ("w8.cold_start", "w8.cold_start", 10, 1_000_000),
            ("w8.activation", "w8.activation", 10, 1_000_000),
            ("w8.first_stroke", "w8.first_stroke", 10, 1_000_000),
            ("canvas.frame", "strokes=10000", 5, 1_000_000),
            ("scene.build", "strokes=10000", 5, 1_000_000),
            ("export", "strokes=10000", 5, 1_000_000),
            ("scene.rebuild", "strokes=10000", 10, 1_000_000),
            ("edit.incremental", "strokes=10000", 10, 1_000_000),
            ("selection.preview", "strokes=10000", 10, 1_000_000),
            ("hit_test", "strokes=10000", 10, 500_000),
            ("tool.update", "strokes=10000", 10, 1_000_000),
            ("doc.save", "strokes=1000", 10, 1_000_000),
            ("doc.save", "strokes=10000", 10, 1_000_000),
            ("doc.open", "strokes=10000", 10, 1_000_000),
            ("edit.restyle", "samples=5000", 10, 1_000_000),
            ("stroke.preview_replay", "samples=2000", 10, 1_000_000),
            ("import.resource.finish", "import", 10, 1_000_000),
        ];
        for (metric, scope, count, duration) in groups {
            for sample in 0..*count {
                let _ = writeln!(metrics, "r1,device,{metric},{scope},{sample},{duration}");
            }
        }
        self.write("reports/ios/metrics.csv", &metrics);

        let mut push = String::from("run,target,stroke,push,samples,duration_ns\n");
        for push_index in 0..20 {
            let _ = writeln!(push, "r1,device,0,{push_index},480,500000");
        }
        self.write("reports/ios/push.csv", &push);

        let ipa = b"fixture-ipa-archive-bytes";
        self.write("reports/ios/archive/FastFormDemo.ipa", ipa);
        let ipa_sha = sha256_hex(ipa);
        let rc_size = format!(
            "run,kind,target,metric,value,unit,provenance\n\
             r1,footprint,device,phys_footprint,1000000,bytes,instruments:import:import.trace\n\
             r1,footprint,device,phys_footprint,2000000,bytes,instruments:memory.trace\n\
             r1,archive,archive,ipa_bytes,{},bytes,sha256:{ipa_sha};path=reports/ios/archive/FastFormDemo.ipa\n",
            ipa.len(),
        );
        self.write("reports/ios/rc-size.csv", &rc_size);

        self.write("reports/ios/run.trace", b"fixture trace\n");
        self.write("reports/ios/shot.png", b"fixture png\n");
        self.write_checklist();
    }

    fn write_checklist(&self) {
        let files = [
            ("reports/ios/metrics.csv", "reports/ios/metrics.csv"),
            ("reports/ios/push.csv", "reports/ios/push.csv"),
            ("reports/ios/rc-size.csv", "reports/ios/rc-size.csv"),
            ("reports/ios/*.trace", "reports/ios/run.trace"),
            ("reports/ios/*.png", "reports/ios/shot.png"),
            (
                "reports/ios/golden-bless.json",
                "reports/ios/golden-bless.json",
            ),
        ];
        let mut text = String::from(
            "# Device checklist (fixture)\n\nAll 19 items checked.\n\n\
             **Подпись человека:** Fixture Tester, 2026-12-21\n\n\
             | Артефакт | SHA-256 |\n|---|---|\n",
        );
        for (row_path, file) in files {
            let sha = sha256_hex(&std::fs::read(self.root().join(file)).expect("read hashed"));
            let _ = writeln!(text, "| `{row_path}` | {sha} |");
        }
        self.write("reports/ios/device-checklist.md", text);
    }

    fn write_host(&self) {
        let mut w2 = String::from("run,metric,scope,sample,duration_ns\n");
        for sample in 0..20 {
            let _ = writeln!(w2, "0,ff_api_version,proxy,{sample},500");
        }
        self.write("reports/rc/w2.csv", w2);

        let mut t0 = String::from("run,brush,samples,push,duration_ns\n");
        for push in 0..20 {
            let _ = writeln!(t0, "0,pencil,480,{push},500000");
        }
        self.write("reports/rc/t0_batch.csv", t0);

        let mut restyle = String::from("run,samples,scope,sample,duration_ns\n");
        for sample in 0..10 {
            let _ = writeln!(restyle, "0,5000,proxy,{sample},1000000");
        }
        self.write("reports/rc/restyle_replay.csv", restyle);

        let mut preview = String::from("run,samples,scope,sample,duration_ns\n");
        for sample in 0..10 {
            let _ = writeln!(preview, "0,2000,proxy,{sample},1000000");
        }
        self.write("reports/rc/preview_replay.csv", preview);

        let mut import = String::from("run,png_bytes,scope,sample,duration_ns\n");
        for sample in 0..10 {
            let _ = writeln!(import, "0,25165824,proxy,{sample},1000000");
        }
        self.write("reports/rc/import_finish.csv", import);

        self.write(
            "reports/rc/memory_host.csv",
            "run,phase,peak_bytes,scope\n\
             0,off_main,1000,proxy\n\
             0,owner,2000,proxy\n\
             0,finish,3000,proxy\n\
             0,baseline,4000,proxy\n",
        );
    }

    fn write_milestone(&self) {
        self.write("plan/milestones/M3.md", "status: signed\n\n# M3\n");
        self.write("plan/milestones/M4.md", "status: signed\n\n# M4\n");
        self.write(
            "plan/milestones/M5.md",
            r"status: review

# M5 fixture

## Scope-confirmation M5-D15 (tracked; требует подтверждения человека)

M5-D15-CONFIRMED date=2026-12-21 W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b

## Work packages

| WP | Объём | Статус | Ссылка/артефакт |
|---|---|---|---|
| M5a-01 | Ядро | review | crates/fastform-api |

## Приёмка милстоуна

### Числа

Гейт: plan_m5_numbers_cite_existing_artifacts

| Порог | Факт | Вердикт | Артефакт | N | Мера | Подтверждение человека |
|---|---|---|---|---|---|---|
| W2 C ABI p99 ≤ 1 мкс (proxy) | 500 нс (proxy) | proxy-ok | reports/rc/w2.csv | 500 | percentile:duration_ns:99 | |
| memory host: строк фаз (proxy) | 4 строки (proxy) | proxy-ok | reports/rc/memory_host.csv | 4 | rows | |

## Go/no-go (шаблон; факты — после измерений человека)

| Гейт | Порог/условие | Источник | Артефакт | Кто | Статус |
|---|---|---|---|---|---|
| W3 | open (M6) | design/43, M5-D15 | spike/reports/wasm.csv | человек | open (M6) |
| W1-AΔ | inherited spike evidence | — | spike/reports/latency-r5m.csv | — | inherited |
| Scope M5-D15 | явно подтверждены W3→M6, P7b excluded, TestFlight | §12.5 | запись решения в M5.md | человек | confirmed 2026-12-21 |
| TestFlight | D7=b подтверждён | M5-D7/M5-D15 | запись | человек | deferred (D7=b, confirmed 2026-12-21) |
",
        );
    }

    fn write_app_bundle(&self) {
        self.write(
            "CHANGELOG.md",
            "# Changelog\n\n## 0.5.0 — M5 (build 5)\n\nFixture entry.\n",
        );
        self.write(
            "target/aarch64-apple-ios/release/libfastform_ffi.a",
            b"!<arch>\nfixture-release-archive\n",
        );
        self.write(
            "apps/ios/Vendor/libfastform_ffi.a",
            b"!<arch>\nfixture-release-archive\n",
        );
        let app = "target/FastFormDemo.xcarchive/Products/Applications/FastFormDemo.app";
        self.write(
            &format!("{app}/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleShortVersionString</key><string>0.5.0</string>
  <key>CFBundleVersion</key><string>5</string>
  <key>ITSAppUsesNonExemptEncryption</key><false/>
</dict>
</plist>
"#,
        );
        self.write(
            &format!("{app}/PrivacyInfo.xcprivacy"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>NSPrivacyTracking</key><false/>
</dict>
</plist>
"#,
        );
        self.write(&format!("{app}/FastFormDemo"), b"fixture binary\n");
    }

    fn write_mutants(&self, report: &Value) {
        let report_path = self.root().join("mutants.out/outcomes.json");
        std::fs::create_dir_all(report_path.parent().expect("parent")).expect("mkdir");
        std::fs::write(
            &report_path,
            serde_json::to_string_pretty(report).expect("mutants json"),
        )
        .expect("write report");
        for outcome in report["outcomes"].as_array().expect("outcomes") {
            for key in ["log_path", "diff_path"] {
                if let Some(relative) = outcome[key].as_str() {
                    let path = self.root().join("mutants.out").join(relative);
                    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
                    std::fs::write(path, "artifact\n").expect("write artifact");
                }
            }
        }
        self.write("mutants/review.json", "[]\n");
    }

    fn write_review(&self, review: &Value) {
        self.write(
            "mutants/review.json",
            serde_json::to_string_pretty(review).expect("review json"),
        );
    }
}

fn baseline_outcome() -> Value {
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

fn mutant_outcome(package: &str, name: &str, summary: &str) -> Value {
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

fn build_report(outcomes: Vec<Value>) -> Value {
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

fn baseline_report() -> Value {
    build_report(vec![baseline_outcome()])
}

#[test]
fn release_check_rejects_proxy_and_simulator_rows() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());

    let original_metrics = fixture.read("reports/ios/metrics.csv");
    for target in ["proxy", "simulator", "host", "ci"] {
        let mutated = original_metrics.replacen(",device,", &format!(",{target},"), 1);
        assert_ne!(
            mutated, original_metrics,
            "fixture must contain a device row"
        );
        fixture.write("reports/ios/metrics.csv", &mutated);
        let report = fixture.report();
        assert_gate_no_go(&report, "device.metrics");
        assert!(
            report
                .gate("device.metrics")
                .expect("gate")
                .detail
                .contains(target),
            "detail must name the rejected target `{target}`"
        );
        fixture.write("reports/ios/metrics.csv", &original_metrics);
    }

    let original_push = fixture.read("reports/ios/push.csv");
    for target in ["proxy", "simulator", "host", "ci"] {
        let mutated = original_push.replacen(",device,", &format!(",{target},"), 1);
        assert_ne!(mutated, original_push);
        fixture.write("reports/ios/push.csv", &mutated);
        let report = fixture.report();
        assert_gate_no_go(&report, "device.push");
        fixture.write("reports/ios/push.csv", &original_push);
    }

    let original_size = fixture.read("reports/ios/rc-size.csv");
    for target in ["proxy", "simulator", "host", "ci"] {
        let mutated = original_size.replacen(
            "r1,footprint,device,",
            &format!("r1,footprint,{target},"),
            1,
        );
        assert_ne!(mutated, original_size);
        fixture.write("reports/ios/rc-size.csv", &mutated);
        let report = fixture.report();
        assert_gate_no_go(&report, "device.rc_size");
        fixture.write("reports/ios/rc-size.csv", &original_size);
    }

    assert_go(&fixture.report());
}

#[test]
fn release_check_validates_artifact_schemas_per_file() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());

    // metrics accepts the producer scopes and canvas.frame/scene.build/export.
    let metrics = fixture.read("reports/ios/metrics.csv");
    assert!(metrics.contains(",canvas.frame,strokes=10000,"));
    assert!(metrics.contains(",scene.build,strokes=10000,"));
    assert!(metrics.contains(",export,strokes=10000,"));
    assert!(metrics.contains(",doc.save,strokes=1000,"));
    assert_gate_ok(&fixture.report(), "device.metrics");

    // canvas.frame/scene.build/export are documented producer-scope only.
    for metric in ["canvas.frame", "scene.build", "export"] {
        let wrong_scope = metrics.replacen(
            &format!(",{metric},strokes=10000,"),
            &format!(",{metric},strokes=1000,"),
            1,
        );
        assert_ne!(wrong_scope, metrics);
        fixture.write("reports/ios/metrics.csv", &wrong_scope);
        let report = fixture.report();
        assert_gate_no_go(&report, "device.metrics");
        let detail = &report.gate("device.metrics").expect("gate").detail;
        assert!(
            detail.contains(metric) && detail.contains("does not use scope"),
            "wrong scope for {metric} must be explicit: {detail}"
        );
    }
    fixture.write("reports/ios/metrics.csv", &metrics);

    // Unknown metric and unknown scope are rejected.
    let unknown_metric = format!("{metrics}r1,device,app.launch,strokes=10000,0,1000\n");
    fixture.write("reports/ios/metrics.csv", &unknown_metric);
    assert_gate_no_go(&fixture.report(), "device.metrics");

    let unknown_scope = format!("{metrics}r1,device,hit_test,10k,0,1000\n");
    fixture.write("reports/ios/metrics.csv", &unknown_scope);
    assert_gate_no_go(&fixture.report(), "device.metrics");

    // A generic / wrong header is rejected.
    let generic_metrics = metrics.replacen(
        "run,target,metric,scope,sample,duration_ns",
        "run,target,metric,scope,sample",
        1,
    );
    fixture.write("reports/ios/metrics.csv", &generic_metrics);
    assert_gate_no_go(&fixture.report(), "device.metrics");
    fixture.write("reports/ios/metrics.csv", &metrics);

    // push requires the exact PushLog header.
    let push = fixture.read("reports/ios/push.csv");
    assert_gate_ok(&fixture.report(), "device.push");
    let generic_push = push.replacen(
        "run,target,stroke,push,samples,duration_ns",
        "run,target,stroke,push,duration_ns",
        1,
    );
    fixture.write("reports/ios/push.csv", &generic_push);
    assert_gate_no_go(&fixture.report(), "device.push");
    fixture.write("reports/ios/push.csv", &push);

    // rc-size separates footprint and archive rows; provenance is verified.
    let size = fixture.read("reports/ios/rc-size.csv");
    assert_gate_ok(&fixture.report(), "device.rc_size");
    let wrong_kind = size.replacen(
        "r1,footprint,device,phys_footprint",
        "r1,archive,device,phys_footprint",
        1,
    );
    fixture.write("reports/ios/rc-size.csv", &wrong_kind);
    assert_gate_no_go(&fixture.report(), "device.rc_size");

    let bad_provenance = size.replacen("sha256:", "md5:", 1);
    fixture.write("reports/ios/rc-size.csv", &bad_provenance);
    assert_gate_no_go(&fixture.report(), "device.rc_size");

    let wrong_sha = size.replacen(
        &sha256_hex(b"fixture-ipa-archive-bytes"),
        &"0".repeat(64),
        1,
    );
    assert_ne!(wrong_sha, size);
    fixture.write("reports/ios/rc-size.csv", &wrong_sha);
    assert_gate_no_go(&fixture.report(), "device.rc_size");

    let missing_archive_path = size.replacen(
        "path=reports/ios/archive/FastFormDemo.ipa",
        "path=reports/ios/archive/missing.ipa",
        1,
    );
    fixture.write("reports/ios/rc-size.csv", &missing_archive_path);
    assert_gate_no_go(&fixture.report(), "device.rc_size");

    fixture.write("reports/ios/rc-size.csv", &size);
    assert_go(&fixture.report());
}

#[test]
fn release_check_checks_pinned_thresholds_and_artifact_schema() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());

    // Missing device CSV fails closed.
    let metrics_path = fixture.root().join("reports/ios/metrics.csv");
    let metrics = fixture.read("reports/ios/metrics.csv");
    std::fs::remove_file(&metrics_path).expect("remove metrics");
    assert_gate_no_go(&fixture.report(), "device.metrics");
    fixture.write("reports/ios/metrics.csv", &metrics);

    // Broken CSV fails closed.
    let broken = format!("{metrics}r1,device,hit_test,strokes=10000\n");
    fixture.write("reports/ios/metrics.csv", &broken);
    assert_gate_no_go(&fixture.report(), "device.metrics");
    fixture.write("reports/ios/metrics.csv", &metrics);

    // W1-A threshold: p95 <=55 ms, p99 <=60 ms (pinned M5-D8).
    let over_w1a = metrics
        .lines()
        .map(|line| {
            if line.starts_with("r1,device,w1a.latency,w1a.cold,") {
                let mut fields = line.split(',').collect::<Vec<_>>();
                fields[5] = "70000000";
                fields.join(",")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    fixture.write("reports/ios/metrics.csv", &over_w1a);
    assert_gate_no_go(&fixture.report(), "device.metrics");
    fixture.write("reports/ios/metrics.csv", &metrics);

    // W4 budget: hit_test <=1 ms.
    let over_hit = metrics.replacen(
        "r1,device,hit_test,strokes=10000,0,500000",
        "r1,device,hit_test,strokes=10000,0,2000000",
        1,
    );
    fixture.write("reports/ios/metrics.csv", &over_hit);
    assert_gate_no_go(&fixture.report(), "device.metrics");
    fixture.write("reports/ios/metrics.csv", &metrics);

    // Each device metric reports threshold/fact/verdict/N/artifact/sha256.
    let detail = &fixture
        .report()
        .gate("device.metrics")
        .expect("metrics gate")
        .detail
        .clone();
    for needle in [
        "w1a.latency",
        "threshold",
        "fact",
        "verdict",
        "N=",
        "artifact",
        "sha256",
    ] {
        assert!(
            detail.contains(needle),
            "device.metrics detail must contain `{needle}`: {detail}"
        );
    }

    // T0 batch p99 <=0.8 ms.
    let t0 = fixture.read("reports/rc/t0_batch.csv");
    let over_t0 = t0.replacen("0,pencil,480,19,500000", "0,pencil,480,19,900000", 1);
    assert_ne!(over_t0, t0);
    fixture.write("reports/rc/t0_batch.csv", &over_t0);
    assert_gate_no_go(&fixture.report(), "host.t0_batch");
    fixture.write("reports/rc/t0_batch.csv", &t0);

    // Checklist SHA mismatch with reports/ios/* fails.
    let checklist = fixture.read("reports/ios/device-checklist.md");
    let good_sha = sha256_hex(metrics.as_bytes());
    let bad_checklist = checklist.replacen(&good_sha, &"a".repeat(64), 1);
    assert_ne!(bad_checklist, checklist);
    fixture.write("reports/ios/device-checklist.md", &bad_checklist);
    assert_gate_no_go(&fixture.report(), "human.artifact_sha");
    fixture.write("reports/ios/device-checklist.md", &checklist);

    assert_go(&fixture.report());
}

#[test]
fn release_check_verifies_signed_app_and_rejects_unsigned_strict() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());
    for gate in [
        "build.archive",
        "build.signing",
        "build.info_plist",
        "build.privacy",
        "build.changelog",
        "build.ffi_lib",
    ] {
        assert_gate_ok(&fixture.report(), gate);
    }

    // Unsigned strict build fails.
    let mut unsigned = External::all_ok();
    unsigned.signature = Signature::Unsigned;
    assert_gate_no_go(&fixture.report_with(&unsigned), "build.signing");

    // Ad-hoc or teamless signatures fail.
    let mut ad_hoc = External::all_ok();
    ad_hoc.signature = Signature::Signed {
        team_identifier: "A68XWF77X2".to_owned(),
        ad_hoc: true,
    };
    assert_gate_no_go(&fixture.report_with(&ad_hoc), "build.signing");

    let mut teamless = External::all_ok();
    teamless.signature = Signature::Signed {
        team_identifier: String::new(),
        ad_hoc: false,
    };
    assert_gate_no_go(&fixture.report_with(&teamless), "build.signing");

    let app = "target/FastFormDemo.xcarchive/Products/Applications/FastFormDemo.app";
    let plist = fixture.read(&format!("{app}/Info.plist"));
    let privacy = fixture.read(&format!("{app}/PrivacyInfo.xcprivacy"));
    let changelog = fixture.read("CHANGELOG.md");

    // Version must be 0.x.y matching CHANGELOG.
    let wrong_version = plist.replacen("<string>0.5.0</string>", "<string>1.5.0</string>", 1);
    fixture.write(&format!("{app}/Info.plist"), &wrong_version);
    assert_gate_no_go(&fixture.report(), "build.info_plist");
    assert_gate_no_go(&fixture.report(), "build.changelog");
    fixture.write(&format!("{app}/Info.plist"), &plist);

    // Build number must be numeric.
    let bad_build = plist.replacen("<string>5</string>", "<string>five</string>", 1);
    fixture.write(&format!("{app}/Info.plist"), &bad_build);
    assert_gate_no_go(&fixture.report(), "build.info_plist");
    fixture.write(&format!("{app}/Info.plist"), &plist);

    // ITSAppUsesNonExemptEncryption must be set.
    let no_encryption = plist.replacen("<key>ITSAppUsesNonExemptEncryption</key><false/>", "", 1);
    fixture.write(&format!("{app}/Info.plist"), &no_encryption);
    assert_gate_no_go(&fixture.report(), "build.info_plist");
    fixture.write(&format!("{app}/Info.plist"), &plist);

    // PrivacyInfo must exist and turn tracking off.
    let tracking_on = privacy.replacen("<false/>", "<true/>", 1);
    fixture.write(&format!("{app}/PrivacyInfo.xcprivacy"), &tracking_on);
    assert_gate_no_go(&fixture.report(), "build.privacy");
    std::fs::remove_file(fixture.root().join(app).join("PrivacyInfo.xcprivacy")).expect("remove");
    assert_gate_no_go(&fixture.report(), "build.privacy");
    fixture.write(&format!("{app}/PrivacyInfo.xcprivacy"), &privacy);

    // CHANGELOG must match the bundle version/build.
    let wrong_changelog = changelog.replacen("0.5.0 — M5 (build 5)", "0.6.0 — M5 (build 5)", 1);
    fixture.write("CHANGELOG.md", &wrong_changelog);
    assert_gate_no_go(&fixture.report(), "build.changelog");
    fixture.write("CHANGELOG.md", &changelog);

    // Missing app bundle fails closed.
    let app_path = fixture.root().join(app);
    let backup = fixture.root().join("target/app-backup");
    std::fs::rename(&app_path, &backup).expect("move app");
    assert_gate_no_go(&fixture.report(), "build.archive");
    std::fs::rename(&backup, &app_path).expect("restore app");

    assert_go(&fixture.report());
}

enum BinaryFixtureValue {
    Ascii(String),
    Utf16(String),
    Bool(bool),
}

fn encode_plist_count(out: &mut Vec<u8>, major: u8, count: usize) {
    if count < 15 {
        let low = u8::try_from(count).expect("short fixture count fits in a nibble");
        out.push((major << 4) | low);
        return;
    }
    assert!(
        count <= 0xFF,
        "fixture count must fit one inline integer byte"
    );
    out.push((major << 4) | 0x0F);
    out.push(0x10);
    out.push(u8::try_from(count).expect("fixture count fits in u8"));
}

fn encode_plist_string(out: &mut Vec<u8>, text: &str, utf16: bool) {
    let count = text.chars().count();
    if utf16 {
        encode_plist_count(out, 0x6, count);
        for unit in text.encode_utf16() {
            out.extend_from_slice(&unit.to_be_bytes());
        }
    } else {
        assert!(text.is_ascii(), "ASCII fixture string must be ASCII");
        encode_plist_count(out, 0x5, text.len());
        out.extend_from_slice(text.as_bytes());
    }
}

/// Builds a `bplist00` dictionary with enough entries to force extended
/// markers, matching the shape Xcode writes for a real app bundle.
fn binary_plist(entries: &[(&str, BinaryFixtureValue)]) -> Vec<u8> {
    let refs_size = 1usize;
    let mut objects: Vec<Vec<u8>> = Vec::new();
    // Object references are one byte each in these fixtures.
    let count = entries.len();
    let mut dict_header = Vec::new();
    encode_plist_count(&mut dict_header, 0xD, count);
    let mut dict_body = dict_header;
    for index in 0..count {
        let key_ref = 1 + index * 2;
        dict_body.push(u8::try_from(key_ref).expect("fixture object ref fits in u8"));
    }
    for index in 0..count {
        let value_ref = 2 + index * 2;
        dict_body.push(u8::try_from(value_ref).expect("fixture object ref fits in u8"));
    }
    objects.push(dict_body);
    for (key, value) in entries {
        let mut key_bytes = Vec::new();
        if key.is_ascii() {
            encode_plist_string(&mut key_bytes, key, false);
        } else {
            encode_plist_string(&mut key_bytes, key, true);
        }
        objects.push(key_bytes);
        let mut value_bytes = Vec::new();
        match value {
            BinaryFixtureValue::Ascii(text) => {
                encode_plist_string(&mut value_bytes, text, false);
            }
            BinaryFixtureValue::Utf16(text) => {
                encode_plist_string(&mut value_bytes, text, true);
            }
            BinaryFixtureValue::Bool(flag) => value_bytes.push(if *flag { 0x09 } else { 0x08 }),
        }
        objects.push(value_bytes);
    }

    let offset_int_size = 2usize;
    let mut body = Vec::new();
    let mut offsets = Vec::with_capacity(objects.len());
    let mut offset = 8usize;
    for object in &objects {
        assert!(offset <= 0xFFFF, "fixture offset fits in two bytes");
        offsets.push(u16::try_from(offset).expect("fixture offset fits in u16"));
        body.extend_from_slice(object);
        offset += object.len();
    }
    let offset_table_offset = offset;
    let mut bytes = b"bplist00".to_vec();
    bytes.extend_from_slice(&body);
    assert_eq!(bytes.len(), offset_table_offset);
    for entry in offsets {
        bytes.extend_from_slice(&entry.to_be_bytes());
    }
    bytes.extend_from_slice(&[0; 6]);
    bytes.push(u8::try_from(offset_int_size).expect("offset size fits u8"));
    bytes.push(u8::try_from(refs_size).expect("ref size fits u8"));
    bytes.extend_from_slice(
        &u64::try_from(objects.len())
            .expect("object count")
            .to_be_bytes(),
    );
    bytes.extend_from_slice(&0u64.to_be_bytes());
    bytes.extend_from_slice(
        &u64::try_from(offset_table_offset)
            .expect("offset table offset")
            .to_be_bytes(),
    );
    bytes
}

fn binary_info_plist(version: &str, build: &str, encryption: Option<bool>) -> Vec<u8> {
    let mut entries = vec![
        (
            "DummyExtendedKeyLongerThanTwentyThreeCharacters",
            BinaryFixtureValue::Ascii("dummy".to_owned()),
        ),
        (
            "DummyКлюч",
            BinaryFixtureValue::Ascii("unicode-dummy".to_owned()),
        ),
        (
            "CFBundleShortVersionString",
            BinaryFixtureValue::Ascii(version.to_owned()),
        ),
        (
            "CFBundleVersion",
            BinaryFixtureValue::Ascii(build.to_owned()),
        ),
        (
            "CFBundleDisplayName",
            BinaryFixtureValue::Utf16("Форма".to_owned()),
        ),
    ];
    if let Some(flag) = encryption {
        entries.push((
            "ITSAppUsesNonExemptEncryption",
            BinaryFixtureValue::Bool(flag),
        ));
    }
    let dummy_keys = [
        "DummyKey00",
        "DummyKey01",
        "DummyKey02",
        "DummyKey03",
        "DummyKey04",
        "DummyKey05",
        "DummyKey06",
        "DummyKey07",
        "DummyKey08",
    ];
    for (index, key) in dummy_keys.into_iter().enumerate() {
        entries.push((key, BinaryFixtureValue::Ascii(format!("value-{index}"))));
    }
    binary_plist(&entries)
}

#[test]
fn release_check_reads_binary_plist_app_manifest() {
    let fixture = Fixture::new();
    let app = "target/FastFormDemo.xcarchive/Products/Applications/FastFormDemo.app";
    let plist_rel = format!("{app}/Info.plist");
    let binary = binary_info_plist("0.5.0", "5", Some(false));
    fixture.write(&plist_rel, &binary);

    let report = fixture.report();
    assert_gate_ok(&report, "build.info_plist");
    assert_gate_ok(&report, "build.changelog");
    assert_go(&report);

    // Binary plist version and build feed the same validation as XML.
    fixture.write(&plist_rel, binary_info_plist("1.5.0", "5", Some(false)));
    let report = fixture.report();
    assert_gate_no_go(&report, "build.info_plist");
    assert_gate_no_go(&report, "build.changelog");
    fixture.write(&plist_rel, binary_info_plist("0.5.0", "five", Some(false)));
    assert_gate_no_go(&fixture.report(), "build.info_plist");
    fixture.write(&plist_rel, binary_info_plist("0.5.0", "5", None));
    let report = fixture.report();
    assert_gate_no_go(&report, "build.info_plist");
    assert!(
        report
            .gate("build.info_plist")
            .expect("gate")
            .detail
            .contains("ITSAppUsesNonExemptEncryption"),
        "missing encryption flag must be explicit: {}",
        report.gate("build.info_plist").expect("gate").detail
    );

    // Malformed binary plists fail closed through both gates.
    for malformed in [b"bplist00".to_vec(), b"bplist00garbage".to_vec(), {
        let mut truncated = binary_info_plist("0.5.0", "5", Some(false));
        truncated.truncate(truncated.len() - 7);
        truncated
    }] {
        fixture.write(&plist_rel, &malformed);
        let report = fixture.report();
        assert_gate_no_go(&report, "build.info_plist");
        assert_gate_no_go(&report, "build.changelog");
    }

    fixture.write(&plist_rel, &binary);
    assert_go(&fixture.report());
}

#[test]
fn release_check_validates_all_host_artifacts() {
    let fixture = Fixture::new();
    let host_files = [
        ("host.w2", "reports/rc/w2.csv"),
        ("host.t0_batch", "reports/rc/t0_batch.csv"),
        ("host.restyle_replay", "reports/rc/restyle_replay.csv"),
        ("host.preview_replay", "reports/rc/preview_replay.csv"),
        ("host.import_finish", "reports/rc/import_finish.csv"),
        ("host.memory_host", "reports/rc/memory_host.csv"),
    ];
    for (gate, _) in host_files {
        assert_gate_ok(&fixture.report(), gate);
    }

    // Every host CSV is mandatory.
    for (gate, rel) in host_files {
        let original = fixture.read(rel);
        std::fs::remove_file(fixture.root().join(rel)).expect("remove host csv");
        assert_gate_no_go(&fixture.report(), gate);
        fixture.write(rel, &original);
    }

    // Pinned thresholds per host artifact.
    let restyle = fixture.read("reports/rc/restyle_replay.csv");
    let over_restyle = restyle.replacen("0,5000,proxy,9,1000000", "0,5000,proxy,9,20000000", 1);
    fixture.write("reports/rc/restyle_replay.csv", &over_restyle);
    assert_gate_no_go(&fixture.report(), "host.restyle_replay");
    fixture.write("reports/rc/restyle_replay.csv", &restyle);

    let preview = fixture.read("reports/rc/preview_replay.csv");
    let over_preview = preview.replacen("0,2000,proxy,9,1000000", "0,2000,proxy,9,5000000", 1);
    fixture.write("reports/rc/preview_replay.csv", &over_preview);
    assert_gate_no_go(&fixture.report(), "host.preview_replay");
    fixture.write("reports/rc/preview_replay.csv", &preview);

    let import = fixture.read("reports/rc/import_finish.csv");
    let over_import = import.replacen(
        "0,25165824,proxy,9,1000000",
        "0,25165824,proxy,9,20000000",
        1,
    );
    fixture.write("reports/rc/import_finish.csv", &over_import);
    assert_gate_no_go(&fixture.report(), "host.import_finish");
    fixture.write("reports/rc/import_finish.csv", &import);

    let memory = fixture.read("reports/rc/memory_host.csv");
    // Baseline is parsed/required but excluded from the incremental cap.
    let baseline_over = memory.replacen("0,baseline,4000,proxy", "0,baseline,100663297,proxy", 1);
    fixture.write("reports/rc/memory_host.csv", &baseline_over);
    let report = fixture.report();
    assert_gate_ok(&report, "host.memory_host");
    assert!(
        report
            .gate("host.memory_host")
            .expect("gate")
            .detail
            .contains("baseline excluded"),
        "baseline exclusion must be explicit: {}",
        report.gate("host.memory_host").expect("gate").detail
    );
    // A non-baseline phase over 96 MiB still fails.
    let over_memory = memory.replacen("0,off_main,1000,proxy", "0,off_main,100663297,proxy", 1);
    fixture.write("reports/rc/memory_host.csv", &over_memory);
    assert_gate_no_go(&fixture.report(), "host.memory_host");
    fixture.write("reports/rc/memory_host.csv", &memory);

    let w2 = fixture.read("reports/rc/w2.csv");
    let over_w2 = w2.replacen(
        "0,ff_api_version,proxy,19,500",
        "0,ff_api_version,proxy,19,2000",
        1,
    );
    fixture.write("reports/rc/w2.csv", &over_w2);
    assert_gate_no_go(&fixture.report(), "host.w2");
    fixture.write("reports/rc/w2.csv", &w2);

    // Proxy scope may not be mixed with device scope.
    let mixed = restyle.replacen("0,5000,proxy,9,1000000", "0,5000,device,9,1000000", 1);
    fixture.write("reports/rc/restyle_replay.csv", &mixed);
    assert_gate_no_go(&fixture.report(), "host.restyle_replay");
    fixture.write("reports/rc/restyle_replay.csv", &restyle);

    let mixed_memory = memory.replacen("0,baseline,4000,proxy", "0,baseline,4000,device", 1);
    fixture.write("reports/rc/memory_host.csv", &mixed_memory);
    assert_gate_no_go(&fixture.report(), "host.memory_host");
    fixture.write("reports/rc/memory_host.csv", &memory);

    assert_go(&fixture.report());
}

#[test]
fn release_check_unsigned_ci_mode_marks_no_go() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());

    // Even with a signed fixture and every external gate green, CI unsigned
    // mode is always NO-GO and never reports the signing gate as ok.
    let report = check(fixture.root(), true, &External::all_ok());
    assert!(report.unsigned, "report must be marked unsigned");
    assert!(!report.is_go(), "ci-unsigned must never be GO");
    let signing = report.gate("build.signing").expect("signing gate");
    assert_eq!(signing.status, Status::Unsigned);
    assert_eq!(signing.status.label(), "UNSIGNED");
    assert!(
        signing.detail.to_lowercase().contains("unsigned")
            || signing.detail.to_lowercase().contains("not signed"),
        "detail must say the build is unsigned: {}",
        signing.detail
    );
    let rendered = report.render();
    assert!(rendered.contains("UNSIGNED"));
    assert!(rendered.contains("NO-GO"));

    // Unsigned CI mode does not turn the TestFlight/scope gate into ok either.
    let testflight = report.gate("scope.testflight").expect("testflight gate");
    assert_eq!(testflight.status, Status::Unsigned);
    assert_eq!(testflight.status.label(), "UNSIGNED");
    assert!(
        testflight.detail.contains("UNSIGNED"),
        "scope.testflight detail must be marked UNSIGNED: {}",
        testflight.detail
    );
    assert!(
        report
            .gates
            .iter()
            .any(|gate| gate.status == Status::Unsigned),
        "at least one gate must carry UNSIGNED"
    );

    // The CLI entry point also fails closed in unsigned CI mode.
    let missing = fixture.root().join("missing-root");
    let args = xtask::release_check::Args {
        root: missing,
        ci_unsigned: true,
    };
    let error = xtask::release_check::run(&args).expect_err("ci-unsigned run must exit non-zero");
    assert!(
        error.to_string().contains("NO-GO"),
        "run() must report NO-GO: {error}"
    );
    assert_go(&fixture.report());
}

#[test]
fn release_check_fails_on_untriaged_mutants() {
    let fixture = Fixture::new();
    assert_gate_ok(&fixture.report(), "mutants.l3");

    let missed_name = "src/lib.rs:8:1: replace body with 0";
    let report = build_report(vec![
        baseline_outcome(),
        mutant_outcome("fastform-core", missed_name, "MissedMutant"),
    ]);
    fixture.write_mutants(&report);
    assert_gate_no_go(&fixture.report(), "mutants.l3");

    let review = json!([{
        "mutant": missed_name,
        "reason": "equivalent: the branch is unreachable for valid input",
        "approved_by": "human"
    }]);
    fixture.write_review(&review);
    assert_gate_ok(&fixture.report(), "mutants.l3");

    // Strict xtask mutants are also gated and fail untriaged.
    let xtask_missed = build_report(vec![
        baseline_outcome(),
        mutant_outcome("xtask", missed_name, "MissedMutant"),
    ]);
    fixture.write_mutants(&xtask_missed);
    assert_gate_no_go(&fixture.report(), "mutants.l3");
    fixture.write_review(&json!([{
        "mutant": missed_name,
        "reason": "equivalent: release-check fixture path",
        "approved_by": "human"
    }]));
    assert_gate_ok(&fixture.report(), "mutants.l3");

    // A missed api mutant cannot be waived by the review file.
    let api_missed = build_report(vec![
        baseline_outcome(),
        mutant_outcome("fastform-api", missed_name, "MissedMutant"),
    ]);
    fixture.write_mutants(&api_missed);
    fixture.write_review(&json!([{
        "mutant": missed_name,
        "reason": "trying to waive a strict crate",
        "approved_by": "human"
    }]));
    assert_gate_no_go(&fixture.report(), "mutants.l3");

    // Missing report fails closed.
    std::fs::remove_file(fixture.root().join("mutants.out/outcomes.json")).expect("remove report");
    assert_gate_no_go(&fixture.report(), "mutants.l3");
}

#[test]
fn release_check_checklist_allows_prose_but_rejects_unchecked_status_cells() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());
    let checklist = fixture.read("reports/ios/device-checklist.md");

    // Static prose may mention the word and show `[ ]` outside a status cell.
    let prose = format!(
        "{checklist}\nПримечание: слово pending в описании — не статус; запись `[ ]` вне чекбокса допустима.\n"
    );
    fixture.write("reports/ios/device-checklist.md", &prose);
    assert_gate_ok(&fixture.report(), "human.checklist");

    // Completed checkbox/status rows pass even when another cell says pending.
    let done = format!(
        "{checklist}- [x] выполнено\n| 20 | pending note in description | why | [x] done |\n"
    );
    fixture.write("reports/ios/device-checklist.md", &done);
    assert_gate_ok(&fixture.report(), "human.checklist");

    // Unchecked table status cells fail in every documented spelling.
    for status_cell in ["[ ] pending", "[ ]", "pending", "Pending"] {
        let bad = format!("{checklist}\n| 20 | item | why | {status_cell} |\n");
        fixture.write("reports/ios/device-checklist.md", &bad);
        assert_gate_no_go(&fixture.report(), "human.checklist");
    }

    // Unchecked Markdown checkboxes fail.
    for item in ["- [ ] item", "  * [ ] item", "+ [ ] item"] {
        let bad = format!("{checklist}{item}\n");
        fixture.write("reports/ios/device-checklist.md", &bad);
        assert_gate_no_go(&fixture.report(), "human.checklist");
    }

    fixture.write("reports/ios/device-checklist.md", &checklist);
    assert_go(&fixture.report());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "archive path/extension/symlink matrix shares one temp-dir fixture builder"
)]
fn release_check_rc_size_archive_rejects_non_archive_location_extension_and_symlinks() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());
    let size = fixture.read("reports/ios/rc-size.csv");
    let ipa = b"fixture-ipa-archive-bytes";
    let ipa_sha = sha256_hex(ipa);

    // Repo-relative regular files outside the archive locations are rejected.
    let outside_bytes = b"not an archive location";
    let outside_sha = sha256_hex(outside_bytes);
    fixture.write("reports/rc/FastFormDemo.ipa", outside_bytes);
    let outside_row = format!(
        "r9,archive,archive,ipa_bytes,{},bytes,sha256:{outside_sha};path=reports/rc/FastFormDemo.ipa\n",
        outside_bytes.len()
    );
    fixture.write("reports/ios/rc-size.csv", format!("{size}{outside_row}"));
    let report = fixture.report();
    assert_gate_no_go(&report, "device.rc_size");
    assert!(
        report
            .gate("device.rc_size")
            .expect("gate")
            .detail
            .contains("must live under"),
        "non-archive location must be explicit: {}",
        report.gate("device.rc_size").expect("gate").detail
    );

    // Archive locations still require an archive-like extension.
    fixture.write("reports/ios/archive/FastFormDemo.zip", outside_bytes);
    let zip_row = format!(
        "r9,archive,archive,ipa_bytes,{},bytes,sha256:{outside_sha};path=reports/ios/archive/FastFormDemo.zip\n",
        outside_bytes.len()
    );
    fixture.write("reports/ios/rc-size.csv", format!("{size}{zip_row}"));
    let report = fixture.report();
    assert_gate_no_go(&report, "device.rc_size");
    assert!(
        report
            .gate("device.rc_size")
            .expect("gate")
            .detail
            .contains("must end with"),
        "non-archive extension must be explicit: {}",
        report.gate("device.rc_size").expect("gate").detail
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        // A symlinked archive file is rejected before hashing.
        let link_rel = "reports/ios/archive/FastFormDemo-link.ipa";
        symlink(
            fixture.root().join("reports/ios/archive/FastFormDemo.ipa"),
            fixture.root().join(link_rel),
        )
        .expect("symlink file");
        let link_row = format!(
            "r9,archive,archive,ipa_bytes,{},bytes,sha256:{ipa_sha};path={link_rel}\n",
            ipa.len()
        );
        fixture.write("reports/ios/rc-size.csv", format!("{size}{link_row}"));
        let report = fixture.report();
        assert_gate_no_go(&report, "device.rc_size");
        assert!(
            report
                .gate("device.rc_size")
                .expect("gate")
                .detail
                .contains("symlink"),
            "symlinked archive file must be rejected explicitly: {}",
            report.gate("device.rc_size").expect("gate").detail
        );
        std::fs::remove_file(fixture.root().join(link_rel)).expect("remove file symlink");

        // A symlinked path component is rejected before hashing.
        let dir_link = "reports/ios/archive/nested";
        symlink(
            fixture.root().join("reports/ios/archive"),
            fixture.root().join(dir_link),
        )
        .expect("symlink dir");
        let nested_rel = "reports/ios/archive/nested/FastFormDemo.ipa";
        let nested_row = format!(
            "r9,archive,archive,ipa_bytes,{},bytes,sha256:{ipa_sha};path={nested_rel}\n",
            ipa.len()
        );
        fixture.write("reports/ios/rc-size.csv", format!("{size}{nested_row}"));
        let report = fixture.report();
        assert_gate_no_go(&report, "device.rc_size");
        assert!(
            report
                .gate("device.rc_size")
                .expect("gate")
                .detail
                .contains("symlink component"),
            "symlinked path component must be rejected explicitly: {}",
            report.gate("device.rc_size").expect("gate").detail
        );
        std::fs::remove_file(fixture.root().join(dir_link)).expect("remove dir symlink");

        // A symlink inside an archive tree is rejected before hashing.
        let app_rel = "reports/ios/archive/Linked.app";
        fixture.write(&format!("{app_rel}/Info.plist"), b"fixture\n");
        fixture.write(&format!("{app_rel}/FastFormDemo"), b"binary\n");
        let (tree_digest, tree_size) = tree_digest_and_size(&fixture.root().join(app_rel));
        symlink(
            fixture.root().join("outside-target.txt"),
            fixture.root().join(format!("{app_rel}/leak")),
        )
        .expect("symlink in tree");
        let tree_row = format!(
            "r9,archive,archive,app_bytes,{tree_size},bytes,sha256:{tree_digest};path={app_rel}\n"
        );
        fixture.write("reports/ios/rc-size.csv", format!("{size}{tree_row}"));
        let report = fixture.report();
        assert_gate_no_go(&report, "device.rc_size");
        assert!(
            report
                .gate("device.rc_size")
                .expect("gate")
                .detail
                .contains("symlink"),
            "symlink inside archive tree must be rejected explicitly: {}",
            report.gate("device.rc_size").expect("gate").detail
        );
    }

    fixture.write("reports/ios/rc-size.csv", &size);
    assert_go(&fixture.report());
}

#[test]
fn release_check_requires_human_gates() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());

    let checklist = fixture.read("reports/ios/device-checklist.md");
    let pending = format!("{checklist}- [ ] pending item\n");
    fixture.write("reports/ios/device-checklist.md", &pending);
    let report = fixture.report();
    assert_gate_no_go(&report, "human.checklist");
    let rendered = report.render();
    assert!(rendered.contains("NO-GO"));
    assert!(rendered.contains("human.checklist"));
    fixture.write("reports/ios/device-checklist.md", &checklist);

    let canvas_rel = "apps/ios/Tests/Conformance/canvas-golden-ios.json";
    let canvas = fixture.read(canvas_rel);
    let pending_canvas = canvas.replacen("\"blessed\"", "\"pending\"", 1);
    fixture.write(canvas_rel, &pending_canvas);
    assert_gate_no_go(&fixture.report(), "human.canvas_golden");
    fixture.write(canvas_rel, &canvas);

    let m3 = fixture.read("plan/milestones/M3.md");
    let m4 = fixture.read("plan/milestones/M4.md");
    fixture.write("plan/milestones/M3.md", "status: review\n\n# M3\n");
    assert_gate_no_go(&fixture.report(), "human.m3_signed");
    assert_gate_ok(&fixture.report(), "human.m4_signed");
    fixture.write("plan/milestones/M3.md", &m3);
    fixture.write("plan/milestones/M4.md", "status: review\n\n# M4\n");
    assert_gate_no_go(&fixture.report(), "human.m4_signed");
    assert_gate_ok(&fixture.report(), "human.m3_signed");
    fixture.write("plan/milestones/M3.md", "status: review\n\n# M3\n");
    let report = fixture.report();
    assert_gate_no_go(&report, "human.m3_signed");
    assert_gate_no_go(&report, "human.m4_signed");

    // After signing, the canonical `status: signed` is required and passes.
    fixture.write("plan/milestones/M3.md", &m3);
    fixture.write("plan/milestones/M4.md", &m4);
    assert_go(&fixture.report());
}

#[test]
fn release_check_requires_golden_bless_record() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());

    let record_rel = "reports/ios/golden-bless.json";
    let record_text = fixture.read(record_rel);
    let record: Value = serde_json::from_str(&record_text).expect("record json");

    // golden/documents + manifest without golden-bless.json fails.
    std::fs::remove_file(fixture.root().join(record_rel)).expect("remove record");
    assert_gate_no_go(&fixture.report(), "human.golden_bless");
    assert!(
        fixture
            .root()
            .join("golden/documents/doc.fastform")
            .is_file()
    );
    assert!(fixture.root().join("golden/manifest.blake3").is_file());
    fixture.write(record_rel, &record_text);

    let mutate = |key: &str, value: Value| {
        let mut changed = record.clone();
        changed[key] = value;
        fixture.write(
            record_rel,
            serde_json::to_string_pretty(&changed).expect("json"),
        );
        assert_gate_no_go(&fixture.report(), "human.golden_bless");
    };
    mutate("manifest_blake3", json!("0".repeat(64)));
    mutate("canvas_golden_sha256", json!("0".repeat(64)));
    mutate("blessed_by", json!("agent"));
    mutate("schema", json!("fastform.golden-bless/2"));
    mutate("blessed_at", json!("not-a-date"));
    mutate("canvas_human_bless", json!("pending"));
    mutate("documents", json!({}));
    let doc_hash = record["documents"]["documents/doc.fastform"].clone();
    let duplicate_documents = json!({
        "documents/doc.fastform": doc_hash,
        "golden/documents/doc.fastform": doc_hash,
    });
    mutate("documents", duplicate_documents);
    let duplicate_report = fixture.report();
    assert_gate_no_go(&duplicate_report, "human.golden_bless");
    assert!(
        duplicate_report
            .gate("human.golden_bless")
            .expect("gate")
            .detail
            .contains("duplicate normalized"),
        "duplicate normalized keys must be rejected explicitly: {}",
        duplicate_report
            .gate("human.golden_bless")
            .expect("gate")
            .detail
    );
    fixture.write(record_rel, &record_text);

    // A golden document that disagrees with the manifest fails too.
    let doc = fixture.read("golden/documents/doc.fastform");
    fixture.write(
        "golden/documents/doc.fastform",
        "tampered golden document\n",
    );
    let report = fixture.report();
    assert_gate_no_go(&report, "human.golden_documents");
    fixture.write("golden/documents/doc.fastform", &doc);

    // Missing golden document fails.
    std::fs::remove_file(fixture.root().join("golden/documents/doc.fastform")).expect("remove doc");
    assert_gate_no_go(&fixture.report(), "human.golden_documents");
    fixture.write("golden/documents/doc.fastform", &doc);

    assert_go(&fixture.report());
}

#[test]
fn release_check_rejects_accepted_status() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());

    let m3 = fixture.read("plan/milestones/M3.md");
    let m4 = fixture.read("plan/milestones/M4.md");
    fixture.write("plan/milestones/M3.md", "status: accepted\n\n# M3\n");
    let report = fixture.report();
    assert_gate_no_go(&report, "human.m3_signed");
    assert!(
        report
            .gate("human.m3_signed")
            .expect("gate")
            .detail
            .contains("accepted"),
        "detail must explain that accepted is not a signature"
    );
    fixture.write("plan/milestones/M3.md", &m3);

    fixture.write("plan/milestones/M4.md", "status: accepted\n\n# M4\n");
    assert_gate_no_go(&fixture.report(), "human.m4_signed");
    fixture.write("plan/milestones/M4.md", &m4);

    // The M5 package header is canonical too: `accepted` is rejected.
    let m5 = fixture.read("plan/milestones/M5.md");
    fixture.write(
        "plan/milestones/M5.md",
        m5.replacen("status: review", "status: accepted", 1),
    );
    assert_gate_no_go(&fixture.report(), "milestone.m5_status");
    fixture.write("plan/milestones/M5.md", &m5);

    assert_go(&fixture.report());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "scope override fixture plus strict status negation and confirmation-placement matrix"
)]
fn release_check_requires_explicit_scope_override_signoff() {
    let fixture = Fixture::new();
    let report = fixture.report();
    assert_go(&report);
    for gate in [
        "scope.d15",
        "scope.p7b",
        "scope.w3",
        "scope.w1ad",
        "scope.testflight",
    ] {
        assert_gate_ok(&report, gate);
    }

    let m5 = fixture.read("plan/milestones/M5.md");
    let confirmation =
        "M5-D15-CONFIRMED date=2026-12-21 W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b";
    assert!(m5.contains(confirmation));

    // Without the tracked confirmation, scope deviation and TestFlight are
    // NO-GO, not silently ok.
    let unconfirmed = m5.replacen(confirmation, "", 1);
    fixture.write("plan/milestones/M5.md", &unconfirmed);
    let report = fixture.report();
    for gate in ["scope.d15", "scope.p7b", "scope.w3", "scope.testflight"] {
        assert_gate_no_go(&report, gate);
    }
    assert!(report.render().contains("NO-GO"));

    // A gitignored .superpowers note is not evidence and is never read.
    fixture.write(
        ".superpowers/sdd/60-m5-release/human-decisions.md",
        format!("{confirmation}\n"),
    );
    assert_gate_no_go(&fixture.report(), "scope.d15");
    fixture.write("plan/milestones/M5.md", &m5);
    assert_go(&fixture.report());

    // With confirmation the rows are active; a stale NO-GO row is rejected.
    let stale_scope_row = m5.replacen(
        "| Scope M5-D15 | явно подтверждены W3→M6, P7b excluded, TestFlight | §12.5 | запись решения в M5.md | человек | confirmed 2026-12-21 |",
        "| Scope M5-D15 | явно подтверждены W3→M6, P7b excluded, TestFlight | §12.5 | запись решения в M5.md | человек | NO-GO (не подтверждено) |",
        1,
    );
    assert_ne!(stale_scope_row, m5);
    fixture.write("plan/milestones/M5.md", &stale_scope_row);
    assert_gate_no_go(&fixture.report(), "scope.d15");
    fixture.write("plan/milestones/M5.md", &m5);

    // Scope status is exact and fail-closed: negations and unknown text fail.
    let scope_row = "| Scope M5-D15 | явно подтверждены W3→M6, P7b excluded, TestFlight | §12.5 | запись решения в M5.md | человек | confirmed 2026-12-21 |";
    assert!(m5.contains(scope_row));
    for bad_status in [
        "not confirmed 2026-12-21",
        "not confirmed",
        "confirmed 2026-12-21 pending",
        "confirmed 2026-12-21 extra",
        "NO-GO confirmed 2026-12-21",
        "confirmed 2026-12-20",
        "ok",
    ] {
        let bad = m5.replacen(
            scope_row,
            &format!(
                "| Scope M5-D15 | явно подтверждены W3→M6, P7b excluded, TestFlight | §12.5 | запись решения в M5.md | человек | {bad_status} |"
            ),
            1,
        );
        assert_ne!(bad, m5);
        fixture.write("plan/milestones/M5.md", &bad);
        assert_gate_no_go(&fixture.report(), "scope.d15");
    }
    fixture.write("plan/milestones/M5.md", &m5);

    // A missing `## Work packages` section fails closed for scope.p7b.
    let no_work_packages = m5.replacen("## Work packages", "## Packages", 1);
    assert_ne!(no_work_packages, m5);
    fixture.write("plan/milestones/M5.md", &no_work_packages);
    let report = fixture.report();
    assert_gate_no_go(&report, "scope.p7b");
    assert!(
        report
            .gate("scope.p7b")
            .expect("gate")
            .detail
            .contains("`## Work packages` section is missing"),
        "missing section must be named: {}",
        report.gate("scope.p7b").expect("gate").detail
    );
    fixture.write("plan/milestones/M5.md", &m5);

    // A confirmation line must start at column 0, without indentation.
    let indented = m5.replacen(confirmation, &format!("  {confirmation}"), 1);
    assert_ne!(indented, m5);
    fixture.write("plan/milestones/M5.md", &indented);
    let report = fixture.report();
    for gate in ["scope.d15", "scope.p7b", "scope.w3", "scope.testflight"] {
        assert_gate_no_go(&report, gate);
    }
    assert!(
        report
            .gate("scope.d15")
            .expect("gate")
            .detail
            .contains("column 0"),
        "indented confirmation must be rejected explicitly: {}",
        report.gate("scope.d15").expect("gate").detail
    );
    fixture.write("plan/milestones/M5.md", &m5);

    // A confirmation missing any required decision or with an invalid date is rejected.
    for incomplete in [
        "M5-D15-CONFIRMED date=2026-12-21 P7b_DocumentQueue=excluded TestFlight=b D7=b",
        "M5-D15-CONFIRMED date=2026-12-21 W3=M6 TestFlight=b D7=b",
        "M5-D15-CONFIRMED date=2026-12-21 W3=M6 P7b_DocumentQueue=excluded D7=b",
        "M5-D15-CONFIRMED date=bad W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b",
        "M5-D15-CONFIRMED date=2026-02-30 W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b",
        "M5-D15-CONFIRMED date=2025-02-29 W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b",
        "M5-D15-CONFIRMED date=2026-04-31 W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b",
        "M5-D15-CONFIRMED date=2026-13-01 W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b",
        "M5-D15-CONFIRMED date=2026-12-00 W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b",
        "M5-D15-CONFIRMED date=2026-12-21 W3=M5 P7b_DocumentQueue=excluded TestFlight=b D7=b",
    ] {
        let broken = m5.replacen(confirmation, incomplete, 1);
        fixture.write("plan/milestones/M5.md", &broken);
        assert_gate_no_go(&fixture.report(), "scope.d15");
    }
    fixture.write("plan/milestones/M5.md", &m5);
    assert_go(&fixture.report());
}

#[test]
fn release_check_rejects_silent_testflight_deferral() {
    let fixture = Fixture::new();
    let m5 = fixture.read("plan/milestones/M5.md");
    assert_gate_ok(&fixture.report(), "scope.testflight");

    // `deferred` without the confirmed form is silent deferral: fail.
    let silent = m5.replacen(
        "| TestFlight | D7=b подтверждён | M5-D7/M5-D15 | запись | человек | deferred (D7=b, confirmed 2026-12-21) |",
        "| TestFlight | D7=b подтверждён | M5-D7/M5-D15 | запись | человек | deferred |",
        1,
    );
    assert_ne!(silent, m5);
    fixture.write("plan/milestones/M5.md", &silent);
    assert_gate_no_go(&fixture.report(), "scope.testflight");
    fixture.write("plan/milestones/M5.md", &m5);

    // Negated or malformed D7=b status also fails closed.
    for bad_status in [
        "not deferred (D7=b, confirmed 2026-12-21)",
        "deferred (D7=b, confirmed 2026-02-30)",
        "confirmed (D7=b, confirmed 2026-12-21)",
        "deferred (D7=b, confirmed)",
    ] {
        let bad = m5.replacen(
            "| TestFlight | D7=b подтверждён | M5-D7/M5-D15 | запись | человек | deferred (D7=b, confirmed 2026-12-21) |",
            &format!(
                "| TestFlight | D7=b подтверждён | M5-D7/M5-D15 | запись | человек | {bad_status} |"
            ),
            1,
        );
        fixture.write("plan/milestones/M5.md", &bad);
        assert_gate_no_go(&fixture.report(), "scope.testflight");
    }
    fixture.write("plan/milestones/M5.md", &m5);

    // Unconfirmed D7 with deferred is NO-GO even if the row looks confirmed.
    let confirmation =
        "M5-D15-CONFIRMED date=2026-12-21 W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b";
    let unconfirmed = m5.replacen(confirmation, "", 1);
    fixture.write("plan/milestones/M5.md", &unconfirmed);
    assert_gate_no_go(&fixture.report(), "scope.testflight");
    fixture.write("plan/milestones/M5.md", &m5);

    // D7=a requires an accepted build; deferred is rejected.
    let d7a_deferred = m5
        .replacen(
            confirmation,
            "M5-D15-CONFIRMED date=2026-12-21 W3=M6 P7b_DocumentQueue=excluded TestFlight=a D7=a",
            1,
        )
        .replacen(
            "| TestFlight | D7=b подтверждён | M5-D7/M5-D15 | запись | человек | deferred (D7=b, confirmed 2026-12-21) |",
            "| TestFlight | D7=a принят | M5-D7/M5-D15 | запись | человек | deferred (D7=b, confirmed 2026-12-21) |",
            1,
        );
    fixture.write("plan/milestones/M5.md", &d7a_deferred);
    assert_gate_no_go(&fixture.report(), "scope.testflight");

    let d7a_deferred_silent = m5
        .replacen(
            confirmation,
            "M5-D15-CONFIRMED date=2026-12-21 W3=M6 P7b_DocumentQueue=excluded TestFlight=a D7=a",
            1,
        )
        .replacen(
            "| TestFlight | D7=b подтверждён | M5-D7/M5-D15 | запись | человек | deferred (D7=b, confirmed 2026-12-21) |",
            "| TestFlight | D7=a принят | M5-D7/M5-D15 | запись | человек | deferred |",
            1,
        );
    fixture.write("plan/milestones/M5.md", &d7a_deferred_silent);
    assert_gate_no_go(&fixture.report(), "scope.testflight");

    // D7=a with an accepted build passes.
    let d7a_accepted = m5
        .replacen(
            confirmation,
            "M5-D15-CONFIRMED date=2026-12-21 W3=M6 P7b_DocumentQueue=excluded TestFlight=a D7=a",
            1,
        )
        .replacen(
            "| TestFlight | D7=b подтверждён | M5-D7/M5-D15 | запись | человек | deferred (D7=b, confirmed 2026-12-21) |",
            "| TestFlight | D7=a принят | M5-D7/M5-D15 | запись | человек | accepted (2026-12-22) |",
            1,
        );
    fixture.write("plan/milestones/M5.md", &d7a_accepted);
    let report = fixture.report();
    assert_gate_ok(&report, "scope.d15");
    assert_gate_ok(&report, "scope.testflight");

    // D7=a only accepts the exact dated `accepted (YYYY-MM-DD)` form.
    for bad_status in [
        "not accepted",
        "не принята",
        "accepted",
        "not accepted (2026-12-22)",
        "accepted (2026-02-30)",
        "accepted (2026-12-22) pending",
        "ok",
        "pending",
    ] {
        let bad = d7a_accepted.replacen(
            "| TestFlight | D7=a принят | M5-D7/M5-D15 | запись | человек | accepted (2026-12-22) |",
            &format!(
                "| TestFlight | D7=a принят | M5-D7/M5-D15 | запись | человек | {bad_status} |"
            ),
            1,
        );
        assert_ne!(bad, d7a_accepted);
        fixture.write("plan/milestones/M5.md", &bad);
        assert_gate_no_go(&fixture.report(), "scope.testflight");
    }

    fixture.write("plan/milestones/M5.md", &m5);
    assert_go(&fixture.report());
}

#[test]
fn release_check_does_not_accept_w3_or_w1ad_proxy() {
    let fixture = Fixture::new();
    let m5 = fixture.read("plan/milestones/M5.md");
    let report = fixture.report();
    assert_gate_ok(&report, "host.t0_batch");
    assert_gate_ok(&report, "scope.w3");
    assert_gate_ok(&report, "scope.w1ad");

    let w3_row =
        "| W3 | open (M6) | design/43, M5-D15 | spike/reports/wasm.csv | человек | open (M6) |";
    let w1ad_row =
        "| W1-AΔ | inherited spike evidence | — | spike/reports/latency-r5m.csv | — | inherited |";
    assert!(m5.contains(w3_row));
    assert!(m5.contains(w1ad_row));

    // W3 cannot be closed by a proxy/host status.
    for bad_status in ["ok", "proxy-ok", "closed (M6)", "measured", "proxy-ok (T0)"] {
        let bad = m5.replacen(
            w3_row,
            &format!(
                "| W3 | open (M6) | design/43, M5-D15 | spike/reports/wasm.csv | человек | {bad_status} |"
            ),
            1,
        );
        fixture.write("plan/milestones/M5.md", &bad);
        assert_gate_no_go(&fixture.report(), "scope.w3");
    }

    // W3 cannot be evidenced by M5 host/T0 artifacts.
    let bad_evidence = m5.replacen(
        w3_row,
        "| W3 | open (M6) | design/43, M5-D15 | reports/rc/t0_batch.csv | человек | open (M6) |",
        1,
    );
    fixture.write("plan/milestones/M5.md", &bad_evidence);
    assert_gate_no_go(&fixture.report(), "scope.w3");

    // W3 open (M6) is only acceptable under a confirmed M5-D15.
    let unconfirmed = m5.replacen(
        "M5-D15-CONFIRMED date=2026-12-21 W3=M6 P7b_DocumentQueue=excluded TestFlight=b D7=b",
        "",
        1,
    );
    fixture.write("plan/milestones/M5.md", &unconfirmed);
    assert_gate_no_go(&fixture.report(), "scope.w3");
    fixture.write("plan/milestones/M5.md", &m5);

    // W1-AΔ cannot be closed by proxy, host or device rows either.
    for bad_status in [
        "ok",
        "proxy-ok",
        "measured",
        "closed",
        "device-ok",
        "Inherited",
    ] {
        let bad = m5.replacen(
            w1ad_row,
            &format!(
                "| W1-AΔ | inherited spike evidence | — | spike/reports/latency-r5m.csv | — | {bad_status} |"
            ),
            1,
        );
        fixture.write("plan/milestones/M5.md", &bad);
        assert_gate_no_go(&fixture.report(), "scope.w1ad");
    }
    let bad_w1ad_evidence = m5.replacen(
        w1ad_row,
        "| W1-AΔ | inherited spike evidence | — | reports/rc/w2.csv | — | inherited |",
        1,
    );
    fixture.write("plan/milestones/M5.md", &bad_w1ad_evidence);
    assert_gate_no_go(&fixture.report(), "scope.w1ad");

    fixture.write("plan/milestones/M5.md", &m5);
    let report = fixture.report();
    assert_gate_ok(&report, "scope.w3");
    assert_gate_ok(&report, "scope.w1ad");
    assert!(report.honesty.contains("cannot prove human authorship"));
    assert_eq!(report.honesty, HONESTY);
    assert_go(&report);
}

#[test]
fn release_check_rc_size_archive_matches_file_and_tree_size() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());

    let size = fixture.read("reports/ios/rc-size.csv");
    let ipa = b"fixture-ipa-archive-bytes";
    let ipa_row = format!(
        "r1,archive,archive,ipa_bytes,{},bytes,sha256:{};path=reports/ios/archive/FastFormDemo.ipa",
        ipa.len(),
        sha256_hex(ipa)
    );
    assert!(size.contains(&ipa_row));

    // A file archive whose recorded byte size disagrees with the file fails.
    let wrong_size = size.replacen(
        &ipa_row,
        &format!(
            "r1,archive,archive,ipa_bytes,{},bytes,sha256:{};path=reports/ios/archive/FastFormDemo.ipa",
            ipa.len() + 1,
            sha256_hex(ipa)
        ),
        1,
    );
    assert_ne!(wrong_size, size);
    fixture.write("reports/ios/rc-size.csv", &wrong_size);
    let report = fixture.report();
    assert_gate_no_go(&report, "device.rc_size");
    assert!(
        report
            .gate("device.rc_size")
            .expect("gate")
            .detail
            .contains("archive size mismatch"),
        "file size mismatch must be explicit: {}",
        report.gate("device.rc_size").expect("gate").detail
    );
    fixture.write("reports/ios/rc-size.csv", &size);

    // A directory `.app` archive uses the documented deterministic tree digest
    // and total regular-file size; both must match.
    let app_rel = "reports/ios/archive/FastFormDemo.app";
    fixture.write(&format!("{app_rel}/Info.plist"), b"fixture app plist\n");
    fixture.write(&format!("{app_rel}/FastFormDemo"), b"fixture app binary\n");
    let (tree_digest, tree_size) = tree_digest_and_size(&fixture.root().join(app_rel));
    let tree_row = format!(
        "r2,archive,archive,app_bytes,{tree_size},bytes,sha256:{tree_digest};path={app_rel}"
    );
    let with_tree = format!("{size}{tree_row}\n");
    fixture.write("reports/ios/rc-size.csv", &with_tree);
    assert_gate_ok(&fixture.report(), "device.rc_size");

    let wrong_tree_size = with_tree.replacen(
        &tree_row,
        &format!(
            "r2,archive,archive,app_bytes,{},bytes,sha256:{tree_digest};path={app_rel}",
            tree_size + 1
        ),
        1,
    );
    assert_ne!(wrong_tree_size, with_tree);
    fixture.write("reports/ios/rc-size.csv", &wrong_tree_size);
    let report = fixture.report();
    assert_gate_no_go(&report, "device.rc_size");
    assert!(
        report
            .gate("device.rc_size")
            .expect("gate")
            .detail
            .contains("archive size mismatch"),
        "tree size mismatch must be explicit: {}",
        report.gate("device.rc_size").expect("gate").detail
    );

    let wrong_tree_digest = with_tree.replacen(
        &tree_row,
        &format!(
            "r2,archive,archive,app_bytes,{tree_size},bytes,sha256:{};path={app_rel}",
            "0".repeat(64)
        ),
        1,
    );
    fixture.write("reports/ios/rc-size.csv", &wrong_tree_digest);
    let report = fixture.report();
    assert_gate_no_go(&report, "device.rc_size");
    assert!(
        report
            .gate("device.rc_size")
            .expect("gate")
            .detail
            .contains("archive sha256 mismatch"),
        "tree sha mismatch must be explicit: {}",
        report.gate("device.rc_size").expect("gate").detail
    );

    fixture.write("reports/ios/rc-size.csv", &size);
    assert_go(&fixture.report());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "archive and footprint threshold matrix shares one fixture builder"
)]
fn release_check_rc_size_footprint_convention_and_caps() {
    let fixture = Fixture::new();
    let size = fixture.read("reports/ios/rc-size.csv");
    let import_line =
        "r1,footprint,device,phys_footprint,1000000,bytes,instruments:import:import.trace\n";
    let general_line =
        "r1,footprint,device,phys_footprint,2000000,bytes,instruments:memory.trace\n";
    assert!(size.contains(import_line));
    assert!(size.contains(general_line));
    assert_gate_ok(&fixture.report(), "device.rc_size");

    // Every footprint row is checked: a general row may exceed 96 MiB up to 250 MiB.
    let hundred_mib = 100 * 1024 * 1024u64;
    let general_100 = format!(
        "r1,footprint,device,phys_footprint,{hundred_mib},bytes,instruments:memory.trace\n"
    );
    fixture.write(
        "reports/ios/rc-size.csv",
        size.replacen(general_line, &general_100, 1),
    );
    assert_gate_ok(&fixture.report(), "device.rc_size");

    // General footprint above 250 MiB fails.
    let over_general = format!(
        "r1,footprint,device,phys_footprint,{},bytes,instruments:memory.trace\n",
        250 * 1024 * 1024 + 1
    );
    fixture.write(
        "reports/ios/rc-size.csv",
        size.replacen(general_line, &over_general, 1),
    );
    let report = fixture.report();
    assert_gate_no_go(&report, "device.rc_size");
    assert!(
        report
            .gate("device.rc_size")
            .expect("gate")
            .detail
            .contains("250 MiB"),
        "general cap must be named: {}",
        report.gate("device.rc_size").expect("gate").detail
    );

    // Import footprint above 96 MiB fails, even under the general 250 MiB cap.
    let over_import = format!(
        "r1,footprint,device,phys_footprint,{},bytes,instruments:import:import.trace\n",
        96 * 1024 * 1024 + 1
    );
    fixture.write(
        "reports/ios/rc-size.csv",
        size.replacen(import_line, &over_import, 1),
    );
    let report = fixture.report();
    assert_gate_no_go(&report, "device.rc_size");
    assert!(
        report
            .gate("device.rc_size")
            .expect("gate")
            .detail
            .contains("96 MiB"),
        "import cap must be named: {}",
        report.gate("device.rc_size").expect("gate").detail
    );

    // At exactly 96 MiB the import row passes.
    let at_import_cap = format!(
        "r1,footprint,device,phys_footprint,{},bytes,instruments:import:import.trace\n",
        96 * 1024 * 1024
    );
    fixture.write(
        "reports/ios/rc-size.csv",
        size.replacen(import_line, &at_import_cap, 1),
    );
    assert_gate_ok(&fixture.report(), "device.rc_size");

    // A bare `import` substring without the explicit `import:` prefix is ambiguous.
    for ambiguous in [
        "instruments:import.trace",
        "instruments:my-import.trace",
        "instruments:IMPORT.trace",
    ] {
        let bad = format!("r1,footprint,device,phys_footprint,1000000,bytes,{ambiguous}\n");
        fixture.write(
            "reports/ios/rc-size.csv",
            size.replacen(import_line, &bad, 1),
        );
        let report = fixture.report();
        assert_gate_no_go(&report, "device.rc_size");
        assert!(
            report
                .gate("device.rc_size")
                .expect("gate")
                .detail
                .contains("ambiguous"),
            "ambiguous provenance, not threshold, must be rejected: {}",
            report.gate("device.rc_size").expect("gate").detail
        );
    }

    // An empty import trace name is rejected.
    let empty_import = "r1,footprint,device,phys_footprint,1000000,bytes,instruments:import:\n";
    fixture.write(
        "reports/ios/rc-size.csv",
        size.replacen(import_line, empty_import, 1),
    );
    assert_gate_no_go(&fixture.report(), "device.rc_size");

    // A missing import marker fails closed.
    fixture.write("reports/ios/rc-size.csv", size.replacen(import_line, "", 1));
    let report = fixture.report();
    assert_gate_no_go(&report, "device.rc_size");
    assert!(
        report
            .gate("device.rc_size")
            .expect("gate")
            .detail
            .contains("no incremental import footprint row"),
        "missing import row must be explicit: {}",
        report.gate("device.rc_size").expect("gate").detail
    );

    fixture.write("reports/ios/rc-size.csv", &size);
    assert_go(&fixture.report());
}

#[test]
fn release_check_rejects_checklist_path_traversal_and_symlinks() {
    let fixture = Fixture::new();
    assert_go(&fixture.report());
    let checklist = fixture.read("reports/ios/device-checklist.md");
    fixture.write("outside-target.txt", b"outside fixture\n");
    let outside_sha = sha256_hex(b"outside fixture\n");

    for injection in [
        format!("| `reports/ios/../outside-target.txt` | {outside_sha} |\n"),
        format!("| `reports/ios/../*` | {outside_sha} |\n"),
        format!("| `reports/ios//outside-target.txt` | {outside_sha} |\n"),
        format!("| `/outside-target.txt` | {outside_sha} |\n"),
    ] {
        let bad = format!("{checklist}{injection}");
        fixture.write("reports/ios/device-checklist.md", &bad);
        let report = fixture.report();
        assert_gate_no_go(&report, "human.artifact_sha");
        let detail = &report.gate("human.artifact_sha").expect("gate").detail;
        assert!(
            detail.contains("path must")
                || detail.contains("..")
                || detail.contains("repository-relative"),
            "traversal/absolute path must be rejected explicitly: {detail}"
        );
    }
    fixture.write("reports/ios/device-checklist.md", &checklist);

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        // A direct symlink row is rejected.
        let direct_link = fixture.root().join("reports/ios/escape.bin");
        symlink(fixture.root().join("outside-target.txt"), &direct_link).expect("symlink");
        let bad = format!("{checklist}| `reports/ios/escape.bin` | {outside_sha} |\n");
        fixture.write("reports/ios/device-checklist.md", &bad);
        let report = fixture.report();
        assert_gate_no_go(&report, "human.artifact_sha");
        assert!(
            report
                .gate("human.artifact_sha")
                .expect("gate")
                .detail
                .contains("symlink"),
            "direct symlink must be rejected explicitly: {}",
            report.gate("human.artifact_sha").expect("gate").detail
        );
        std::fs::remove_file(&direct_link).expect("remove direct symlink");

        // A symlink matching the baseline `*.png` glob is rejected.
        let glob_link = fixture.root().join("reports/ios/escape.png");
        symlink(fixture.root().join("outside-target.txt"), &glob_link).expect("symlink");
        fixture.write("reports/ios/device-checklist.md", &checklist);
        let report = fixture.report();
        assert_gate_no_go(&report, "human.artifact_sha");
        assert!(
            report
                .gate("human.artifact_sha")
                .expect("gate")
                .detail
                .contains("symlink"),
            "glob symlink must be rejected explicitly: {}",
            report.gate("human.artifact_sha").expect("gate").detail
        );
        std::fs::remove_file(&glob_link).expect("remove glob symlink");

        // A symlinked directory matching a glob is rejected.
        let outside_dir = fixture.root().join("outside-dir");
        std::fs::create_dir_all(&outside_dir).expect("mkdir outside");
        std::fs::write(outside_dir.join("shot.png"), b"outside png\n").expect("write outside png");
        let dir_link = fixture.root().join("reports/ios/linkdir");
        symlink(&outside_dir, &dir_link).expect("symlink dir");
        let bad = format!("{checklist}| `reports/ios/linkdir/*.png` | {outside_sha} |\n");
        fixture.write("reports/ios/device-checklist.md", &bad);
        let report = fixture.report();
        assert_gate_no_go(&report, "human.artifact_sha");
        assert!(
            report
                .gate("human.artifact_sha")
                .expect("gate")
                .detail
                .contains("symlink"),
            "symlink directory must be rejected explicitly: {}",
            report.gate("human.artifact_sha").expect("gate").detail
        );
        std::fs::remove_file(&dir_link).expect("remove dir symlink");
    }

    fixture.write("reports/ios/device-checklist.md", &checklist);
    assert_go(&fixture.report());
}
