# T-0018 — отчёт

Источник: `.superpowers/sdd/57-m2-document-brush/task-7-report.md` (полный
отчёт с вербатим-выводом команд и скриншотом); ниже — сводка и точный статус.

## Что сделано

- `apps/ios` (вне Cargo): `project.yml` xcodegen, app target `FastFormDemo`,
  bundle id `dev.fastform.spike`, team `A68XWF77X2`, bridging header,
  линковка `libfastform_ffi.a` из `Vendor/`.
- SwiftUI-оболочка, Metal-канва (`CAMetalLayer`, `CAMetalDisplayLink` 60…120,
  MSAA 4x, Solid pipeline, blending `srcAlpha/oneMinusSrcAlpha`, stride 24),
  coalesced touches → `ff_stroke_begin/push/geometry` → `flush` → `finish` →
  `ff_doc_apply` → `ff_scene_build`; Undo/Redo/Clear, счётчик объектов.
- `PushLog` — CSV `run,target,stroke,push,samples,duration_ns` в контейнер
  приложения; `mise run ios-ffi` собирает `aarch64-apple-ios` release и
  копирует `.a` в `apps/ios/Vendor/`.

## Сборка и установка

- `mise run ios-ffi` — `Finished release profile in 11.07s`.
- `xcodebuild ... -destination id=… clean build` — `** BUILD SUCCEEDED **`;
  предупреждений компилятора/линкера/подписи нет.
- `xcrun devicectl device install app` — `App installed`, bundle id
  `dev.fastform.spike`; профиль содержит идентификатор устройства, `codesign`
  валиден.

## Запуск — проверен на устройстве

Первая попытка `devicectl device process launch` вернула
`FBSOpenApplicationErrorDomain error 3` («Untrusted Developer»), скриншот —
`task-7-ipad-untrusted.png`. После ручного Trust на iPad запуск успешен.
При первом запуске приложение падало: Metal отверг `uchar4Normalized` как
`uchar4`, затем `CAMetalDisplayLink` запретил `nextDrawable`. Исправлено в
`89b2f3f`: шейдер принимает `float4`, drawable берётся из
`CAMetalDisplayLink.Update`. После пересборки и установки штрих пальцем и
Pencil рисуется, счётчик доходит до 18, Undo/Redo/Clear работают; скриншот —
`device/stroke.png`. Задержка субъективно заметна; e2e-числа с устройства не
снимались (нет signpost-экспорта), поэтому заявляется только CPU-proxy
p99 34 625 ns из M2 bench.

## Отклонения

- Bridging header обходит коллизию Objective-C `Protocol` с enumerator
  `ErrorCode::Protocol` через `#define Protocol FfErrorCodeProtocol`;
  настоящий фикс — отдельный контрактный коммит.
- `apps/ios/Tests` отсутствует: нет runtime симулятора, цель — физический iPad.

Коммит: `765aced` (`feat(m2): iOS-оболочка демо`).
