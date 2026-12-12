# FastForm iPad demo (M2, Task 7)

SwiftUI shell + `CAMetalLayer` canvas on the T0 stroke path
(`design/46 §6`, `plan/57 Task 7`). `apps/ios` is outside the Cargo
workspace; the generated Xcode project is never edited by hand.

- Bundle id: `dev.fastform.spike`
- Team: `A68XWF77X2` (Automatic signing)
- Deployment target: iOS 27.0, iPad only
- Rust library: `libfastform_ffi.a` for `aarch64-apple-ios`
- Camera: fixed, page 1024×1366 pt centred; no pan/zoom by design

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
(`AGENTS.md`).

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
keeps it predictable.

## What the demo does

- Pencil is preferred; finger works too (pressure 1.0).
- `touchesMoved` → coalesced touches → one `ff_stroke_push` per event.
- `touchesEnded` → `ff_stroke_flush` → `ff_stroke_finish` → `ff_doc_apply`.
- Undo/Redo call `ff_doc_undo`/`ff_doc_redo`; Clear starts a fresh document.
- The toolbar shows the live object count.
- Push durations are appended to `Documents/push.csv`
  (`run,target,stroke,push,samples,duration_ns`) and bracketed with
  `os_signpost` (`subsystem dev.fastform.spike`, category `pointsOfInterest`).

## Diagnostics

```sh
xcrun devicectl device copy from \
  --device 00008122-000C184022DA801C \
  --domain-type appDataContainer \
  --domain-identifier dev.fastform.spike \
  --source Documents/push.csv \
  --destination ./push.csv
```

`xcrun devicectl device capture --help` lists the screenshot/recording
subcommands available in the installed Xcode 27.2.
