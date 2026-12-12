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

## Запуск — заблокирован

`devicectl device process launch` вернул `FBSOpenApplicationErrorDomain error 3`
(«invalid code signature, inadequate entitlements or its profile has not been
explicitly trusted by the user»). iPad показал «Untrusted Developer»;
скриншот — `task-7-ipad-untrusted.png`. Это не расхождение подписи, а ручной
Trust-шаг человека.

Поэтому: штрих на устройстве не отрисован и не проверен, `push.csv` с
устройства не получен, числа не заявляются. Runtime симулятора на машине
отсутствует, XCTest/XCUITest из плана не добавлены.

## Отклонения

- Bridging header обходит коллизию Objective-C `Protocol` с enumerator
  `ErrorCode::Protocol` через `#define Protocol FfErrorCodeProtocol`;
  настоящий фикс — отдельный контрактный коммит.
- `apps/ios/Tests` отсутствует: нет runtime симулятора, цель — физический iPad.

Коммит: `765aced` (`feat(m2): iOS-оболочка демо`).
