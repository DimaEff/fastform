# Golden-данные

Каталог хранит эталонные данные, на которых проверяется детерминизм ядра. Здесь нет
сгенерированных реализацией «снапшотов»: каждый файл — вход или эталон, а его байты
зафиксированы в `manifest.blake3`.

## Формат манифеста

`golden/manifest.blake3` — по одной строке на файл:

```
<blake3>  <относительный путь>
```

- `<blake3>` — 64 шестнадцатеричных символа в нижнем регистре, хеш BLAKE3 содержимого файла.
- Между хешем и путём ровно два пробела (формат `sha256sum`, привычный для проверки глазами).
- Путь относителен корня `golden/` и использует `/`; строки отсортированы по пути.
- Сам `manifest.blake3` в манифест не входит: иначе хеш зависел бы от себя.
- Корневой `README.md` (этот файл) — документация, а не эталон, и тоже не хешируется.
  Вложенные `README.md` в `inputs/`, `documents/` и `images/` — обычные данные.

Проверка и пересборка — только через `xtask`:

```sh
cargo run -q -p xtask -- golden compare
```

`compare` пересчитывает хеши и падает на первом расхождении: изменённый, пропавший или
лишний файл. Пропусков среди данных нет: `.gitkeep` и вложенные README хешируются.
Исключены только сам манифест и этот корневой README — документация, а не эталон.

## Bless — только человек

Пересобрать манифест может только человек, и только вне CI:

```sh
GOLDEN_BLESS=human cargo run -q -p xtask -- golden bless
```

`xtask golden bless` отказывается работать при `CI=true` и при любом значении
`GOLDEN_BLESS`, кроме `human`. Агент не благословляет эталоны и не правит манифест
вручную: изменение golden-данных — отдельное решение человека, видимое в диффе.

## Кандидаты, human bless и `golden-bless.json` (M5)

Кандидаты golden-документов D1–D3 готовит агент вне `golden/`, иначе `compare`
падает на лишнем файле:

- `reports/rc/golden-candidates/documents/*.fastform` + `documents.blake3` — не
  эталон и не blessed; до переноса агент гоняет только
  `FASTFORM_GOLDEN_CANDIDATES=1 cargo run -q -p xtask -- golden-cross --suite documents`
  (x86_64/aarch64/wasm32), не `--suite all`: `inputs/geometry/` пуст, и `--suite all`
  fail-closed до документированного human geometry bless.

Порядок human bless (`design/50 §12.2`):

1. Человек ревьюит байты кандидатов и переносит одобренные файлы в
   `golden/documents/`.
2. Человек запускает `GOLDEN_BLESS=human cargo run -q -p xtask -- golden bless` —
   пересобирается `golden/manifest.blake3`.
3. Человек благословляет canvas golden `apps/ios/Tests/Conformance/canvas-golden-ios.json`:
   `"human_bless": "blessed"` (SSIM ≥0.995); до этого — `pending`.
4. Человек создаёт tracked `reports/ios/golden-bless.json` — machine-checkable запись
   человеческого bless со схемой `fastform.golden-bless/1`:
   - `schema`: `"fastform.golden-bless/1"`;
   - `blessed_by`: `"human"`;
   - `blessed_at`: ISO-дата (`YYYY-MM-DD`);
   - `manifest_blake3`: BLAKE3-хеш байтов `golden/manifest.blake3`;
   - `documents`: объект `{<path>: <blake3>}` — записи `golden/documents/*` из
     манифеста;
   - `canvas_human_bless`: `"blessed"`;
   - `canvas_golden_sha256`: SHA-256 файла `canvas-golden-ios.json`.
5. После записи bless агент отдельным `test-change` обновляет pinned
   `ExportAcceptanceTests`/`RendererConformanceTests` (pending→blessed); простая
   правка текста без записи bless не принимается.

Наличие только `golden/documents/*` и манифеста не заменяет запись:
`release-check` сверяет `reports/ios/golden-bless.json` с `manifest.blake3`,
записями `documents` и SHA-256 canvas golden (`design/50 §12.4`).

Правка этого корневого `README.md` — документация, а не golden-данные: `xtask golden
compare` исключает только `<root>/README.md`; `golden/manifest.blake3` и
`golden/documents/**` при этом не меняются. Вложенные `README.md` в `inputs/`,
`documents/` и `images/` остаются хешируемыми данными.

## Каталоги

- `inputs/` — входные документы и сценарии, по которым считаются эталоны.
- `documents/` — эталонные документы (канонические деревья и результаты операций);
  D1–D3 после human bless приходят сюда из `reports/rc/golden-candidates/documents/`.
- `images/` — эталонные изображения. Порог MSSIM и pinned-устройство появятся на L4/L5;
  до этого каталог пуст и удерживается в git через `.gitkeep`.

M0 фиксирует только байты в пределах одной сборки. Кросс-таргетное сравнение
(x86_64, aarch64, wasm32) — работа M2: подделывать чужие платформенные данные в M0 нельзя,
пробел записан в отчёте задачи 7.
