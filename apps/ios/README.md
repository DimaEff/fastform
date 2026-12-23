# FastForm iPad app (0.5.0 — M5)

SwiftUI shell + `CAMetalLayer` canvas on the T0 stroke path
(`design/46 §6`, `design/50`). `apps/ios` is outside the Cargo workspace; the
generated Xcode project is never edited by hand and is not committed.

- Version: `0.5.0` (`MARKETING_VERSION`), build `5` (`CURRENT_PROJECT_VERSION`) —
  set in `project.yml` and substituted into `Support/Info.plist`.
- Bundle id: `dev.fastform.spike` (unchanged until the human decision M5-D7)
- Team: `A68XWF77X2` (Automatic signing)
- Deployment target: iOS 27.2, iPad only (`TARGETED_DEVICE_FAMILY: 2`)
- Rust library: `libfastform_ffi.a` for `aarch64-apple-ios`; ABI `ff_api_version = 3`
- Camera: fixed, page 1024×1366 pt centred; no pan/zoom by design
- Privacy manifest: `Support/PrivacyInfo.xcprivacy` — bundled as a resource;
  tracking off, no collected data types, required-reason APIs audited
  (`UserDefaults` `CA92.1`, file timestamps `C617.1`/`3B52.1`). Export
  compliance: `ITSAppUsesNonExemptEncryption = false` (standard APIs only).
  Details — `RELEASING.md`.

## Build

```sh
# 1. Rust static library (device slice)
mise run ios-ffi

# 2. Xcode project (xcodegen 2.46)
cd apps/ios && xcodegen generate
```

`apps/ios/Vendor/libfastform_ffi.a` is produced by `mise run ios-ffi`
(which runs `cargo build -p fastform-ffi --release --target aarch64-apple-ios`).
There is deliberately no Xcode Run Script phase that calls `cargo`
(`AGENTS.md`). For a simulator compile check without signing:

```sh
mise run ios-build --sdk simulator
```

## Build, install and launch on the iPad

```sh
xcodebuild \
  -project apps/ios/FastFormDemo.xcodeproj \
  -scheme FastFormDemo \
  -destination id=00008122-000C184022DA801C \
  -allowProvisioningUpdates \
  build

xcrun devicectl device install app \
  --device 00008122-000C184022DA801C \
  <path-to>/FastFormDemo.app

xcrun devicectl device process launch \
  --device 00008122-000C184022DA801C \
  dev.fastform.spike
```

The build product path is printed by `xcodebuild` (`-showBuildSettings` or the
`TARGET_BUILD_DIR`/`WRAPPER_NAME` pair). `-derivedDataPath apps/ios/build`
keeps it predictable. Archive/export/signing — `RELEASING.md`.

## What the app does (M5)

- Pencil is preferred; finger works too (pressure 1.0); «Draw with finger»
  setting (iPad default off, simulator on, first Pencil latch, manual override).
- `touchesMoved` → coalesced touches → one `ff_stroke_push` per event;
  `touchesEnded` → `ff_stroke_flush` → `ff_stroke_finish` → `ff_doc_apply`.
- Pencil prediction is display-only (scratch `FfStroke`, no document change);
  Pencil Pro squeeze/double-tap/barrel roll and touch event seam are handled
  without inventing new gestures; double-tap and two fingers + Pencil remain
  valid.
- M5a tools: pixel eraser (`Split`/`Mask`, preview/commit), restyle of existing
  strokes (`ff_edit_restyle`, inspector UI), user export frame (view state, not
  document), live image import (document picker, ImageIO normalization,
  PNG/ImageIO limits; no network).
- Undo/Redo call `ff_doc_undo`/`ff_doc_redo`; Clear starts a fresh document.
- The toolbar shows the live object count; localStorage save/open/export PNG/PDF
  as in M4.
- Crash log is local-only: `$APP_DATA/diagnostics/crashes.jsonl`
  (`Library/Application Support/FastForm/diagnostics/crashes.jsonl` on iOS)
  (`fastform.crash/1` closed codes, `0700`/`0600`, ≤2 KiB/record, ≤32 records,
  ≤64 KiB; no network, no auto-upload, no PII/paths/document strings). See
  `docs/incidents.md` for the incident template.
- Push durations are appended to `Documents/push.csv`
  (`run,target,stroke,push,samples,duration_ns`) and bracketed with
  `os_signpost` (`subsystem dev.fastform.spike`, category `pointsOfInterest`).
  `push.csv` is T0 native batch evidence, **not** W3.

## Diagnostics and measurement

`PerformanceMetricsRecorder` writes raw samples to `Documents/metrics.csv`
(header `run,target,metric,scope,sample,duration_ns`); `target=device` only on
a real device. CSV metric names are `SignpostMetric.rawValue`, while the
diagnostic signpost names in Instruments are `SignpostMetric.signpostName`:

| CSV `metric` | Diagnostic signpost |
|---|---|
| `w1a.latency` | `acceptance.w1a` |
| `w8.cold_start` | `app.launch` |
| `w8.activation` | `app.activation` |
| `w8.first_stroke` | `stroke.first_ink` |
| `edit.restyle`, `stroke.preview_replay`, `import.resource.finish` | same name |
| `canvas.frame`, `scene.build`, `scene.rebuild`, `edit.incremental`, `selection.preview`, `hit_test`, `tool.update`, `doc.save`, `doc.open`, `export` | same name (M4) |

`app.first_frame` is a diagnostic event only and never appears in
`metrics.csv`. `scope` values: `strokes=10000`, `strokes=1000`, `samples=2000`,
`samples=5000`, `import`, and the documented W1-A/W8 scopes `w1a.cold`,
`w1a.warm`, `w8.cold_start`, `w8.activation`, `w8.first_stroke`.

Device-run protocol (10 cold launches, 30 strokes/cell, trace + png, `devicectl`
copy), `rc-size.csv` (`kind=footprint` / `kind=archive`), the checklist template
and the human golden-bless order live in `reports/ios/README.md` and
`reports/ios/device-checklist.md`. Agent never fills device numbers.

```sh
xcrun devicectl device copy from \
  --device "$DEVICE_ID" \
  --domain-type appDataContainer \
  --domain-identifier dev.fastform.spike \
  --source Documents/metrics.csv \
  --destination ./reports/ios/metrics.csv
xcrun devicectl device copy from \
  --device "$DEVICE_ID" \
  --domain-type appDataContainer \
  --domain-identifier dev.fastform.spike \
  --source Documents/push.csv \
  --destination ./reports/ios/push.csv
# crash log (local only, copy manually when investigating):
xcrun devicectl device copy from \
  --device "$DEVICE_ID" \
  --domain-type appDataContainer \
  --domain-identifier dev.fastform.spike \
  --source 'Library/Application Support/FastForm/diagnostics/crashes.jsonl' \
  --destination ./crashes.jsonl
```

Устройство: `xcrun devicectl list devices`. `xcrun devicectl device capture
--help` lists the screenshot/recording subcommands available in the installed
Xcode 27.2.
