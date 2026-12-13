# M3: Store и отказоустойчивость — план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: use superpowers:subagent-driven-development
> (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use
> checkbox (`- [ ]`) syntax for tracking.

**Goal:** Реализовать объём M3 из `design/43 §3`: крейт `fastform-store` — поколения,
указатели, trial и crash-счётчик, durable safe mode и три действия, журнальный откат,
quarantine с fail-closed, GC с tombstone и keep-set, dev-подпись minisign с TOFU,
provenance из источника, диагностика; crash-harness `kill -9` по 30 точкам × 100;
машинная приёмка в CSV и пакет `plan/milestones/M3.md`.

**Architecture:** `fastform-store` — персистентная state machine, а не загрузчик. Вход —
`GenerationSpec`/`TargetSet`, собранные хостом; выход `boot` — `BootReport` с `Activation`,
дальше хост вызывает `commit`/`abort`. Крейт зависит **только** от `fastform-api` и внешних
крейтов из `design/47 §1.1`. Вся истина — файлы профиля и `state/`; `store/` — кеш,
восстанавливаемый из манифестов и сжатых артефактов. Активация двухфазная:
`поколение → trial → swap current → commit`; recovery чинит указатель. Границы и формы —
`design/47 §1–§11`; противоречия и решения — §12, карта must-fix — Приложения A–D.

**Tech Stack:** Rust 1.100.0, edition 2024, resolver 3; `std`; `#![forbid(unsafe_code)]`;
`blake3 1.8`, `cbor2 1.2`, `serde 1`, `serde_json 1`, `toml 0.8`, `tar 0.4`, `ruzstd 0.8`
(декодер, без C), `minisign-verify 0.2`; dev `proptest 1`, `tempfile 3`. Feature
`crash-harness` — не default. Все сборки `--locked`, `Cargo.lock` коммитится.

**Spec:** `design/47-store-generations.md` — **v2.1 + Appendix E**, коммит `b39b5b9`,
SHA-256 `b1c999bbdf9174e715a2d8c6f1bcdd6dc41a1c83bbc04cd39c773db0925dec03`
(2888 строк). Спека — авторитет; при расхождении плана и спеки побеждает спека, кроме
явных решений в разделе «Решённые противоречия»: они фиксируют трактовку.

**Base:** `b39b5b9` (`docs(m3): приоритет trial в release`). Предшественник M2 подписан:
`plan/milestones/M2.md` — `status: signed`, iPad-демо проверено, `.ffgeom` не подписаны и
M3 не блокируют. M3 не начинает `design/46`-код и не меняет M2 golden.

## Prerequisites

### M2 и границы

- M2-код влит: `fastform-api`, `fastform-core`, `fastform-render`, `fastform-ffi`,
  `plugins/brush-pencil`. M3 использует только `fastform-api`; `Document`/`core` в store
  не попадают (`design/47 §1.1`, P5).
- `xtask verify --only imports` уже разрешает ребро `store → api`:
  `xtask/src/checks/imports.rs:463` (`"store" => target_layer == "api"`). Файл **не
  меняется**.
- `fastform-store` отсутствует на `GREENFIELD_BASE = 5281b19`; после Task 0 он входит в
  `NEW_CRATES`, поэтому red-evidence для нового крейта легален без ослабления гейта.
- `fastform-conformance/tests/**` уже `tooling:`-путь
  (`xtask/src/manifest.rs:60`); Task 0 только распространяет маркировку на новые бинарники.

#### Контрактные дельты v2.1/v2.2 (обязательны для задач)

- `GenerationPlugin.interfaces: Vec<fastform_api::InterfaceRef>`; store **не** заводит свой
  `InterfaceRef`. `target_set_hash` кодирует `{name: tstr, version: uint}`, не `tstr`.
- `commit(&mut self, activation: &Activation) -> Result<Activation, StoreError>`; успех —
  `Normal { generation }`, отказ по карантину — `SafeMode(QuarantineConflict)`.
- `quarantine(&mut self, spec: Option<&GenerationSpec>, id, version, reason)
  -> Result<ActionOutcome>`; `release(&mut self, spec: Option<&GenerationSpec>, id, version)
  -> Result<ActionOutcome>`; `disable_third_party(&mut self,
  spec: Option<&GenerationSpec>) -> Result<SafeMode>`. `None` разрешён только при всех
  читаемых поколениях (I17).
  `ActionOutcome { activation: Option<Activation>, skipped: Vec<SkippedPlugin>,
  warnings: Vec<StoreWarning> }`; любой возвращённый `activation` проходит `eff(g,Q_after)`.
- `rollback_plan(&self, target, spec: Option<&GenerationSpec>) -> Result<RollbackPlan>`;
  неполный инвентарь при corrupt quarantine — `IncompleteInventory` (Conflict).
- Journal kinds: `rollback`, `quarantine`, `release`, `disable_third_party`; фаза
  `quarantine_restored` между `lock_restored` и `trial_written`; строгие
  `trial_cancelled`/`current_after`; `release` не трогает trial/current.
- Приложение E: `RollbackPlan.quarantine_hash`; stale plan → `RollbackPlanStale`;
  fallback `last_good` применяет текущий quarantine (`QuarantineConflict`, не Normal);
  `open` replay-ит durable journal до возврата (corrupt оставляет `boot`); trial-конфликт
  только по required-плагинам и required-зависимым (optional → skipped); дубликат записей
  `quarantine.json` = corrupt. Crash-матрица — **30 точек; 31N CSV-строк** (BeforeCurrentSwap — 2N; точка 30 —
  `AfterQuarantineDecisionWrite`).
- `commit` перепроверяет effective required set (прямой карантин и required-зависимые) до
  любой записи; `quarantine` во время Trial снимает trial и ставит
  `current=current_after` (безопасный `last_good` или `null`)
  (или `SafeMode(QuarantineConflict)`, если last_good конфликтует); `release` во время
  Trial возвращает `activation: None`. Неполный инвентарь поколений — отказ, а не
  частичный набор.
- `rollback(plan, confirmed=true)` — явное согласие с планом; store пишет
  `quarantine_after`, снимающий только `re_enabled`; отдельный `release` не нужен.
  Без `confirmed` — `ConfirmationRequired`.

### Подготовка контура M3 (входит в Task 0)

До первой продуктовой задачи, одним коммитом:

- `xtask/src/manifest.rs`: `NEW_CRATES` расширяется `"fastform-store"` (сейчас 4 элемента,
  строки 66–71); новый seeded-тест в `xtask/tests/test_manifest.rs` доказывает, что
  `fastform-store/tests/**` без красного коммита принимается только как greenfield, а
  произвольный новый крейт — нет.
- `crates/fastform-conformance/Cargo.toml`: dev-dependencies `fastform-store` и
  `fastform-compose` (для `kill9.rs`/`boot_verify.rs`/`host_adapter.rs`); store не получает
  обратного ребра.
- `mise.toml`: задачи `store-tests`, `store-kill9`, `store-boot-verify` по
  `design/47 §10.7`. `store-tests` дополнительно вызывает CSV-reporter
  (`xtask store-tests-csv`), иначе строка `reports/store/tests_*.csv` из §10.6 не имеет
  producer; сам прогон остаётся `cargo nextest run --locked -p fastform-store`.
  До Task 15 reporter — заглушка, которая пишет пустой CSV и выходит 0; гейт
  `store_test_csv_schema` включается в Task 15, поэтому промежуточные коммиты зелёные.
- `.config/test-manifest.toml`: записи для `fastform-store/tests/**` генерируются
  `xtask test-manifest generate` в каждом коммите задачи; `crates/fastform-conformance/tests/**`
  получают `reason = "tooling: ..."`.
- `xtask/src/checks/forbidden_api.rs` **не меняется**: сканер уже обходит `crates/*/src`
  (строки 38–42) и запрещает `println!`/`eprintln!`/`std::process::Command`; Task 14
  добавляет seeded-тест, что `crates/fastform-store/src/bin/fastform-store-crash.rs` не
  печатает через `println!`.
- `Cargo.toml` workspace не меняется: `members = ["crates/*", ...]` подхватывает крейт.

**Acceptance:** `cargo test -p xtask --test test_manifest` и
`cargo run -q -p xtask -- verify --only test_manifest` — зелёные; `mise tasks` показывает
три новые задачи. `GREENFIELD_BASE` не меняется задним числом.

### Решённые противоречия

Спеке следуем буквально; ниже — только места, где два её раздела нельзя выполнить
одновременно. Каждое решение закреплено тестом и записью в отчёте задачи.

1. **Счётчик точек.** Историческое «22» из ранней прозы отменено; зафиксированная спека
   уже содержит **30 точек; 31N CSV-строк**. Точки 25–30 (`AfterRollbackQuarantineWrite`,
   `AfterReleaseDecisionWrite`, `AfterQuarantineJournalWrite`, `AfterAutoQuarantineWrite`,
   `AfterDisableDecisionWrite`, `AfterQuarantineDecisionWrite`) входят в те же 30, а не
   добавляются сверх CSV. Re-run точки 11 (`BeforeCurrentSwap`) на
   `trial(G, attempt=0), current=old` объявлен как `SafeMode(CrashLoop, 2)`; его строки
   используют тот же ключ `point=BeforeCurrentSwap`, поэтому строк `31 × N`, а
   гейт требует `2N` для этого ключа.

2. **§8.1a/§11 `host_adapter_vectors` в `crates/fastform-store/tests/` против §1.1 «store
   не парсит lock».** В store появляется `src/host_adapter.rs` — чистая грамматика
   `&str → PluginId/PrefixVersion` и `&str → fastform_api::InterfaceRef` без файлов, TOML и
   разрешения зависимостей. Store по-прежнему не читает `config.toml`/`lock.toml` и не
   зависит от compose. Хост вызывает ту же функцию; conformance-тест доказывает сквозной путь.
3. **Sticky-список §4.2 шаг 5 против §5.1.** §4.2 перечисляет четыре причины без
   `QuarantineConflict`, §5.1 добавляет её. Действует полный список §5.1: `CrashLoop`,
   `CorruptBootMarker`, `CorruptJournal`, `CorruptQuarantine`, `QuarantineConflict`.
   Fail-closed важнее краткости перечисления.
4. **`InterfaceRef` (v2.1).** `design/47 §1.2` больше не вводит store-owned тип: используется
   замороженный `fastform_api::InterfaceRef { name, version: u16 }`
   (`crates/fastform-api/src/version.rs:159`). Store не заводит двойника; v2-коллизия
   закрыта спекой (B-R1).
5. **`static_rust_non_bundled_rejected` в §10.5 назван один раз.** Один тест, один запуск;
   дубликат из ранней прозы удалён.
6. **Точки 10/11 и `BeforeCurrentSwap`.** v2.1 фиксирует: точка 10 — `AfterTrialWrite`,
   точка 11 — `BeforeCurrentSwap`; re-run на `trial(G, attempt=0), current=old` убивает
   recovery-boot после записи `attempt=1` и до swap, второй recovery-boot возвращает
   `SafeMode(CrashLoop, 2)`, `current` не меняется. Это ожидание объявлено в CSV.
7. **`mise run store-tests` как producer CSV (§10.6) и как чистый nextest (§10.7).** Задача
   остаётся точкой входа; после nextest она вызывает `xtask store-tests-csv`, который
   читает JUnit/JSON-вывод прогона и пишет `reports/store/tests_<target>.csv`. Гейт не
   ослабляется: CSV обязан содержать строку на suite.
8. **Сигнатуры действий v2.1.** `commit` возвращает `Activation`; `quarantine`/`release`
   принимают `Option<&GenerationSpec>` и возвращают `ActionOutcome`; `disable_third_party`
   принимает `Option<&GenerationSpec>`. `rollback_plan` тоже принимает
   `Option<&GenerationSpec>`. План следует v2.1+; v2-сигнатуры не реализуются.
9. **Приложение E (v2.2).** F3: fallback `last_good` применяет текущий quarantine и при
   конфликте возвращает `QuarantineConflict`, а не `Normal`. F6: `RollbackPlan.quarantine_hash`,
   stale — `Conflict`. F8: `open` replay-ит durable journal до возврата хосту. F10:
   trial-конфликт только для `required`-плагинов, optional → `skipped`. F13: дубликат
   записей `quarantine.json` — corrupt. F4: auto-quarantine в `abort` только для
   `source != Builtin`, trial сохраняется как evidence. Реализация — Tasks 4, 6, 7, 9, 10, 14.
10. **R1/R2/U1 (v2.2).** Любой `ActionOutcome.activation` проходит проверку карантина;
    `release` во время Trial не меняет trial/current (`trial_cancelled=false`);
    `rollback_plan` отказывает при неполном инвентаре (`IncompleteInventory`); union
    сохраняет ручной Builtin-карантин. Реализация — Tasks 7, 9, 10, 14.

### Решения, которые остаются за человеком (`design/47 §12.3`)

План может идти с документированными дефолтами, но соответствующие задачи не закрываются
без явного подтверждения. Это не «блокер до Task 1», а условие приёмки M3.

| # | Решение | Задачи | Дефолт плана |
|---|---|---|---|
| 1 | P4: откат восстанавливает `config.toml`/`lock.toml`; расширенный текст подтверждения | 9 | текст §6.1 дословно |
| 2 | P6: `StoreError` живёт с `store.*` кодами и явным отображением в `ErrorCode` до C ABI (M4) | 1 | mapping §1.4 |
| 3 | Ключи: `~/.config/fastform/dev/minisign.key` (0600, создаёт человек), публичные — `state/trust/keys/`; кто ставит ключ (TOFU) | 5 | фикстуры `dev.pub`/`plugin.minisig`; приватный ключ не в repo |
| 4 | `BundleInventory` — host-provided trust anchor; T0 — descriptor tree без кода; safe mode активирует только `Builtin` | 3, 5, 8 | формы §1.2/§9.1 |
| 5 | Safe cuts: `write_lock`, rate limiting, multi-profile GC, post-commit streak, `wit_hash`, сеть/индекс, `--purge`/GC данных, API pins | 11, 16 | `Unsupported`/вне M3, Приложение C |
| 6 | M3 — ровно один профиль `default` | 4, 6 | `ProfileName` + проверка |
| 7 | P9: файл подписи исключён из `tree_hash`; правило §3.3 | 2 | `tree_hash(root, exclude)` |
| 8 | P12: lock-проекция включает `[permissions]` и `optional_dependencies` | 3, 13 | §9.6 дословно |

## Global Constraints

- **Границы.** `store → api` только; normal-зависимости не содержат `fastform-compose`,
  `fastform-core`, `fastform-render`, `fastform-ffi`, `fastform-wasm`, `fastform-plugin-*`.
  Проверка: `xtask verify --only imports`, `cargo tree -p fastform-store -e normal`.
- **`std`, `#![forbid(unsafe_code)]`, `[lints] workspace = true`.** `cfg(target_*)`
  разрешён только в store (`design/47 §11`), не в api/math.
- **Запрещённые API.** В `src/` нет `println!`/`eprintln!`/`std::process::Command`;
  crash-бинарь пишет через `std::io::Write`. Процессы запускает только тест-драйвер
  conformance. Проверка: `verify --only forbidden_api`.
- **Детерминизм.** `BTreeMap`/`Vec`, не `HashMap`/`HashSet`; порядок обхода и сортировки
  задан §3.2/§3.4. Все решения и грации — `*_unix: u64`; RFC 3339 только для рендера.
- **Лимиты — контракт** (§2.3): сжатый артефакт 64 MiB, распакованный 1 GiB, 10 000
  записей, файл 256 MiB, ratio 100:1, zstd window 8 MiB, путь 4096 Б, компонент 255 Б,
  `config.toml` 1 MiB, `lock.toml` 4 MiB, `generation.toml` 1 MiB, `boot.json` 64 KiB,
  прочие state-файлы 1 MiB, 4096 плагинов, по 256 interfaces/capabilities, detail 512 Б.
  Проверка до выделения памяти; `read_to_end` архива/члена запрещён.
- **Durability.** M3 доказывает process-crash (SIGKILL) consistency, не power-loss.
  `File::sync_all` — это `fsync(2)`, не `F_FULLFSYNC`. Атомарная замена: temp в том же
  каталоге → `sync_all` файла → `rename` → `sync_all` каталога; отсутствие directory-fsync
  даёт warning `store.dir_fsync`, не тишину. Отдельного `store-power-loss` гейта нет.
- **Crash-harness.** Feature `crash-harness` не default; `SignaturePolicy::AcceptAll` и
  `fixtures::seed` существуют только под `cfg(any(test, feature = "crash-harness"))`;
  бинарь `fastform-store-crash` — `required-features = ["crash-harness"]`.
- **Тридцать точек × 100.** `mise run store-kill9`; `KILL9_ITERATIONS=100` по
  умолчанию, `KILL9_POINTS` — подмножество для отладки. Каждая точка принадлежит ровно
  одной операции, `failpoint::hit` вызывается один раз; операции — `install`, `boot`,
  `commit`, `abort`, `rollback`, `release`, `quarantine`, `gc`, `disable`.
- **Числа только из CSV.** `reports/store/kill9_<target>.csv` (30 × N обычных строк плюс
  N строк повторного прогона точки `BeforeCurrentSwap`: `31 × N` строк, 30 ключей),
  `reports/store/boot_verify_<target>.csv`, `reports/store/tests_<target>.csv`. Любое число
  в `plan/milestones/M3.md` обязано разрешаться в существующую строку; гейт
  `plan_m3_numbers_cite_existing_csv`.
- **Тесты.** Inline-модули или `crates/fastform-store/tests/*.rs`; корневого `tests/` нет.
  Каждый новый тест — в `.config/test-manifest.toml` тем же коммитом. Правка теста после
  ревью — отдельный `test-change`. Red-фаза: `xtask red-check`; ослабление тестов —
  `xtask test-diff-guard`.
- **Один коммит на задачу**, сообщение одной строкой по-русски + трейлер
  `Co-Authored-By: Claude Code <noreply@anthropic.com>`. Документы и отчёты — по-русски;
  код, комментарии, идентификаторы — по-английски.
- **Защищённые пути.** `xtask/**`, `mise.toml`, `.config/tool-versions.toml`,
  `.config/test-manifest.toml` — policy/tooling. Task 0 и Task 15 фиксируют изменение в
  отчёте; при появлении remote нужна метка `policy-change`. Гейт не ослабляется.
- **Нет DB.** Состояние — файлы (§2.1); SQL/миграций нет, `erDiagram` не применим.
- **Не трогать.** `design/44`, `design/47`, `xtask/src/checks/imports.rs`, M2-golden.

### Test seams (обязательное правило)

`crates/fastform-store/tests/*` — отдельный крейт и **не видит** `pub(crate)`. Поэтому:

- интеграционные тесты работают только через публичный API §1.3 и читают/пишут
  документированные JSON-файлы (`boot.json`, `quarantine.json`, `pending-change.json`,
  `generation.toml`) локальными serde-структурами в `tests/support.rs`; публичная
  поверхность не расширяется;
- тесты, которым нужны `BootMarker`, `Trial`, `SafeModeRecord`, `PendingChange`,
  `ChangePhase`, `FailPoint::ALL`, живут inline в `src/<module>.rs` под `#[cfg(test)]`,
  а не в `tests/`;
- `FailPoint` и `seed` доступны тестам через feature `crash-harness` или inline-модуль;
  integration-тесты conformance используют только бинарь и CSV.
Это правило применяется ко всем задачам; в Files задач 6–12 integration-тесты означают
`tests/*` с локальными JSON-хелперами, а внутренние — inline.

## Agent vs human

| Работа | Кто |
|---|---|
| Код, фикстуры, локальные тесты, `mise run store-*`, отчёты, test-manifest | агент |
| `kill -9` 30 точек (31N строк) на локальном macOS | агент |
| Ключ `minisign -G` в `~/.config/fastform/dev/`, установка публичного ключа в trust store | человек |
| Подтверждение §12.3 (8 пунктов) и подпись M3 | человек |
| Ревью insta-snapshot `golden_boot_report_safe_mode` | человек в PR |
| Политика: `NEW_CRATES`, `mise.toml`, `tool-versions`, `public-api` | агент меняет, человек подтверждает в отчёте/PR |
| Power-loss, iOS, Windows, сеть/индекс | вне M3 |

## File structure

```text
crates/fastform-store/
  Cargo.toml                     # fastform-api + внешние §1.1; feature crash-harness
  src/lib.rs                     # Store, re-exports, #![forbid(unsafe_code)]
  src/error.rs                   # StoreError, StoreWarning, SignatureFault, mapping
  src/hash.rs                    # Hash, домены, artifact/bytes/tree/target/quarantine
  src/id.rs                      # GenerationId, ProfileName
  src/manifest.rs                # GenerationManifest, GenerationPlugin, Reason, TOML
  src/host_adapter.rs            # чистая грамматика id@v / ns:name@v (§8.1a)
  src/boot.rs                    # BootMarker, Trial, BootReport, Activation, SafeMode
  src/pointer.rs                 # current/last-good, atomic replace, reconcile
  src/atomic.rs                  # write_atomic, write_atomic_with, fsync, failpoints
  src/tree.rs                    # обход, канон, TreeEntry, извлечение tar, запреты
  src/archive.rs                 # raw tar header checks, bounds, counting writer
  src/safepath.rs                # SafeRelPath
  src/install.rs                 # install_artifact, publish tree/artifact, identities
  src/signature.rs               # TrustStore, minisign verify, SignaturePolicy
  src/quarantine.rs              # quarantine.json, release, key (id, version)
  src/safe_mode.rs               # durable record, disable_third_party, diagnostics
  src/journal.rs                 # pending-change.json, rollback/journal phases
  src/gc.rs                      # keep, reachability, fail-closed, trash
  src/data.rs                    # data dirs; M3 не удаляет
  src/clock.rs                   # Clock, SystemClock, FixedClock
  src/limits.rs                  # все лимиты §2.3
  src/failpoint.rs               # FailPoint, hit (cfg crash-harness)
  src/fixtures.rs                # seed (cfg test/crash-harness)
  src/bin/fastform-store-crash.rs
  tests/boot.rs, corrupt.rs, gc.rs, identity.rs, signature.rs, path.rs, report.rs,
        properties.rs, fresh_root.rs, locking.rs, host_adapter.rs
  tests/fixtures/{dev.pub,plugin.minisig,plugin.tar.zst,...}

crates/fastform-conformance/tests/
  kill9.rs                       # драйвер 30 точек, 31N строк
  boot_verify.rs                 # p50/p95/p99, #[ignore]
  host_adapter.rs                # lock-fixture → TargetSet e2e

contracts/fixtures/store/
  capability_projection.tsv      # общий вход compose и store (§9.6)
  safe_rel_path.tsv              # общий accept/reject (§9.3)
  host_adapter.tsv               # грамматика id@v / ns:name@v (§8.1a)

reports/store/
  kill9_<target>.csv, boot_verify_<target>.csv, tests_<target>.csv
```

## Review Focus (pre-mortem)

Пять классов отказа, на которых M3 вероятнее всего разойдётся со спекой. Каждый закреплён
именованным тестом конкретной задачи; без него задача не принимается.

| # | Класс | Как ломается | Где пойман |
|---|---|---|---|
| 1 | Двойная durable-запись без порядка | `trial` записан до `current`, recovery видит trial на orphan; или swap без `fsync` каталога, и kill оставляет старое значение | Task 4 `atomic_write_orders_fsync_before_rename_and_parent_after`; Task 7 `trial_recovery_repairs_current_and_returns_attempt_plus_one`; Task 14 точки 10–12 |
| 2 | Cache miss принят за structural failure | отсутствие `store/trees` помечает поколение broken, и переустановка артефакта не возвращает его | Task 6 `missing_tree_reextracts_from_artifact`, `partial_tree_with_valid_artifact_reextracts_and_activates`, `missing_store_reinstall_artifact_reactivates_same_generation` |
| 3 | Quarantine обойдён recovery/rollback | trial recovery активирует поколение, созданное до `disable_third_party`; rollback возвращает quarantined-плагин | Task 7 `trial_recovery_applies_current_quarantine`; Task 9 `rollback_requires_release_for_quarantined_plugin`, `disable_then_rollback_keeps_third_party_disabled`; Task 10 `corrupt_quarantine_release_one_keeps_others_quarantined` |
| 4 | Указатель/счётчик сброшен повтором | повторный `abort(Normal)` пишет `attempt=0`, crash loop никогда не достигает safe mode; `commit` принимает устаревший токен | Task 7 `abort_normal_twice_does_not_reset_counter`, `abort_twice_same_attempt_is_noop`, `two_in_process_failures_reach_safe_mode` |
| 5 | Граница `store → api` протекла | в store появляется `compose`/`core`, crash-harness тянет реестр плагинов | Task 1/15 `xtask verify --only imports`; Task 15 `cargo tree -p fastform-store -e normal` + seeded `normal_dependencies_exclude_compose_and_plugins` |

## Pre-flight conflicts

| Пары задач | Общий файл/интерфейс | Producer → consumer | Разрешение |
|---|---|---|---|
| 1 → 2, 3, 4 | `src/hash.rs`, `src/id.rs`, `src/error.rs` | 1 → 2/3/4 | Task 1 закрывает `Hash`/`GenerationId`/`ProfileName`/`StoreError`; последующие только добавляют домены/функции, не меняя формы |
| 2 → 3, 5 | `src/safepath.rs`, `src/tree.rs`, `tree_hash` | 2 → 3/5 | Task 2 публикует `SafeRelPath` и `tree_hash(root, exclude)`; Task 3 использует их в манифесте, Task 5 — при установке |
| 2, 3 → 13 | `contracts/fixtures/store/*.tsv` | 2 (safe_rel_path), 3 (capability_projection), 13 (host_adapter) | Каждый файл создаётся своей задачей; Task 13 только добавляет `host_adapter.tsv` и потребителей. Файлы не переписываются |
| 1b → 4, 5, 6, 10 | `BundleInventory`/`BundleEntry`, `Activation`/`SafeMode`/`RecoveryKind`/`QuarantineEntry`/`RollbackReport` | 1b → 4–10 | Task 1b производит весь словарь; Tasks 3–12 только потребляют, не переопределяют |
| 3 → 4, 5, 6 | `GenerationSpec`/`TargetSet` | 3 → 4/5/6 | Task 3 фиксирует входной словарь; `Store::open` (Task 4) принимает готовый `BundleInventory` из 1b |
| 3, 4 → 5 | `src/manifest.rs`, `src/pointer.rs`, `src/atomic.rs` | 3/4 → 5 | Task 5 использует manifest-типы и atomic writer; поля не меняются |
| 5 → 6 | `tests/corrupt.rs`, `tests/identity.rs`, `tests/fixtures/` | 5 → 6 | Task 2 держит archive/bomb-тесты inline в `src/archive.rs`; Task 5 создаёт Store-level `tests/corrupt.rs` (signature/hash), Task 6 дописывает boot-кейсы; один писатель на задачу |
| 6 → 7 → 8 | `src/boot.rs` | 6 → 7 → 8 | Строго последовательно: Task 6 — обычный путь, Task 7 — trial/commit/abort, Task 8 — safe mode/report. Ветки `src/boot.rs` не делятся между worktree |
| 8 ↔ 10 | `src/safe_mode.rs`, `src/quarantine.rs` | 8 → 10 | Task 10 расширяет `disable_third_party`, созданный в Task 8; не параллельно |
| 9 ↔ 10 | `src/journal.rs`, `PendingChange.kind` | 9 → 10 | Task 9 вводит журнал и `rollback`; Task 10 добавляет `release`/`disable_third_party`-фазы и payload. Схема журнала расширяется аддитивно |
| 11 → 14 | `src/gc.rs`, `src/failpoint.rs` | 11 → 14 | Task 14 вставляет `failpoint::hit` в готовые точки; Task 11 не пишет failpoints |
| 12 ↔ 9–11 | `src/safe_mode.rs` (diagnostics по §11) | 10 → 12 | Diagnostics пишется после Task 10; `export_diagnostics` только читает |
| 5, 6 → 14 | `src/fixtures.rs`, `tests/fixtures/plugin.tar.zst` | 5/6 → 14 | Seed использует фикстуры Task 5; Task 14 не меняет формат |
| 1–14 → 15 | `.config/test-manifest.toml`, `xtask`, `mise.toml` | все → 15 | Task 15 — единственный финальный генератор манифеста/CSV-обвязки; до него каждый коммит генерирует свой diff |
| 15 → 16 | `plan/milestones/M3.md`, `tasks/T-0020…` | 15 → 16 | Task 16 только упаковывает; кода не меняет |
| все → 14 | файлы с точками падения (`atomic`, `install`, `boot`, `journal`, `gc`) | все → 14 | Task 14 — последний интеграционный коммит перед гейтами; он не переписывает логику, только вставляет `hit` и драйвер |
| 1 → 2/3/4/5 | `Cargo.toml` зависимости | 1 → далее | Зависимость добавляется первой задачей, которая её использует (`cargo shear` не терпит неиспользуемых). Итоговый `Cargo.toml` = §1.1 |

---

### Task 0: контур M3, red-база и задачи mise

**Files:**
- Modify: `xtask/src/manifest.rs` (`NEW_CRATES` + `fastform-store`)
- Modify: `xtask/tests/test_manifest.rs` (seeded greenfield/negative cases)
- Modify: `crates/fastform-conformance/Cargo.toml` (dev-deps store и compose)
- Modify: `mise.toml` (`store-tests`, `store-tests-csv`, `store-kill9`, `store-boot-verify`)
- Modify: `.config/test-manifest.toml` (через `xtask test-manifest generate`)

**Interfaces:**
- Consumes: `xtask::manifest::{NEW_CRATES, GREENFIELD_BASE, TOOLING_TEST_DIRS}`.
- Produces: `fastform-store` — валидный greenfield-крейт для red-check; три задачи mise;
  dev-рёбра `fastform-conformance → fastform-store`, `fastform-conformance → fastform-compose`.

- [ ] **Step 1: Write the failing tests**

```rust
// xtask/tests/test_manifest.rs
#[test]
fn m3_store_is_greenfield_but_an_unknown_crate_is_not() {
    let manifest = fixture("fastform-store", "tests/boot.rs");
    assert!(manifest.accepts_greenfield());
    let other = fixture("fastform-unknown", "tests/boot.rs");
    assert!(!other.accepts_greenfield());
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test test_manifest m3_store_is_greenfield`
Expected: FAIL — `assertion failed: !manifest.accepts_greenfield()` / `NEW_CRATES` не содержит store.

- [ ] **Step 3: Implement**

Добавить `"fastform-store"` в `NEW_CRATES`; не менять `GREENFIELD_BASE = 5281b19`.
Добавить dev-deps в conformance. В `mise.toml`:

```toml
[tasks.store-tests]
run = "cargo nextest run --locked -p fastform-store && cargo run -q -p xtask -- store-tests-csv"

[tasks.store-kill9]
run = "cargo test --locked -p fastform-conformance --test kill9 --release -- --nocapture"

[tasks.store-boot-verify]
run = "cargo test --locked -p fastform-conformance --test boot_verify --release -- --ignored --nocapture"
```

`KILL9_ITERATIONS` читается драйвером, по умолчанию 100. `store-tests-csv` — новая
подкоманда `xtask` (Task 15 доводит формат CSV; в Task 0 достаточно скелета, который
падает с понятной ошибкой, пока нет прогона).

- [ ] **Step 4: Verify**

Run: `cargo test -p xtask --test test_manifest` → PASS.
Run: `cargo run -q -p xtask -- verify --only test_manifest` → ok.
Run: `cargo run -q -p xtask -- verify --only imports` → ok (store ещё нет; ребро не нужно).
Run: `cargo run -q -p xtask -- tasks check` → ok.

- [ ] **Step 5: Commit**

```bash
git add xtask crates/fastform-conformance/Cargo.toml mise.toml .config/test-manifest.toml
git commit -m "infra(m3): контур store, red-база и задачи crash-harness" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** изменение защищённого `xtask`/`mise.toml`; откат — revert коммита.
Секретов и данных нет. При появлении remote — метка `policy-change`.

---

### Task 1: скелет крейта, `StoreError`, идентификаторы и `Hash`

**Files:**
- Create: `crates/fastform-store/Cargo.toml`, `src/lib.rs`, `src/error.rs`, `src/id.rs`,
  `src/hash.rs`, `src/clock.rs`, `src/limits.rs`
- Test: `crates/fastform-store/tests/ids.rs`, `tests/error.rs`, `tests/hash.rs`,
  `tests/properties.rs` (roundtrip-свойства)

**Interfaces:**
- Consumes: `fastform_api::ErrorCode` (замороженные 0–14), `fastform_api::{PluginId,
  PrefixVersion, InterfaceName, PluginRef}`.
- Produces (точно `design/47 §1.4–1.5`, `§3.1`):

```rust
pub const STORE_GEN_VERSION: u32 = 1;
pub const STORE_BOOT_VERSION: u32 = 1;
pub const STORE_SUPPORTED_MANIFEST_SCHEMA: u32 = 1;
/// Host API, который понимает store; тот же контракт, что `config.host_api`.
pub const SUPPORTED_HOST_API: u32 = 1;
pub const MAX_ATTEMPTS: u8 = 2;

pub const TREE_DOMAIN: &[u8] = b"fastform/tree/v1";
pub const TARGET_DOMAIN: &[u8] = b"fastform/target/v1";
pub const QUARANTINE_DOMAIN: &[u8] = b"fastform/quarantine/v1";
pub const SIGNATURE_DOMAIN: &[u8] = b"fastform/sig/v1";

pub struct Hash([u8; 32]);
impl Hash {
    pub fn from_bytes(bytes: [u8; 32]) -> Self;
    pub fn as_bytes(&self) -> &[u8; 32];
}
impl core::str::FromStr for Hash { type Err = HashParseError; }
impl core::fmt::Display for Hash { /* blake3:<64 lowercase hex> */ }

pub struct GenerationId(u32);
impl GenerationId {
    pub fn new(value: u32) -> Result<Self, StoreError>; // 1..=999_999
    pub fn get(self) -> u32;
}
pub struct ProfileName(/* [a-z0-9][a-z0-9-]{0,31} */);
impl ProfileName { pub fn new(value: &str) -> Result<Self, StoreError>; }

pub fn artifact_hash(bytes: &[u8]) -> Hash;   // raw BLAKE3, без домена
pub fn bytes_hash(bytes: &[u8]) -> Hash;      // raw BLAKE3 для снимков config/lock

pub enum StoreError { /* все варианты §1.4 дословно, включая RollbackPlanStale */ }
impl StoreError {
    pub fn store_code(&self) -> &'static str;
    pub fn error_code(&self) -> fastform_api::ErrorCode;
    pub fn i18n_key(&self) -> &'static str;
}
impl core::fmt::Display for StoreError { /* detail <= 512 байт */ }
impl std::error::Error for StoreError {}

pub trait Clock: Send + Sync { fn now_unix(&self) -> u64; fn now_rfc3339(&self) -> String; }
pub struct SystemClock;
pub struct FixedClock { /* unix seconds, сдвигаемый тестом */ }
```

- [ ] **Step 1: Write the failing tests**

```rust
// tests/ids.rs
#[test]
fn generation_id_accepts_one_through_999999_and_formats_six_digits() {
    assert_eq!(GenerationId::new(1).unwrap().to_string(), "000001");
    assert_eq!(GenerationId::new(999_999).unwrap().to_string(), "999999");
    assert_eq!(GenerationId::new(0), Err(StoreError::InvalidArgument { what: "generation_id" }));
    assert_eq!(GenerationId::new(1_000_000), Err(StoreError::InvalidArgument { what: "generation_id" }));
}

#[test]
fn profile_name_grammar_is_exact() {
    assert!(ProfileName::new("default").is_ok());
    assert!(ProfileName::new("a").is_ok());
    assert!(ProfileName::new("default-2").is_ok());
    for bad in ["", "Default", "-default", "default_", "../default"] {
        assert!(ProfileName::new(bad).is_err(), "{bad}");
    }
    assert!(ProfileName::new(&"a".repeat(33)).is_err());
}

#[test]
fn profile_plugin_version_traversal_rejected() {
    assert_eq!(ProfileName::new("../default"), Err(StoreError::PathEscape { path: "profile" }));
    assert!(fastform_api::PluginId::new("../core").is_none()); // api-тип уже строг
}
```

```rust
// tests/error.rs
#[test]
fn store_error_maps_every_variant_to_a_frozen_error_code() {
    for error in StoreError::all_variants() {
        let code = error.error_code();
        assert!(fastform_api::ErrorCode::ALL.contains(&code), "{error:?}");
        assert!(error.store_code().starts_with("store."));
        assert_eq!(error.i18n_key(), format!("error.{}", error.store_code()));
    }
}

#[test]
fn store_codes_and_i18n_keys_are_unique() {
    let mut seen = std::collections::BTreeSet::new();
    for error in StoreError::all_variants() {
        assert!(seen.insert(error.store_code()), "duplicate {}", error.store_code());
    }
}
```

```rust
// tests/hash.rs
#[test]
fn hash_parses_exactly_blake3_lowercase_hex() {
    let text = format!("blake3:{}", "ab".repeat(32));
    let hash: Hash = text.parse().unwrap();
    assert_eq!(hash.to_string(), text);
    for bad in ["blake3:", "BLAKE3:abcd", "blake3:ABCD", "blake3:abc", "blake3:zz"] {
        assert!(bad.parse::<Hash>().is_err(), "{bad}");
    }
}

#[test]
fn artifact_hash_is_raw_blake3_and_bytes_hash_matches_it() {
    assert_eq!(artifact_hash(b"x"), bytes_hash(b"x"));
    assert_eq!(artifact_hash(b"x").as_bytes(), blake3::hash(b"x").as_bytes());
}
```

Дополнительно property-тесты: `Hash`/`GenerationId` roundtrip, `Hash` reject non-hex,
`ProfileName` roundtrip. `StoreError::all_variants()` — `#[cfg(test)]` конструктор,
перебирающий все варианты; production-поверхность не растёт.

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test ids`
Expected: FAIL — `package ID specification 'fastform-store' did not match any packages` /
`cannot find type GenerationId`.

Run: `cargo test -p fastform-store --test error`
Expected: FAIL — `no function or associated item named 'all_variants'`.

- [ ] **Step 3: Implement**

`Cargo.toml`: `fastform-api` path-dep; `blake3 = { version = "1.8", default-features = false }`;
dev `proptest = { version = "1", default-features = false, features = ["std"] }`;
`[lints] workspace = true`; `#![forbid(unsafe_code)]`. Остальные зависимости §1.1
добавляются задачами 2/3/5, которые первыми их используют (`cargo shear`).
`error.rs` — `Display`/`Error` вручную, detail обрезается до 512 байт; `error_code` —
exhaustive match по таблице §1.4; `id.rs` — строгий `FromStr` и два serde-представления
(целое для `generation.toml`, шесть ASCII-цифр для pointer — serde-модули появятся в
Task 3/4, здесь только типы). `hash.rs` — `Hash`, домены, `artifact_hash`, `bytes_hash`.
`limits.rs` — константы §2.3. `clock.rs` — `Clock`, `SystemClock`, `FixedClock`.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok (`store → api`).
Run: `cargo run -q -p xtask -- verify --only forbidden_api` → ok.
Run: `cargo run -q -p xtask -- verify --only unsafe` → ok.
Run: `cargo run -q -p xtask -- verify --only features` → ok (default features не включены).
Run: `cargo run -q -p xtask -- test-manifest check` → ok (записи сгенерированы).

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store .config/test-manifest.toml
git commit -m "feat(m3): скелет fastform-store, коды ошибок, id и Hash" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** неверный mapping — ошибка вызывающего, не данных; revert коммита.
Формат `Hash`/`GenerationId` ещё не записан на диск ни одним production-процессом.

---

### Task 1b: общий словарь отчёта, карантина и bundle

Закрывает C1: все типы, которые используют `Store::open`/`boot`, существуют до первого
потребителя. Продуктовая логика не добавляется — только формы и `serde`.

**Files:**
- Create: `src/report.rs` (`Activation`, `SafeMode`, `SafeModeReason`, `SafeAction`,
  `AvailableAction`, `Recovery`, `RecoveryKind`, `FailureRecord`, `SkippedPlugin`,
  `DisabledPlugin`, `QuarantineEntry`, `QuarantineReason`, `RollbackReport`)
- Create: `src/bundle.rs` (`BundleEntry`, `BundleInventory` с `new/empty/get`)
- Create: `tests/support.rs` — локальные serde-структуры и хелперы для integration-тестов:
  `read_boot_marker_json`/`read_quarantine_json`/`read_journal_json`/
  `write_partial_journal`/`write_partial_journal_with_current`/`trial_attempt_json`/
  `trial_evidence_json`, локальные `ChangePhase`/`SafeModeSource`.
  `write_partial_journal_with_current` пишет `trial_cancelled=true`, `current_after` из
  аргумента и полный `quarantine_after` (для kind `quarantine` — текущий набор плюс
  запись). Они **не** используют `pub(crate)` и не
  расширяют публичный API; имена `read_boot_marker`/`read_quarantine` в тестах — это
  эти локальные функции.
- Modify: `src/lib.rs` (re-exports)

**Interfaces (produced):**

```rust
pub enum Activation { FirstRun, Normal { generation: GenerationId },
  Trial { generation: GenerationId, attempt: u8, max_attempts: u8, token: TrialToken },
  Retry { generation: GenerationId, attempt: u8, max_attempts: u8, token: RetryToken },
  SafeMode(SafeMode) }
// SafeModeReason живёт в `src/error.rs` (Task 1), потому что её использует StoreError;
// Task 1b её re-export-ит и НЕ переопределяет.
pub use crate::error::SafeModeReason;
pub struct SafeMode { reason, failed_generation, last_good, disabled, attempts,
  available_actions }
pub enum RecoveryKind { TrialRetried, TrialExpired, FellBackToLastGood, BrokenGeneration,
  LastGoodDemoted, CorruptBootMarker, PointerReconciled, QuarantineApplied,
  StagingCleaned, UncommittedCurrent, SafeModeReconfigured, ArtifactFallback,
  JournalCompleted, LitterCleaned }
pub struct QuarantineEntry { id, version, reason, first_seen_at_unix, failures }
pub enum QuarantineReason { ActivationFailed, HealthFailed, UserSafeMode, Manual }
pub struct FailureRecord { code, plugin, generation, attempts, detail, at_unix, at }
pub(crate) struct SafeModeRecord { reason: SafeModeReason, since_unix: u64,
  source: SafeModeSource, failed_identity: Option<GenerationIdentity>, attempts: u8 }
pub(crate) enum SafeModeSource { Automatic, Explicit, Journal }
pub struct SkippedPlugin { plugin: PluginRef, reason: SkipReason }
pub enum SkipReason { Unavailable, Quarantined, DependencyDisabled, Declarative, NotInBundle }
pub struct DisabledPlugin { id: PluginId, version: PrefixVersion, reason: DisabledReason }
pub enum DisabledReason { NotBundled, Quarantined, ConfigInvalid, NoArtifact,
  DependencyDisabled }
pub struct RollbackReport { from, to, config_changed, downgraded, restored }
pub struct BundleEntry { version, api_level, tree_hash, artifact_hash }
pub struct BundleInventory(/* BTreeMap<PluginId, BundleEntry> */);
impl BundleInventory { pub fn new(...); pub fn empty(); pub fn get(&self, id) -> Option<&BundleEntry>; }
```

- [ ] **Step 1: Write failing tests** — TOML/JSON roundtrip каждого enum, `BundleInventory`
  `new/empty/get`, `Activation` serde (токены помечены `#[serde(skip)]` и не пишутся).
- [ ] **Step 2: Run and verify failure** — `cargo test -p fastform-store --lib report`.
- [ ] **Step 3: Implement** — формы дословно из `design/47 §1.3/§5.4`; `BootReport` остаётся
  в Task 6, но использует эти типы.
- [ ] **Step 4: Verify** — `cargo test -p fastform-store --lib report` → PASS;
  `xtask verify --only public-api` не находит лишних `pub`.
- [ ] **Step 5: Commit** — `feat(m3): словарь отчёта, карантина и bundle`.

**Acceptance:** `cargo test -p fastform-store --lib report` зелёный; ни один тип из этого
списка не определяется повторно в Tasks 3–12.

---

### Task 2: каноническое дерево, `tree_hash`, архив, `SafeRelPath`, общие фикстуры

**Files:**
- Create: `src/tree.rs`, `src/archive.rs`, `src/safepath.rs`
- Create: `contracts/fixtures/store/safe_rel_path.tsv`
- Create: `tests/path.rs` (public SafeRelPath/tree_hash); archive/bomb-тесты — inline в `src/archive.rs`
- Create: `tests/fixtures/` (tar/zstd бомбы, symlink/hardlink/PAX/case-фикстуры)
- Modify: `src/hash.rs` (`TREE_DOMAIN`, `tree_hash`), `src/lib.rs` (re-exports)
- Modify: `Cargo.toml` (`tar`, `ruzstd`, dev `tempfile`)

**Interfaces:**
- Consumes: `Hash`, `StoreError`, `limits`.
- Produces (`design/47 §3.1–3.2`, `§9.3–9.4`):

```rust
pub struct SafeRelPath(/* validated components */);
impl SafeRelPath {
    pub fn parse(value: &str) -> Result<Self, StoreError>;
    pub fn as_str(&self) -> &str;
}

pub fn tree_hash(root: &Path, exclude: Option<&SafeRelPath>) -> Result<Hash, StoreError>;

pub(crate) fn extract_archive(
    reader: impl std::io::Read,
    dest: &Path,
    limits: &Limits,
) -> Result<ExtractedTree, StoreError>;

pub(crate) struct ExtractedTree { pub entries: usize, pub bytes: u64 }
```

Правила: обход `symlink_metadata`, без следования симлинкам; сортировка по байтам `rel`;
`kind ∈ {'d','f'}`, mode 0755/0644, длина пути/компонента, case/NFC-NFD-коллизии; tar raw
header проверяется до нормализации; zstd window ≤ 8 MiB до декодирования; counting writer;
`read_to_end` запрещён. `tree_hash` исключает ровно один `exclude` (`[signature].file`).

- [ ] **Step 1: Write the failing tests**

```rust
// tests/path.rs
#[test]
fn safe_rel_path_vectors() {
    for row in read_tsv("contracts/fixtures/store/safe_rel_path.tsv") {
        let got = SafeRelPath::parse(&row.input);
        assert_eq!(got.is_ok(), row.accept, "{}", row.input);
        if let Ok(path) = got { assert_eq!(path.as_str(), row.normalized); }
    }
}

#[test]
fn manifest_path_escape_is_rejected() {
    for bad in ["../x", "/abs", "a/../../b", "a//b", "a\\b", "a\0b"] {
        assert!(SafeRelPath::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn symlink_in_archive_is_rejected() {
    let err = extract_fixture("symlink.tar.zst").unwrap_err();
    assert!(matches!(err, StoreError::InvalidArchive { .. }));
}

#[test]
fn hardlink_in_archive_is_rejected() {
    assert!(matches!(extract_fixture("hardlink.tar.zst").unwrap_err(),
                     StoreError::InvalidArchive { .. }));
}

#[test]
fn pax_xattr_in_archive_is_rejected() {
    assert!(matches!(extract_fixture("pax_xattr.tar.zst").unwrap_err(),
                     StoreError::InvalidArchive { .. }));
}

#[test]
fn case_collision_in_archive_is_rejected() {
    assert!(matches!(extract_fixture("case_collision.tar.zst").unwrap_err(),
                     StoreError::InvalidArchive { .. }));
}

#[test]
fn tree_hash_is_independent_of_walk_order_mtime_and_uid() {
    let a = fixture_tree_with_creation_order(&["z", "a", "m"]);
    let b = fixture_tree_with_creation_order(&["m", "z", "a"]);
    set_mtime_and_uid(&b, 42, 1000);
    assert_eq!(tree_hash(&a, None).unwrap(), tree_hash(&b, None).unwrap());
}

#[test]
fn truncated_tree_file_is_hash_mismatch() {
    let root = fixture_tree();
    let before = tree_hash(&root, None).unwrap();
    std::fs::write(root.join("asset.bin"), b"short").unwrap();
    assert_ne!(tree_hash(&root, None).unwrap(), before);
}

#[test]
fn tree_hash_invariant_to_signature_bytes() {
    let root = fixture_tree_with_signature();
    let exclude = SafeRelPath::parse("plugin.minisig").unwrap();
    let a = tree_hash(&root, Some(&exclude)).unwrap();
    std::fs::write(root.join("plugin.minisig"), b"other signature bytes").unwrap();
    assert_eq!(tree_hash(&root, Some(&exclude)).unwrap(), a);
}
```

```rust
// archive/bomb-тесты живут inline в `src/archive.rs`; Store-level `tests/corrupt.rs` создаётся в Task 5
#[test]
fn zstd_bomb_rejected() {
    assert!(matches!(extract_fixture("zstd_bomb.tar.zst").unwrap_err(),
                     StoreError::LimitExceeded { .. }));
}

#[test]
fn entry_count_limit() {
    assert!(matches!(extract_fixture("entry_count_10001.tar.zst").unwrap_err(),
                     StoreError::LimitExceeded { .. }));
}

#[test]
fn single_file_limit() {
    assert!(matches!(extract_fixture("single_file_256mib.tar.zst").unwrap_err(),
                     StoreError::LimitExceeded { .. }));
}

#[test]
fn compression_ratio_limit() {
    assert!(matches!(extract_fixture("ratio_101.tar.zst").unwrap_err(),
                     StoreError::LimitExceeded { .. }));
}

#[test]
fn zstd_window_limit() {
    assert!(matches!(extract_fixture("window_9mib.zst").unwrap_err(),
                     StoreError::InvalidArchive { .. }));
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test path`
Expected: FAIL — `cannot find function 'parse' for struct SafeRelPath` / `tree_hash`.

Run: `cargo test -p fastform-store --test corrupt`
Expected: FAIL — `cannot find function 'extract_fixture'`.

- [ ] **Step 3: Implement**

`Cargo.toml`: `tar = { version = "0.4", default-features = false }`,
`ruzstd = { version = "0.8", default-features = false }`,
dev `tempfile = { version = "3", default-features = false }`. `safepath.rs` — один парсер,
он же используется для `entry.path`, `[signature].file`, assets, путей параметров и
публичных аргументов; `tree.rs` — канон §3.2 дословно; `archive.rs` — raw header
проверки и counting writer §9.4. Фикстуры генерируются детерминированным скриптом
`tests/fixtures/make.py` (документирован в отчёте) и коммитятся как байты; приватного
ключа и сети нет. `safe_rel_path.tsv` — общий с compose; store-тест и compose-тест
(Task 13) читают один файл.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test path --test corrupt` → PASS.
Run: `PROPTEST_CASES=256 cargo nextest run -p fastform-store --test properties` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.
Run: `cargo run -q -p xtask -- verify --only forbidden_api` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store contracts/fixtures/store .config/test-manifest.toml
git commit -m "feat(m3): каноническое дерево, архив и SafeRelPath" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** ложное принятие архива — путь к traversal; тесты фиксируют каждую
запрещённую форму. Откат — revert; фикстуры не являются golden и не подписываются.

---

### Task 3: манифест поколения, identity, `target_set_hash`/`quarantine_hash`

**Files:**
- Create: `src/manifest.rs`, `src/host_adapter.rs`
- Create: `contracts/fixtures/store/capability_projection.tsv` (`host_adapter.tsv`
  создаёт Task 13 — грамматика адаптера)
- Modify: `src/hash.rs` (`target_set_hash`, `quarantine_hash`)
- Test: `tests/identity.rs`, `tests/host_adapter.rs`
- Modify: `Cargo.toml` (`cbor2`, `serde`, `toml`)

**Interfaces:**
- Consumes: `fastform_api::{PluginId, PrefixVersion, InterfaceName, PluginRef}`,
  `Hash`, `SafeRelPath`, `StoreError`.
- Produces (`design/47 §1.2`, `§3.4`, `§8.1a`, `§9.6`):

```rust
pub struct GenerationSpec {
    pub host_api: u32,
    pub config_hash: Hash,
    pub lock_hash: Hash,
    pub reason: Reason,
    pub target: TargetSet,
    pub snapshot: LockSnapshot,
}
impl GenerationSpec { pub fn validate(&self) -> Result<(), StoreError>; }

pub struct TargetSet(/* Vec<GenerationPlugin> */);
impl TargetSet {
    pub fn new(plugins: Vec<GenerationPlugin>) -> Result<Self, StoreError>;
    pub fn plugins(&self) -> &[GenerationPlugin];
}

pub struct GenerationPlugin {
    pub id: PluginId,
    pub version: PrefixVersion,
    pub source: SourceClass,
    pub tier_label: String,
    pub required: bool,
    pub enabled: bool,
    pub api_level: u32,
    pub artifact_hash: Hash,
    pub tree_hash: Hash,
    pub interfaces: Vec<fastform_api::InterfaceRef>, // frozen api type, version: u16
    pub capabilities: Vec<String>,
    pub dependencies: Vec<PluginRef>,
    pub optional_dependencies: Vec<PluginRef>,
    pub settings_hash: Hash,
}
impl GenerationPlugin { pub fn bundled(&self) -> bool; }

pub struct LockSnapshot { pub config_toml: Vec<u8>, pub lock_toml: Vec<u8> }
// InterfaceRef не определяется: используется fastform_api::InterfaceRef { name, version: u16 }.
pub enum SourceClass { Builtin, Local, File, Channel }

pub struct GenerationIdentity {
    pub config_hash: Hash,
    pub lock_hash: Hash,
    pub target_set_hash: Hash,
    pub quarantine_hash: Hash,
}

pub struct GenerationManifest {
    pub gen_version: u32,
    pub gen: GenerationId,
    pub parent_gen: Option<GenerationId>,
    pub created_at: String,
    pub host_api: u32,
    pub config_hash: Hash,
    pub lock_hash: Hash,
    pub config_bytes_hash: Hash,
    pub lock_bytes_hash: Hash,
    pub quarantine_hash: Hash,
    pub target_set_hash: Hash,
    pub reason: Reason,
    pub plugins: Vec<ManifestPlugin>,
}
pub struct ManifestPlugin { /* поля GenerationPlugin + */ pub signature_key_id: Option<String>,
                            pub signature_hash: Option<Hash> }

pub enum Reason { Boot, Lock, User { verb: UserVerb, plugin: PluginId } }
pub enum UserVerb { Enable, Disable, Settings }
pub enum TrialCause { Boot, Rollback { to: GenerationId } }

pub fn target_set_hash(plugins: &[GenerationPlugin]) -> Hash;
pub fn quarantine_hash(entries: &[QuarantineEntry]) -> Hash;

// host_adapter.rs — чистая грамматика §8.1a, без файлов и TOML
pub fn parse_plugin_ref(text: &str) -> Result<PluginRef, StoreError>;
pub fn parse_interface_ref(text: &str) -> Result<fastform_api::InterfaceRef, StoreError>;
```

`TargetSet::new` проверяет уникальность id, точные версии зависимостей и топосортировку,
optional-зависимости, ≤ 4096, нормализует set-like массивы (сортировка + запрет дублей).
`GenerationSpec::validate` требует `plugin.api_level == host_api` и
`host_api == SUPPORTED_HOST_API (1)`; чужой API — `Unsupported`. `Reason` сериализуется
строкой `boot|lock|user:{enable,disable,settings}:<id>`. `generation.toml` —
`deny_unknown_fields`, `gen == id`, `gen_version <= STORE_GEN_VERSION`.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/identity.rs
#[test]
fn target_set_hash_is_invariant_to_plugin_and_set_like_order() {
    let a = vec![plugin_a(), plugin_b()];
    let mut b = a.clone();
    b.reverse();
    b[0].interfaces.reverse();
    b[1].capabilities.reverse();
    assert_eq!(target_set_hash(&a), target_set_hash(&b));
}

#[test]
fn target_set_hash_changes_with_interface_version_and_quarantine() {
    let base = vec![plugin_a()];
    let mut changed = base.clone();
    changed[0].interfaces[0].version = 2; // frozen api type: u16
    assert_ne!(target_set_hash(&base), target_set_hash(&changed));
    assert_ne!(quarantine_hash(&[]), quarantine_hash(&[entry("com.example.a", "1.0.0")]));
}

#[test]
fn capability_projection_vectors() {
    for row in read_tsv("contracts/fixtures/store/capability_projection.tsv") {
        assert_eq!(project_capabilities(&row.toml), row.expected, "{}", row.name);
    }
}

#[test]
fn capability_false_omitted() { assert!(!project("document.history=false").contains("document.history")); }

#[test]
fn capability_empty_array_omitted() { assert!(!project("interop.other_plugin=[]").contains("interop")); }

#[test]
fn permission_escalation_detected() {
    let manifest = manifest_with("permissions.network=[\"a\"]");
    let spec = spec_with_capabilities(&[]);
    assert_eq!(validate_lock_against_manifest(&spec, &manifest),
               Err(StoreError::ManifestMismatch { field: "capabilities" }));
}

#[test]
fn manifest_schema_2_rejected() {
    assert!(matches!(parse_manifest("schema = 2").unwrap_err(), StoreError::FormatTooNew { .. }));
}

#[test]
fn manifest_schema_unknown_fields_within_schema_1() {
    assert!(parse_manifest("schema = 1\nfuture = true").is_ok());
}

#[test]
fn api_level_mismatch_rejected_by_store() {
    let spec = spec_with_api_level(2);
    assert!(matches!(spec.validate(), Err(StoreError::InvalidArgument { .. })));
}

#[test]
fn dependency_version_mismatch_rejected_by_store() {
    let mut set = target_set(&[plugin_a()]);
    set.plugins[0].dependencies = vec![plugin_ref("com.example.b", "2.0.0")];
    assert!(TargetSet::new(set.plugins).is_err());
}

#[test]
fn tampered_snapshot_bytes_are_rejected() {
    let manifest = generation_with_snapshot(b"config");
    assert_eq!(validate_snapshot(&manifest, b"config!", b"lock"),
               Err(StoreError::ManifestMismatch { field: "config_bytes_hash" }));
}

// historical_generation_loads перенесён в Task 4: он требует Store, которого в Task 3 ещё нет.
```

// host_adapter_vectors перенесён в Task 13: файл host_adapter.tsv создаётся там же.
// Task 3 проверяет только чистые parse_* функции inline-юнитами.

#[test]
fn interface_ref_u16_grammar() {
    let parsed = parse_interface_ref("fastform:brush@1").unwrap();
    assert_eq!(parsed.version, 1);
    assert_eq!(parsed.name.as_str(), "fastform:brush");
    assert!(parse_interface_ref("fastform:brush").is_err());
}

#[test]
fn interface_ref_prefix_version_rejected() {
    assert!(matches!(parse_interface_ref("fastform:brush@1.2.0"),
                     Err(StoreError::InvalidArgument { .. })));
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test identity`
Expected: FAIL — `cannot find type GenerationSpec` / `target_set_hash`.

Run: `cargo test -p fastform-store --test host_adapter`
Expected: FAIL — `cannot find function 'parse_plugin_ref'`.

- [ ] **Step 3: Implement**

`Cargo.toml`: `cbor2 = { version = "1.2", default-features = false, features = ["std"] }`,
`serde = { version = "1", default-features = false, features = ["derive", "std"] }`,
`toml = { version = "0.8", default-features = false, features = ["parse", "serde", "std"] }`.
`manifest.rs` — типы §1.2 и serde `generation.toml`; `BoundedManifest` — приватное
представление `plugin.toml` только с полями §9.6; `capability_projection` — обход
`[capabilities]` и `[permissions]` с префиксом `permissions.`, bool false/null/пустые
опускаются, непустые массивы сортируются, дубликат — `ManifestMismatch`.
`target_set_hash` — canonical CBOR preimage §3.4 через собственный map-builder
(encoded-key order, RFC 8949 §4.2.1), `artifact_hash`/`tier_label` не входят.
`quarantine_hash` — все записи, включая версии вне target set. `host_adapter.rs` —
чистая грамматика `id@x.y.z` → `PrefixVersion` и `ns:name@v` → `fastform_api::InterfaceRef`
с `u16`; `@1.2.0` для интерфейса — `InvalidArgument`, отсутствие `@` — тоже, не дефолт. `load_generation` — структурная проверка §4.6 без сравнения с живым профилем.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test identity --test host_adapter` → PASS.
Run: `PROPTEST_CASES=256 cargo nextest run -p fastform-store --test properties` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.
Run: `cargo run -q -p xtask -- verify --only features` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store contracts/fixtures/store .config/test-manifest.toml
git commit -m "feat(m3): манифест поколения, identity и грамматика адаптера" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** неверный canonical CBOR делает identity невоспроизводимой; property
и фикстуры ловят порядок. Откат — revert; `generation.toml` ещё не пишется production-кодом.

---

### Task 4: atomic writer, указатели, flock и очистка litter

**Files:**
- Create: `src/atomic.rs`, `src/pointer.rs`, `src/data.rs`
- Modify: `src/lib.rs` (`Store`, `open`, `open_with_clock`, `open_for_report`)
- Create: `tests/fresh_root.rs`, `tests/locking.rs`
- Modify: `Cargo.toml` (`serde_json`, dev `tempfile`)

**Interfaces:**
- Consumes: `Hash`, `GenerationId`, `ProfileName`, `BundleInventory`, `OpenOptions`, `Clock`.
- Produces (`design/47 §1.3`, `§2.4–2.5`, `§4.5`):

```rust
pub struct Store { /* root, profile, clock, lock_guard, read_only, ... */ }

impl Store {
    pub fn open(root: impl Into<PathBuf>, profile: ProfileName,
                bundle: BundleInventory, options: &OpenOptions) -> Result<Self, StoreError>;
    pub fn open_with_clock(root: impl Into<PathBuf>, profile: ProfileName,
                           bundle: BundleInventory, options: &OpenOptions,
                           clock: Arc<dyn Clock>) -> Result<Self, StoreError>;
    pub fn open_for_report(root: impl Into<PathBuf>, profile: ProfileName)
        -> Result<Self, StoreError>;
    pub fn data_dir(&self, id: &PluginId) -> Result<PathBuf, StoreError>;
}

pub struct OpenOptions { pub allow_local_sources: bool }

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError>;
pub(crate) fn write_atomic_with(writer: &mut impl Write, dest: &Path, bytes: &[u8])
    -> Result<(), StoreError>;
pub(crate) fn fsync_dir(dir: &Path) -> Result<(), StoreError>;

pub(crate) fn read_pointer(path: &Path) -> Result<Option<GenerationId>, StoreError>;
pub(crate) fn write_pointer(path: &Path, id: GenerationId) -> Result<(), StoreError>;
pub(crate) fn reconcile_pointers(
    profile: &Path,
    marker_last_good: Option<GenerationId>,
) -> Result<Vec<Recovery>, StoreError>;
```

`open` держит эксклюзивный `try_lock` на `store.lock` до `Drop`; `WouldBlock` →
`AlreadyOpen`. `open_for_report` не блокирует и все мутаторы возвращают `Unsupported`.
`open` создаёт только каталоги §2.5 и удаляет `.tmp-*`, `store/staging/*`, `store/trash/*`,
stray `*.tmp-*`; temp-имена содержат `<unix_nanos>-<pid>-<counter>`. Journal replay в `open`
(F8) добавляется Task 9, когда появляется `pending-change.json`: порядок «journal → хост»
фиксируется тестом `open_replays_journal_before_host_resolution`.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/fresh_root.rs
#[test]
fn open_creates_only_directories_and_cleans_litter() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("profiles/default/generations/.tmp-1-2-3")).unwrap();
    std::fs::create_dir_all(root.path().join("store/staging/old")).unwrap();
    let store = Store::open(root.path(), profile("default"), BundleInventory::empty(), &opts()).unwrap();
    assert!(root.path().join("store/trees").is_dir());
    assert!(!root.path().join("profiles/default/generations/.tmp-1-2-3").exists());
    assert!(!root.path().join("store/staging/old").exists());
    assert!(!root.path().join("profiles/default/current").exists()); // boot ещё не было
    assert!(root.path().join("data").is_dir());
    drop(store);
}

#[test]
fn state_dirs_mode_0700() {
    let root = opened_store_root();
    assert_eq!(mode(&root.join("profiles/default/state")) & 0o777, 0o700);
    assert_eq!(mode(&root.join("profiles/default/state/trust/keys")) & 0o777, 0o700);
    assert_eq!(mode(&root.join("data")) & 0o777, 0o700);
    // Файл 0600 проверяется в Task 12 через публичный export_diagnostics,
    // а не через std::fs::write, который не задаёт mode.
}

#[test]
fn historical_generation_loads() {
    let store = seeded_store();
    let manifest = store.load_generation(GenerationId::new(1).unwrap()).unwrap();
    assert_eq!(manifest.gen.get(), 1);
}

#[test]
fn generation_scan_six_digits_only() {
    let root = seeded_generations(&["000001", "000002", ".tmp-9-1-1", "3", "0000003"]);
    assert_eq!(scan_generation_ids(&root).unwrap(), vec![1, 2]);
}

#[test]
fn garbage_current_falls_back_to_last_good() {
    let root = seeded_profile_with(current: b"junk\n", last_good: b"000002\n", boot_last_good: 2);
    let store = Store::open(&root, profile("default"), BundleInventory::empty(), &opts()).unwrap();
    let recovered = store.reconcile_for_test().unwrap();
    assert!(recovered.iter().any(|r| r.kind == RecoveryKind::PointerReconciled));
    assert_eq!(store.current().unwrap(), Some(GenerationId::new(2).unwrap()));
}
```

```rust
// tests/locking.rs
#[test]
fn locking_second_open() {
    let root = tempfile::tempdir().unwrap();
    let _first = Store::open(root.path(), profile("default"), BundleInventory::empty(), &opts()).unwrap();
    assert!(matches!(Store::open(root.path(), profile("default"), BundleInventory::empty(), &opts()),
                     Err(StoreError::AlreadyOpen)));
}

// locking_two_processes живёт в `crates/fastform-conformance/tests/locking.rs`
// (store не получает dev-dependency на conformance; процесс запускает драйвер §11).
// Тест: child открывает store, parent получает AlreadyOpen, после kill parent открывает.

#[test]
fn atomic_write_orders_fsync_before_rename_and_parent_after() {
    // `pub(crate) trait AtomicDisk` — тестовый шов; публичного API не добавляет.
    // RecordingDisk фиксирует write_temp/sync_file/rename/sync_dir в порядке вызовов.
    let disk = RecordingDisk::default();
    write_atomic_on(&disk, &target, b"new").unwrap();
    assert_eq!(disk.ops(), ["write_temp", "sync_file", "rename", "sync_dir"]);
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
}

#[test]
fn short_write_never_replaces_target() {
    std::fs::write(&target, b"old").unwrap();
    let mut writer = FailingAfter::new(2);
    assert!(write_atomic_with(&mut writer, &target, b"new-value").is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    assert_no_temp_files(target.parent().unwrap());
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test fresh_root`
Expected: FAIL — `cannot find function 'open' for struct Store`.

Run: `cargo test -p fastform-store --test locking`
Expected: FAIL — `cannot find function 'write_atomic_with'`.

- [ ] **Step 3: Implement**

`Cargo.toml`: `serde_json = { version = "1", default-features = false, features = ["std"] }`
(нужен уже для pointer/boot-маркера в Task 6; если она ещё не используется, добавить в
Task 6 — `cargo shear` решает). `atomic.rs` — temp в том же каталоге, `sync_all` файла,
`rename`, `sync_all` каталога; `write_atomic_with` останавливается на короткой записи и
удаляет temp. Если directory-fsync не поддерживается — `StoreWarning { code:
"store.dir_fsync" }`, не ошибка. `pointer.rs` — ровно `^[0-9]{6}\n$`, иначе `None` +
warning; `boot.json` побеждает указатель, расхождение переписывается durable.
`lib.rs::open` — порядок §2.5: каталоги → flock → litter cleanup. `data/`, `state/` и
`state/trust/` создаются 0700, state-файлы и ключи пишутся 0600; `data/` не читается. `open_for_report` — read-only режим.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test fresh_root --test locking` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.
Run: `cargo run -q -p xtask -- verify --only forbidden_api` → ok (тест запускает процесс,
не `src/`).
Run: `cargo run -q -p xtask -- verify --only cfg` → ok (store — разрешённое исключение).

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store .config/test-manifest.toml
git commit -m "feat(m3): atomic writer, указатели, flock и очистка litter" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** неверный порядок fsync даёт потерю состояния только при power-loss,
который вне M3; SIGKILL-инвариант доказывается в Task 14. Откат — revert; `store/` — кеш,
пользовательских данных нет.

---

### Task 5: `install_artifact`, подпись/TOFU, bundle-пины и descriptor tree T0

**Files:**
- Create: `src/install.rs`, `src/signature.rs`
- Create: `tests/signature.rs`, `tests/fixtures/{dev.pub,plugin.minisig,plugin.tar.zst}`
- Modify: `src/tree.rs`/`src/archive.rs` (публикация через staging/rename)
- Create: `tests/corrupt.rs` (Store-level: signature/hash mismatch), Modify: `tests/identity.rs` (install-кейсы)
- Modify: `Cargo.toml` (`minisign-verify`)

**Interfaces:**
- Consumes: `TargetSet`, `GenerationPlugin`, `BundleInventory`, `BundleEntry`, `SafeRelPath`,
  `tree_hash`, `extract_archive`, `write_atomic`.
- Produces (`design/47 §1.2`, `§3.3`, `§3.5`, `§9.1–9.2`, `§9.6`):

```rust
pub struct ArtifactInput<'a> { pub path: &'a Path, pub source: SourceClass }
pub struct Artifact {
    pub id: PluginId, pub version: PrefixVersion,
    pub artifact_hash: Hash, pub tree_hash: Hash,
    pub size_bytes: u64, pub source: SourceClass,
}
// BundleEntry/BundleInventory произведены Task 1b (`src/bundle.rs`); Task 5 их использует
// и НЕ переопределяет; читает через `get()` при сверке пинов.

impl Store {
    pub fn install_artifact(&mut self, input: ArtifactInput<'_>) -> Result<Artifact, StoreError>;
    pub fn verify_tree(&self, hash: Hash) -> Result<(), StoreError>;
    pub fn tree_path(&self, hash: Hash) -> Result<PathBuf, StoreError>;
}

pub(crate) struct TrustStore { /* state/trust/keys/<key_id>.pub */ }
pub(crate) enum SignaturePolicy { TrustStore, AcceptAll /* только crash-harness */ }
```

`install_artifact` порядок §3.5: размер → staging/counting writer → bounded `plugin.toml` →
`tree_hash` с исключением `[signature].file` → подпись (не-Builtin) или bundle-пины
(Builtin) → `component_hash` → `fsync` → `rename` в `trees/blake3/<tree_hash>` → артефакт+
`meta.json` → `identities.json`. `(id, version) → tree_hash` уникален. `entry.kind`:
`bundled` допускает `core`/`static-rust`/`wasm-component`, не-bundled — только
`wasm-component`; `declarative` и неизвестный kind — `Unsupported`. `Builtin ⟺ id ∈
BundleInventory`; `Channel`/`https` в M3 — `SourceNotAllowed`; `Local`/`File` — только при
`allow_local_sources`.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/signature.rs
#[test]
fn signed_fixture_verifies_end_to_end() {
    let store = seeded_store_with_dev_key();
    let artifact = store.install_artifact(ArtifactInput { path: &fixture("plugin.tar.zst"),
                                                          source: SourceClass::File }).unwrap();
    assert_eq!(artifact.tree_hash, expected_tree_hash());
    store.verify_tree(artifact.tree_hash).unwrap();
}

#[test]
fn signature_is_rejected_before_tree_install() {
    let store = seeded_store_with_dev_key();
    let err = store.install_artifact(ArtifactInput { path: &fixture("bad_signature.tar.zst"),
                                                     source: SourceClass::File }).unwrap_err();
    assert!(matches!(err, StoreError::SignatureInvalid { .. }));
    assert!(!store.tree_path(expected_tree_hash()).unwrap().exists());
}

#[test]
fn unknown_signing_key_is_rejected() {
    let store = seeded_store_without_dev_key();
    let err = install_file(&store, "plugin.tar.zst").unwrap_err();
    assert_eq!(err, StoreError::UnknownSigningKey);
}

#[test]
fn corrupted_plugin_toml_fails_signature() {
    let err = install_file(&seeded_store_with_dev_key(), "corrupt_plugin_toml.tar.zst").unwrap_err();
    assert!(matches!(err, StoreError::SignatureInvalid { fault: SignatureFault::BadSignature }));
}

#[test]
fn artifact_hash_mismatch_is_rejected() {
    // artifact_hash проверяется только для Builtin против BundleEntry (§9.6);
    // для не-bundled это content address, а не ожидание.
    let store = seeded_store_with_bundle_artifact_pin(other_hash());
    let err = store.install_artifact(ArtifactInput {
        path: &fixture("plugin.tar.zst"), source: SourceClass::Builtin,
    }).unwrap_err();
    assert!(matches!(err, StoreError::ArtifactHashMismatch { .. }));
}

#[test]
fn bundle_pin_mismatch_rejected() {
    let store = seeded_store_with_bundle_pin(tree_hash = other_hash());
    let err = store.install_artifact(ArtifactInput { path: &fixture("descriptor.tar.zst"),
                                                     source: SourceClass::Builtin }).unwrap_err();
    assert!(matches!(err, StoreError::TreeHashMismatch { .. } | StoreError::TierMismatch { .. }));
}

#[test]
fn local_core_claim_rejected() {
    let err = install_file_as(&seeded_store_with_dev_key(), "local_core_claim.tar.zst",
                              SourceClass::Local).unwrap_err();
    assert_eq!(err, StoreError::TierMismatch { id: "com.example.core".into(),
                                               claimed: "core".into(), source: "local" });
}

#[test]
fn channel_source_rejected() {
    let err = install_file_as(&seeded_store(), "plugin.tar.zst", SourceClass::Channel).unwrap_err();
    assert_eq!(err, StoreError::SourceNotAllowed { source: "channel" });
}

#[test]
fn allow_local_sources_false_rejects_before_generation_write() {
    let store = seeded_store_with_open_options(OpenOptions { allow_local_sources: false });
    let err = install_file_as(&store, "plugin.tar.zst", SourceClass::File).unwrap_err();
    assert!(matches!(err, StoreError::SourceNotAllowed { .. }));
    assert_no_generation(&store);
}

#[test]
fn declarative_install_rejected() {
    let err = install_file(&seeded_store_with_dev_key(), "declarative.tar.zst").unwrap_err();
    assert_eq!(err, StoreError::Unsupported { what: "entry.kind=declarative" });
}

#[test]
fn static_rust_non_bundled_rejected() {
    let err = install_file_as(&seeded_store_with_dev_key(), "static_rust.tar.zst",
                              SourceClass::Local).unwrap_err();
    assert_eq!(err, StoreError::Unsupported { what: "entry.kind=static-rust" });
}

#[test]
fn duplicate_id_version_different_tree_rejected() {
    let store = seeded_store_with_dev_key();
    install_file(&store, "plugin.tar.zst").unwrap();
    let err = install_file(&store, "plugin_rebuilt_different_tree.tar.zst").unwrap_err();
    assert!(matches!(err, StoreError::DuplicateTreeIdentity { .. }));
}

// lock↔manifest сверка требует GenerationSpec и выполняется на boot, не в install;
// тест `lock_manifest_mismatch_rejected` принадлежит Task 6 (см. ниже).

#[test]
fn tree_symlink_rejected_after_install() {
    let store = seeded_store_with_dev_key();
    let artifact = install_file(&store, "plugin.tar.zst").unwrap();
    std::os::unix::fs::symlink("/etc/passwd",
        store.tree_path(artifact.tree_hash).unwrap().join("escape")).unwrap();
    assert!(matches!(store.verify_tree(artifact.tree_hash),
                     Err(StoreError::TreeHashMismatch { .. } | StoreError::PathEscape { .. })));
}

#[test]
fn corrupt_plugin_toml_in_tree_is_not_activated() {
    let store = seeded_store_with_dev_key();
    let artifact = install_file(&store, "plugin.tar.zst").unwrap();
    corrupt_file_in_tree(&store, artifact.tree_hash, "plugin.toml");
    assert!(matches!(store.verify_tree(artifact.tree_hash),
                     Err(StoreError::TreeHashMismatch { .. })));
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test signature`
Expected: FAIL — `cannot find function 'install_artifact'` / `BundleEntry`.

- [ ] **Step 3: Implement**

`Cargo.toml`: `minisign-verify = { version = "0.2", default-features = false }`.
`signature.rs` — `key_id = BLAKE3(decoded_public_key_bytes)`, первые 16 байт hex для имени;
имя файла trust store сверяется с хешем содержимого; битый ключ игнорируется;
подписываемое сообщение §3.3 (`SIGNATURE_DOMAIN || u32_le(len) || plugin_toml || tree_hash`);
`signature_key_id`/`signature_hash` пишутся в manifest при установке. `install.rs` —
порядок §3.5 без перестановок; публикация дерева только после подписи; существующий
валидный content-address — успех, невалидный — `trash` + повторная распаковка.
`SignaturePolicy::AcceptAll` — только `cfg(feature = "crash-harness")`, публичного
конструктора нет.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test signature --test identity --test corrupt` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.
Run: `cargo run -q -p xtask -- verify --only forbidden_api` → ok.
Run: `cargo run -q -p xtask -- verify --only features` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store .config/test-manifest.toml
git commit -m "feat(m3): установка артефакта, подпись TOFU и bundle-пины" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** принятие неподписанного дерева — критическая ошибка безопасности;
тесты `signature_is_rejected_before_tree_install` и `unknown_signing_key_is_rejected`
блокируют. Откат — revert; trust store в тестах temp. Приватный ключ в repo не попадает.

---

### Task 6: boot — обычный путь, trial/current, cache miss и quarantine

**Files:**
- Create: `src/boot.rs`, `src/quarantine.rs`
- Modify: `src/lib.rs` (re-exports `boot`, `current`, `last_good`, `load_generation`)
- Modify: `tests/corrupt.rs` (boot-кейсы), `tests/identity.rs` (quarantine identity)
- Create: `tests/boot.rs`

**Interfaces:**
- Consumes: `GenerationSpec`, `TargetSet`, `BundleInventory`, `install_artifact`, `tree_hash`,
  `write_atomic`, pointers, `quarantine_hash`, `Clock`.
- Produces (`design/47 §1.3`, `§4.1–4.2`, `§4.6`, `§4.9`, `§5.1`, `§5.4`):

```rust
pub enum BootInput<'a> { Resolved(&'a GenerationSpec), Unresolved(Unresolved) }
pub enum Unresolved {
    NoProfile, ConfigUnreadable, ConfigInvalid { code: &'static str },
    LockMissing, ResolveFailed { code: &'static str },
}
pub struct BootOptions { pub explicit_safe_mode: bool }

impl Store {
    pub fn boot(&mut self, options: &BootOptions, input: BootInput<'_>)
        -> Result<BootReport, StoreError>;
    /// Read-only accessor for the resolved `profiles/<name>` directory used by
    /// diagnostics and integration tests. The caller can already write this
    /// path directly, so it gains no new capability. Added to `design/47 §1.3`
    /// per review B.
    pub fn profile_dir(&self) -> &Path;
    pub fn current(&self) -> Result<Option<GenerationId>, StoreError>;
    pub fn last_good(&self) -> Result<Option<GenerationId>, StoreError>;
    pub fn load_generation(&self, id: GenerationId) -> Result<GenerationManifest, StoreError>;
}

pub struct BootReport {
    pub boot_version: u32,
    pub activation: Activation,
    pub generation: Option<GenerationId>,
    pub last_good: Option<GenerationId>,
    pub recovered: Vec<Recovery>,
    pub quarantined: Vec<QuarantineEntry>,
    pub skipped: Vec<SkippedPlugin>,
    pub warnings: Vec<StoreWarning>,
    pub last_failure: Option<FailureRecord>,
    pub available_actions: Vec<AvailableAction>,
    pub rollback: Option<RollbackReport>,
}
```

`boot` возвращает `Ok(BootReport)` для любого environmental-состояния; `Err` — только
контракт вызывающего (`InvalidArgument`, `Unsupported`) или неустранимый I/O. Обычный путь
§4.2 шаги 7.1–7.8: quarantine overrides → проверка деревьев/подписей → identity →
переиспользование текущего/исторического поколения → durable `trial` → durable swap
`current` → `Trial`. Cache miss (дерево отсутствует/не совпало) — re-extract из артефакта;
артефакта нет → fallback/`ArtifactUnavailable`, **не** broken. Structural failure →
`broken/<G>` и fallback. Нормальный boot без изменений не пишет ничего.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/boot.rs
#[test]
fn first_boot_with_resolved_spec_writes_generation_trial_and_current() {
    let mut store = fresh_store();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::Trial { generation, attempt: 0, .. } if generation.get() == 1));
    assert_eq!(store.current().unwrap(), Some(gen(1)));
    assert!(store.load_generation(gen(1)).is_ok());
}

#[test]
fn identity_comment_only_edit_reuses_current() {
    let mut store = store_with_current(gen(1));
    let same_identity = spec_with_config_semantics_unchanged();
    let report = store.boot(&boot_options(), BootInput::Resolved(&same_identity)).unwrap();
    assert!(matches!(report.activation, Activation::Normal { generation } if generation == gen(1)));
    assert_no_new_generation(&store);
}

#[test]
fn corrupt_generation_toml_falls_back_to_last_good() {
    let mut store = store_with_current(gen(2));
    corrupt_generation_toml(&store, gen(2));
    // Та же цель, что corrupt-поколение: §4.7 — broken, fallback на last_good.
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::Normal { generation } if generation == gen(1)));
    assert!(recovered_contains(&report, RecoveryKind::BrokenGeneration));
}

#[test]
fn corrupt_current_with_new_spec_creates_new_generation() {
    let mut store = store_with_current(gen(2));
    corrupt_generation_toml(&store, gen(2));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec_changed())).unwrap();
    // Другая цель: §4.2 7.4–7.5 не переиспользует corrupt current, создаёт новое поколение.
    assert!(matches!(report.activation, Activation::Trial { generation, .. } if generation != gen(2)));
    assert_eq!(store.last_good().unwrap(), Some(gen(1)));
}

#[test]
fn broken_generation_is_not_reused() {
    let mut store = store_with_broken(gen(2));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec_matching(gen(2)))).unwrap();
    assert_ne!(report.generation, Some(gen(2)));
}

#[test]
fn generation_exhausted() {
    let mut store = store_with_generation(gen(999_999));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec_changed())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::NoUsableGeneration, .. })));
}

#[test]
fn lock_manifest_mismatch_rejected() {
    let mut store = seeded_store_with_dev_key();
    write_generation_with_manifest_mismatch(&store, gen(2)); // plugin.toml vs spec interfaces
    // §4.1: environmental mismatch -> Ok(BootReport), не Err.
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(_)));
    assert!(broken_contains(&store, gen(2)));
}

#[test]
fn missing_tree_reextracts_from_artifact() {
    let mut store = store_with_installed_artifact();
    remove_tree_keep_artifact(&store, expected_tree_hash());
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::Trial { .. } | Activation::Normal { .. }));
    assert!(store.tree_path(expected_tree_hash()).unwrap().exists());
}

#[test]
fn partial_tree_with_valid_artifact_reextracts() {
    let mut store = store_with_installed_artifact();
    truncate_tree_file(&store, expected_tree_hash());
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(store.tree_path(expected_tree_hash()).unwrap().exists());
    assert!(!recovered_contains(&report, RecoveryKind::BrokenGeneration));
}

#[test]
fn partial_tree_without_artifact_is_artifact_unavailable() {
    let mut store = store_with_generation_only();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::ArtifactUnavailable, .. })));
    assert!(!broken_contains(&store, gen(1)));
}

#[test]
fn partial_tree_with_valid_artifact_reextracts_and_activates() {
    let mut store = store_with_installed_artifact();
    truncate_tree_file(&store, expected_tree_hash());
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::Trial { .. }));
}

#[test]
fn missing_store_reinstall_artifact_reactivates_same_generation() {
    let mut store = store_with_installed_artifact();
    std::fs::remove_dir_all(store.root().join("store")).unwrap();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation,
        Activation::SafeMode(SafeMode { reason: SafeModeReason::ArtifactUnavailable, .. })));
    assert!(!broken_contains(&store, gen(1))); // cache miss, не broken
    install_file(&mut store, "plugin.tar.zst").unwrap();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert_eq!(report.generation, Some(gen(1)));
}

#[test]
fn bundle_descriptor_tree_installs_and_activates() {
    let mut store = seeded_bundle_store();
    install_descriptor_tree(&mut store).unwrap();
    let report = store.boot(&boot_options(), BootInput::Resolved(&bundle_spec())).unwrap();
    assert!(matches!(report.activation, Activation::Trial { .. }));
    assert!(report.warnings.iter().all(|w| w.code != "store.not_in_bundle"));
}

#[test]
fn fallback_last_good_applies_current_quarantine() {
    let mut store = store_with_broken_current_quarantine_conflict();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    // Конфликтная ветка НЕ чинит current (это делает только non-conflict fallback).
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::QuarantineConflict, .. })));
    assert_ne!(store.current().unwrap(), store.last_good().unwrap());
}

#[test]
fn quarantine_json_duplicate_records_rejected() {
    let store = store_with_duplicate_quarantine_records();
    assert!(matches!(read_quarantine_json(&store),
                     Err(StoreError::CorruptState { file: "quarantine.json" })));
}

#[test]
fn quarantine_corrupt_fails_closed() {
    let mut store = store_with_corrupt_quarantine();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::CorruptQuarantine, .. })));
    assert!(all_non_bundled_are_quarantined(&report));
}

#[test]
fn parseable_broken_returns_safe_mode_variants() {
    for reason in [SafeModeReason::ConfigInvalid, SafeModeReason::LockMissing,
                   SafeModeReason::CorruptConfig, SafeModeReason::NoUsableGeneration] {
        let mut store = store_for_unresolved(reason);
        let report = store.boot(&boot_options(), BootInput::Unresolved(unresolved_for(reason))).unwrap();
        assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: got, .. }) if got == reason));
    }
}

#[test]
fn manifest_schema_2_rejected_at_boot() {
    let mut store = store_with_manifest_schema(2);
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    // §9.6: schema > 1 -> FormatTooNew -> поколение broken; boot остаётся Ok(SafeMode).
    assert!(matches!(report.activation,
        Activation::SafeMode(SafeMode { reason: SafeModeReason::NoUsableGeneration, .. })));
    assert!(broken_contains(&store, gen(2)));
}
```

```rust
// tests/corrupt.rs — дополняется здесь
#[test]
fn corrupt_boot_json_enters_safe_mode_and_writes_marker() {
    let mut store = store_with_history_but_corrupt_boot_json();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::CorruptBootMarker, .. })));
    assert!(read_boot_marker_json(&store).unwrap().safe_mode.is_some());
    let state = store.root().join("profiles/default/state");
    let moved: Vec<_> = std::fs::read_dir(&state).unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("boot.json.corrupt-"))
        .collect();
    assert_eq!(moved.len(), 1); // имя с nonce, префикс проверяется
}

#[test]
fn missing_boot_json_with_state_enters_safe_mode() {
    let mut store = store_with_history_without_boot_json();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::CorruptBootMarker, .. })));
    assert!(read_boot_marker_json(&store).unwrap().last_good.is_some());
}

#[test]
fn oversized_boot_json_rejected() {
    let mut store = store_with_boot_json_of_size(64 * 1024 + 1);
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::CorruptBootMarker, .. })));
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test boot first_boot_with_resolved_spec`
Expected: FAIL — `cannot find function 'boot'`.

Run: `cargo test -p fastform-store --test corrupt corrupt_boot_json`
Expected: FAIL — `no function 'read_boot_marker'`.

- [ ] **Step 3: Implement**

`boot.rs` — шаги §4.2 дословно, включая `boot.json`-маркер (`BootMarker`, `Trial`,
`SafeModeRecord` — `pub(crate)`), `MAX_ATTEMPTS = 2`, `max_attempts` вне `1..=8` → 2,
`attempt >= 2` или `255` → safe mode. `quarantine.rs` — `quarantine.json` bounded,
`(id, version) → reason`, применение **до** `target_set_hash`, dependents →
dependents → `DisabledReason::DependencyDisabled`, corrupt → fail-closed. `load_generation` §4.6: структура,
`config_bytes_hash`/`lock_bytes_hash`, `target_set_hash` пересчёт, но **не** дерево —
дерево это cache availability. `state/broken/<id>.json` bounded/atomic; broken никогда не
переиспользуется; corrupt broken = broken (fail-closed); `last_good` demotion один раз.
`Resolved` без истории — не corruption, а первый запуск. Fallback на `last_good`
применяет текущий quarantine; если effective set меняется — `QuarantineConflict`, а не
`Normal` (F3).

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test boot --test corrupt --test identity` → PASS.
Run: `PROPTEST_CASES=256 cargo nextest run -p fastform-store --test properties` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store .config/test-manifest.toml
git commit -m "feat(m3): boot, trial/current, cache miss и quarantine" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** смешение cache miss и structural failure ломает восстановление после
удаления `store/`; тесты Task 6 фиксируют. Откат — revert; `boot.json`/поколения в тестах
temp.

---

### Task 7: recovery trial, `commit`, `abort` и Retry-token

**Files:**
- Modify: `src/boot.rs` (trial recovery, `commit`, `abort`)
- Modify: `src/hash.rs`/`src/manifest.rs` (identity для `safe_mode.failed_identity`)
- Modify: `tests/boot.rs`, `tests/corrupt.rs`
- Modify: `tests/properties.rs` (создан в Task 1; здесь identity/quarantine properties)

**Interfaces:**
- Consumes: `BootReport`, `Trial`, `BootMarker`, `GenerationManifest`, `target_set_hash`,
  `quarantine_hash`, `write_atomic`.
- Produces (`design/47 §1.3`, `§4.3–4.4`, `§5.2`):

```rust
// Activation/RetryToken/TrialToken произведены Task 1b (src/report.rs); Task 7 их не
// переопределяет. Здесь добавляются только fault-типы и методы.
pub enum ActivationFault {
    Load { plugin: PluginRef, detail: String },
    Health { plugin: Option<PluginRef>, detail: String },
    Timeout { plugin: Option<PluginRef> },
    Host { detail: String },
}

impl Store {
    pub fn commit(&mut self, activation: &Activation) -> Result<Activation, StoreError>;
    pub fn abort(&mut self, activation: &Activation, fault: ActivationFault)
        -> Result<Activation, StoreError>;
}
```

**Counter fixtures (C3 — обязательная арифметика).** `MAX_ATTEMPTS = 2`; `boot`, нашедший
trial, поднимает `attempt` на 1 *до* возврата `Trial`. Поэтому:

- Retry-тесты (`abort_twice_same_attempt_is_noop`, `kill_at_abort_counter_advances_exactly_once`)
  стартуют с `Activation::Normal{current}` и вызывают `abort` **без** предварительного
  recovery-boot: первый abort создаёт trial attempt=0 и возвращает `Retry{attempt=1}`;
- commit-тесты (`commit_after_trial_is_idempotent_and_sets_last_good`,
  `commit_rechecks_quarantine`, `commit_rechecks_required_dependents`) стартуют с trial
  attempt=0, вызывают `boot` (он возвращает `Trial{attempt=1}`) и коммитят этот `Trial`;
  никогда не вызывают `commit(SafeMode)`;
- `two_in_process_failures_reach_safe_mode`/`abort_*_evidence` используют Retry-token,
  полученный из первого abort, а не повторный `Normal`;
- `abort_normal_with_existing_trial_is_noop` проверяет сохранённый `Retry`/`SafeMode`,
  который store вернул при первом abort, а не реконструирует attempt из диска.

Recovery trial §4.2 шаг 6: structural load → broken/fallback; cache miss → re-extract;
текущий quarantine применяется к target, изменение набора → `SafeMode(QuarantineConflict)`;
живые `config.toml`/`lock.toml` не равны снимкам → trial снят, `TrialExpired`; попытки из
диска, `saturating_add`, `failed >= 2` → `SafeMode(CrashLoop)` с trial-evidence; swap
`current` тем же atomic writer. `commit` идемпотентен, проверяет `current == target`,
снимает trial, пишет `last_good`, не снимает sticky-latch того же identity. `abort` берёт
attempt с диска, повторный вызов — no-op, новый токен двигает ровно на 1,
`abort(Normal)` сначала durable пишет `trial{attempt:0}`, повторный `abort(Normal)` не
сбрасывает счётчик.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/boot.rs
#[test]
fn trial_recovery_repairs_current_and_returns_attempt_plus_one() {
    let mut store = store_with_trial(gen(2), attempt: 0, current: gen(1));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::Trial { generation, attempt: 1, .. } if generation == gen(2)));
    assert_eq!(store.current().unwrap(), Some(gen(2)));
}

#[test]
fn trial_recovery_applies_current_quarantine() {
    let mut store = store_with_trial(gen(2), attempt: 0, current: gen(2));
    quarantine_plugin_in_manifest(&store, gen(2), "com.example.thirdparty");
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::QuarantineConflict, .. })));
    assert_eq!(store.current().unwrap(), Some(gen(2))); // указатель не тронут
}

#[test]
fn required_dependent_of_quarantined_conflicts() {
    let mut store = store_with_trial_required_dependent(gen(2));
    quarantine_plugin_in_manifest(&store, gen(2), "com.example.dep");
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::QuarantineConflict, .. })));
}

#[test]
fn commit_after_trial_is_idempotent_and_sets_last_good() {
    let mut store = store_with_trial(gen(2), attempt: 0, current: gen(2));
    let activation = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap().activation;
    store.commit(&activation).unwrap();
    store.commit(&activation).unwrap(); // идемпотентно
    assert_eq!(store.last_good().unwrap(), Some(gen(2)));
}

#[test]
fn abort_builtin_failure_not_auto_quarantined() {
    let mut store = store_with_current(bundle_generation());
    let normal = Activation::Normal { generation: bundle_generation() };
    let retry = store.abort(&normal, fault_health_plugin("com.android.builtin")).unwrap();
    let _ = store.abort(&retry, fault_health_plugin("com.android.builtin")).unwrap();
    assert!(read_quarantine_json(&store).is_empty());
    assert!(matches!(store.boot(&boot_options(), BootInput::Resolved(&bundle_spec())).unwrap().activation,
                     Activation::SafeMode(SafeMode { reason: SafeModeReason::CrashLoop, .. })));
}

#[test]
fn abort_auto_quarantine_keeps_trial_evidence() {
    let mut store = store_with_current(gen(2));
    let normal = Activation::Normal { generation: gen(2) };
    let retry = store.abort(&normal, fault_health_plugin("com.example.thirdparty")).unwrap();
    let safe = store.abort(&retry, fault_health_plugin("com.example.thirdparty")).unwrap();
    assert!(matches!(safe, Activation::SafeMode(SafeMode { reason: SafeModeReason::CrashLoop, attempts: 2, .. })));
    assert_eq!(trial_attempt_json(&store).unwrap(), 2); // trial остаётся evidence
    assert!(quarantined_contains(&store, "com.example.thirdparty"));
}

#[test]
fn broken_trial_fallback_applies_current_quarantine() {
    let mut store = store_with_broken_trial_and_quarantine_conflict();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    // Конфликтная ветка возвращает safe mode, current остаётся как был.
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::QuarantineConflict, .. })));
    assert_ne!(store.current().unwrap(), store.last_good().unwrap());
}

#[test]
fn trial_conflict_only_required_plugins() {
    let mut store = store_with_trial_optional_quarantined_plugin();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::Trial { .. } | Activation::Normal { .. }));
    assert!(report.skipped.iter().any(|s| s.plugin.id.as_str() == "com.example.optional"));
}

#[test]
fn commit_rechecks_quarantine() {
    let mut store = store_with_trial(gen(2), attempt: 0, current: gen(2));
    let trial = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap().activation;
    write_quarantine_raw(&store, &[entry("com.example.thirdparty", "1.0.0")]);
    let result = store.commit(&trial).unwrap();
    assert!(matches!(result, Activation::SafeMode(SafeMode { reason: SafeModeReason::QuarantineConflict, .. })));
    assert_ne!(store.last_good().unwrap(), Some(gen(2)));
}

#[test]
fn commit_rechecks_required_dependents() {
    // helper сидит trial attempt=0; boot ниже поднимает его до Trial{attempt=1}.
    let mut store = store_with_trial_and_required_dependent(gen(2));
    let trial = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap().activation;
    write_quarantine_raw(&store, &[entry("com.example.dep", "1.0.0")]);
    let result = store.commit(&trial).unwrap();
    assert!(matches!(result, Activation::SafeMode(SafeMode { reason: SafeModeReason::QuarantineConflict, .. })));
    assert_ne!(store.last_good().unwrap(), Some(gen(2)));
}

#[test]
fn attempt_255_enters_safe_mode() {
    let mut store = store_with_trial(gen(2), attempt: 255, current: gen(2));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::CrashLoop, attempts: 255, .. })));
    assert!(trial_evidence_json(&store).is_some());
}

#[test]
fn abort_twice_same_attempt_is_noop() {
    // Retry-путь без recovery-boot: abort(Normal) создаёт trial attempt=0,
    // первый abort даёт Retry{attempt=1}, повтор того же Normal — no-op.
    let mut store = store_with_current(gen(2));
    let normal = Activation::Normal { generation: gen(2) };
    let retry = store.abort(&normal, fault_health()).unwrap();
    let again = store.abort(&normal, fault_health()).unwrap();
    assert_eq!(activation_attempt(&retry), 1);
    assert_eq!(activation_attempt(&again), 1);
}

#[test]
fn two_in_process_failures_reach_safe_mode() {
    let mut store = store_with_current(gen(2));
    let normal = Activation::Normal { generation: gen(2) };
    let retry = store.abort(&normal, fault_health()).unwrap();   // failed=1, Retry
    let safe = store.abort(&retry, fault_health()).unwrap();     // failed=2, SafeMode
    assert!(matches!(safe, Activation::SafeMode(SafeMode { reason: SafeModeReason::CrashLoop, attempts: 2, .. })));
}

#[test]
fn kill_at_abort_counter_advances_exactly_once() {
    // Kill-версия — точка 14 crash-harness; здесь проверяется ровно +1 на abort.
    let mut store = store_with_current(gen(2));
    let normal = Activation::Normal { generation: gen(2) };
    store.abort(&normal, fault_health()).unwrap();
    assert_eq!(trial_attempt_json(&store).unwrap(), 1);
    store.abort(&normal, fault_health()).unwrap(); // replay того же Normal
    assert_eq!(trial_attempt_json(&store).unwrap(), 1);
}

#[test]
fn abort_normal_twice_does_not_reset_counter() {
    let mut store = store_with_current(gen(2));
    let normal = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap().activation;
    let first = store.abort(&normal, fault_health()).unwrap();
    let second = store.abort(&normal, fault_health()).unwrap();
    assert_eq!(activation_attempt(&first), 1);
    assert_eq!(activation_attempt(&second), 1); // no-op, не 0
}

#[test]
fn abort_normal_with_existing_trial_is_noop() {
    let mut store = store_with_trial(gen(2), attempt: 1, current: gen(2));
    let normal = Activation::Normal { generation: gen(2) };
    let got = store.abort(&normal, fault_health()).unwrap();
    assert_eq!(activation_attempt(&got), 1);
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test boot trial_recovery_repairs`
Expected: FAIL — `cannot find function 'commit'` / `abort`.

- [ ] **Step 3: Implement**

`boot.rs` — recovery §4.2.6 и `commit`/`abort` §4.3–4.4; `commit` шаг 0 пересчитывает
effective set под текущий quarantine и при изменении возвращает
`Ok(Activation::SafeMode(QuarantineConflict))`, не записывая `last_good`; `clear_latch`
вычисляется до любой записи; успех — `Activation::Normal { generation }`. Токены — opaque
`u64` в памяти, не сериализуются; `abort` читает attempt из `boot.json`, пишет `last_failure` §5.4; при
`failed >= MAX_ATTEMPTS` — `SafeMode(CrashLoop)`, `trial.attempt = failed` остаётся
evidence; auto-quarantine пишется только для `source != Builtin`, durable **до**
`boot.json`, без снятия trial/current, `failed_identity` — по effective target с уже
применённым quarantine (F4/F9). В trial recovery конфликт — только по `required`-плагинам,
optional → `skipped` (F10). `commit` не пишет config/lock и не создаёт поколение; при
`pending-change.json`, указывающем на target, удаляет журнал durable. `Activation::Normal`
с `last_good == target` и снятым trial — no-op; иначе `InvalidArgument`.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test boot --test corrupt --test properties` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store .config/test-manifest.toml
git commit -m "feat(m3): recovery trial, commit и abort с Retry-token" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** сброс счётчика повтором возвращает бесконечный crash loop; тесты
`abort_normal_twice_*` и `two_in_process_failures_*` блокируют. Откат — revert; состояние
temp. `kill -9`-доказательство — Task 14.

---

### Task 8: durable safe mode, sticky-причины и отчёт

**Files:**
- Create: `src/safe_mode.rs`
- Modify: `src/boot.rs` (safe-mode latch, `BootReport` assembly, renderer)
- Create: `tests/report.rs`
- Modify: `tests/boot.rs` (sticky/explicit cases)
- Create: golden `tests/fixtures/boot_report_safe_mode.json` (insta)

**Interfaces:**
- Consumes: `BootMarker`, `SafeModeRecord`, `GenerationIdentity`, `QuarantineEntry`,
  `FailureRecord`, `Clock`.
- Produces (`design/47 §5.1`, `§5.3–5.4`):

```rust
// SafeModeSource/SafeModeRecord произведены Task 1b (`src/report.rs`);
// Task 8 их использует и не переопределяет.

// SafeMode/AvailableAction/SafeAction/SafeModeReason/RecoveryKind произведены
// Task 1b (`src/report.rs`); Task 8 их использует и не переопределяет.

impl Store {
    pub fn enter_safe_mode(&mut self) -> Result<SafeMode, StoreError>;
}
pub fn render_report(report: &BootReport) -> String;   // чистая функция, binary --report
```

Sticky: `CrashLoop`, `CorruptBootMarker`, `CorruptJournal`, `CorruptQuarantine`,
`QuarantineConflict` (решение 3). Остальные автоматические причины пересчитываются каждым
boot. `--safe-mode` (`BootOptions.explicit_safe_mode`) — только этот boot, ничего не
пишет; `enter_safe_mode()` durable пишет `source: Explicit` и снимает trial. Обычный boot
со sticky и той же identity не трогает trial/current/поколения; другая identity →
`Recovery::SafeModeReconfigured`, commit снимет запись. `failed_generation` — по §5.4.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/boot.rs
#[test]
fn safe_mode_explicit_boot_does_not_write() {
    let mut store = fresh_store();
    let before = snapshot_state_files(&store);
    let report = store.boot(&BootOptions { explicit_safe_mode: true },
                            BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::Explicit, .. })));
    assert_eq!(snapshot_state_files(&store), before);
}

#[test]
fn enter_safe_mode_writes_and_clears_trial() {
    let mut store = store_with_trial(gen(2), attempt: 1, current: gen(2));
    let safe = store.enter_safe_mode().unwrap();
    assert_eq!(safe.reason, SafeModeReason::Explicit);
    assert!(read_boot_marker_json(&store).unwrap().trial.is_none());
    assert_eq!(read_boot_marker_json(&store).unwrap().safe_mode.unwrap().source, SafeModeSource::Explicit);
}

#[test]
fn sticky_safe_mode_is_not_cleared_by_same_identity() {
    let mut store = store_in_safe_mode(SafeModeReason::CrashLoop, spec_identity());
    let before = snapshot_state_files(&store);
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::CrashLoop, .. })));
    assert_eq!(snapshot_state_files(&store), before);
}

#[test]
fn non_sticky_reason_is_recomputed_on_each_boot() {
    let mut store = store_in_safe_mode(SafeModeReason::ConfigInvalid, spec_identity());
    let report = store.boot(&boot_options(), BootInput::Resolved(&fixed_spec())).unwrap();
    assert!(matches!(report.activation, Activation::Trial { .. } | Activation::Normal { .. }));
}
```

```rust
// tests/report.rs
#[test]
fn golden_boot_report_safe_mode() {
    let report = fixture_safe_mode_report();
    insta::assert_json_snapshot!("boot_report_safe_mode", &report);
    let text = render_report(&report);
    assert!(text.contains("Поколение 7 не запустилось"));
    assert!(text.contains("Безопасный режим"));
    assert!(text.contains("Доступно:"));
}

#[test]
fn report_fields_are_derived_from_state_not_free_text() {
    let report = fixture_safe_mode_report();
    let Activation::SafeMode(sm) = &report.activation else { panic!("not safe mode") };
    assert_eq!(report.generation, sm.failed_generation);
    assert_eq!(sm.reason, SafeModeReason::CrashLoop);
    assert!(report.last_failure.is_some());
    assert!(!report.available_actions.is_empty());
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test boot safe_mode_explicit_boot_does_not_write`
Expected: FAIL — `cannot find function 'enter_safe_mode'`.

Run: `cargo test -p fastform-store --test report golden_boot_report_safe_mode`
Expected: FAIL — `no function 'render_report'`.

- [ ] **Step 3: Implement**

`safe_mode.rs` — `SafeModeRecord`, sticky-классификация, `enter_safe_mode`,
`available_actions` (`DisableThirdParty`, `RollbackLastGood`, `ExportDiagnostics` с
`ActionUnavailable`), `failed_generation` по §5.4. `boot.rs` — шаг 5 §4.2: sticky и та же
identity → вернуть сохранённую причину, ничего не писать; нет `boot.json` при наличии
состояния → свежий маркер durable **до** возврата safe mode, `last_good`
реконструируется (указатель → новейшее структурное → `None`). `BootReport.generation` —
производное от `activation`, не хранится. `render_report` — чистая функция §5.4; binary
`--report` (Task 14) печатает её через `std::io::Write`. Golden-снимок создаётся
`insta`, ревьюится человеком; `INSTA_UPDATE=always` агентом запрещён.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test boot --test report` → PASS.
Run: `cargo run -q -p xtask -- verify --only insta` → ok (снимок закоммичен и совпадает).
Run: `cargo run -q -p xtask -- verify --only imports` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store .config/test-manifest.toml
git commit -m "feat(m3): durable safe mode, sticky-причины и отчёт" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** sticky-latch, снятый тем же identity, возвращает crash loop; тест
`sticky_safe_mode_is_not_cleared_by_same_identity` блокирует. Откат — revert; `boot.json`
temp. Golden-снимок — не golden-данные `.ffgeom`, подпись человека не требуется, ревью — в PR.

---

### Task 9: журнальный откат, `rollback_plan` и `re_enabled`

**Files:**
- Create: `src/journal.rs`
- Modify: `src/boot.rs` (consume journal на шаге 3), `src/pointer.rs` (swap)
- Modify: `tests/boot.rs`, `tests/identity.rs`, `tests/corrupt.rs`
- Modify: `src/lib.rs` (re-exports `RollbackPlan`/`RollbackTarget`; hook `open` replay и
  флаг `journal_corrupt` живут здесь)

**Interfaces:**
- Consumes: `GenerationManifest`, `GenerationId`, `write_atomic`, `bytes_hash`,
  `quarantine_hash`, `SafeMode`.
- Produces (`design/47 §1.3`, `§6.1–6.3`):

```rust
pub enum RollbackTarget { Previous, Generation(GenerationId), LastGood }
pub struct RollbackPlan {
    pub from: GenerationId,
    pub to: GenerationId,
    pub downgraded: Vec<DowngradedPlugin>,
    pub config_changed: bool,
    pub re_enabled: Vec<PluginRef>,
    pub quarantine_hash: Hash,               // H(Q) на момент plan
    pub requires_confirmation: bool,
    pub message_key: &'static str,
}
pub struct DowngradedPlugin { pub id: PluginId, pub from_version: String,
                              pub to_version: String }
pub struct RollbackReport { pub from: GenerationId, pub to: GenerationId,
                            pub config_changed: bool, pub downgraded: Vec<DowngradedPlugin>,
                            pub restored: bool }

pub(crate) struct PendingChange {
    pub change_version: u32,
    pub kind: ChangeKind,          // Rollback | Quarantine | Release | DisableThirdParty
    pub from: Option<GenerationId>,
    pub to: Option<GenerationId>,
    pub plugin: Option<PluginRef>,
    pub quarantine_before: Option<Vec<QuarantineKey>>,
    pub quarantine_after: Option<Vec<QuarantineKey>>,
    pub trial_cancelled: bool,               // strict-поле §6.2
    pub current_after: Option<GenerationId>, // strict-поле §6.2
    pub phase: ChangePhase,        // Prepared | ConfigRestored | LockRestored
                                   // | QuarantineRestored | TrialWritten
                                   // | DecisionWritten | Done
    pub created_at_unix: u64,
}

impl Store {
    pub fn rollback_plan(&self, target: RollbackTarget, spec: Option<&GenerationSpec>)
        -> Result<RollbackPlan, StoreError>;   // corrupt Q + unreadable gen -> IncompleteInventory
    pub fn rollback(&mut self, plan: &RollbackPlan, confirmed: bool)
        -> Result<BootReport, StoreError>;
}
```

`rollback` §6.3: journal `prepared` durable → config snapshot (byte-for-byte, проверить
`config_bytes_hash`) → `config_restored` → lock snapshot → `lock_restored` → записать
`quarantine_after` (только если набор отличается; `quarantine_restored`, иначе no-op) →
снять старый trial, durable `trial{to, attempt:0, cause:Rollback{to}}` → `trial_written` →
swap `current=to` → `BootReport{activation: Trial{to,0}, rollback: Some(...)}`. Journal
потребляется boot шагом 3 **до** safe-mode latch и trial; битый журнал →
`SafeMode(CorruptJournal)`, файлы не трогать. `rollback_plan` пересчитывает effective set
под текущий quarantine; quarantined, который откат вернул бы, → `re_enabled` и
`requires_confirmation`; `downgraded` — версия to < from, неразобранная версия считается
downgrade. `confirmed=true` — явное согласие ровно с планом: store атомарно пишет
`quarantine_after`, снимающий только `re_enabled`; отдельный `release` не нужен. Без
`confirmed` — `ConfirmationRequired`; `QuarantineConflict` — только для trial
recovery/commit, не для rollback.

- [ ] **Step 1: Write the failing tests**

`write_partial_journal` (tests/support.rs) всегда заполняет `quarantine_after` полным
целевым набором; журнал без payload — отдельный helper и ожидает `CorruptJournal`.
Правило вводится здесь и используется Tasks 9–10 (I21).

```rust
// tests/boot.rs
#[test]
fn rollback_restores_config_and_lock_byte_for_byte() {
    let mut store = store_with_generations(2);
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    let report = store.rollback(&plan, true).unwrap();
    assert_eq!(std::fs::read(store.profile_path("config.toml")).unwrap(),
               std::fs::read(store.generation_path(gen(1)).join("config.toml")).unwrap());
    assert_eq!(std::fs::read(store.profile_path("lock.toml")).unwrap(),
               std::fs::read(store.generation_path(gen(1)).join("lock.toml")).unwrap());
    assert!(matches!(report.activation, Activation::Trial { generation, attempt: 0, .. } if generation == gen(1)));
}

#[test]
fn confirmation_required_blocks_rollback() {
    let mut store = store_with_generations(2);
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    assert!(plan.requires_confirmation);
    assert_eq!(store.rollback(&plan, false), Err(StoreError::ConfirmationRequired { message_key: "store.rollback.confirm" }));
    assert_eq!(store.current().unwrap(), Some(gen(2)));
}

#[test]
fn rollback_plan_rejects_stale_quarantine_hash() {
    let mut store = store_with_generations(2);
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    write_quarantine_raw(&store, &[entry("com.example.thirdparty", "1.0.0")]);
    assert!(matches!(store.rollback(&plan, true), Err(StoreError::RollbackPlanStale)));
}

#[test]
fn rollback_plan_incomplete_inventory_refuses() {
    let mut store = store_with_generations(2);
    make_quarantine_corrupt(&store);
    break_generation_toml(&store, gen(2));
    assert!(matches!(
        store.rollback_plan(RollbackTarget::LastGood, None),
        Err(StoreError::IncompleteInventory)
    ));
    assert_journal_absent(&store);
}

#[test]
fn rollback_forward_writes_quarantine_after() {
    let mut store = store_with_generations(2);
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    store.rollback(&plan, true).unwrap();
    let journal = read_journal(&store);
    assert_eq!(journal.quarantine_after, Some(quarantine_after(&plan.re_enabled)));
    assert!(journal.phase >= ChangePhase::QuarantineRestored);
}

#[test]
fn rollback_journal_done_requires_snapshots() {
    let mut store = store_with_generations(2);
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    write_journal_done_without_snapshots(&store, &plan);
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
    assert_eq!(std::fs::read(store.profile_path("config.toml")).unwrap(),
               std::fs::read(store.generation_path(gen(1)).join("config.toml")).unwrap());
}

#[test]
fn open_replays_journal_before_host_resolution() {
    let mut store = store_with_generations(2);
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    write_partial_journal(&store, ChangeKind::Rollback, ChangePhase::ConfigRestored, gen(2), gen(1));
    drop(store);
    // open обязан довести журнал до trial/swap до возврата вызывающему.
    let store = Store::open(root_path(), profile("default"), BundleInventory::empty(), &opts()).unwrap();
    assert_eq!(store.current().unwrap(), Some(gen(1)));
    assert_journal_absent(&store);
}

#[test]
fn rollback_kill_at_lock_restored_with_re_enabled_applies_quarantine() {
    let mut store = store_with_generations(2);
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    // kill после lock, до quarantine_restored: журнал `lock_restored`, payload задан.
    write_partial_journal_with_quarantine(&store, ChangeKind::Rollback,
        ChangePhase::LockRestored, gen(2), gen(1), quarantine_after(plan.re_enabled.clone()));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
    assert!(report.quarantined.len() >= plan.re_enabled.len());
}

#[test]
fn rollback_recovers_from_kill_between_restores() {
    let mut store = store_with_generations(2);
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    write_partial_journal(&store, ChangeKind::Rollback, ChangePhase::ConfigRestored, gen(2), gen(1));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::Trial { generation, .. } if generation == gen(1)));
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
    assert_journal_absent(&store);
}

#[test]
fn rollback_journal_payload_restores_quarantine_after() {
    let mut store = store_with_generations(2);
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    write_partial_journal_with_quarantine(&store, ChangeKind::Rollback,
        ChangePhase::Prepared, gen(2), gen(1), quarantine_after(plan.re_enabled.clone()));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert_eq!(report.quarantined, quarantine_after(plan.re_enabled));
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
}

#[test]
fn rollback_requires_release_for_quarantined_plugin() {
    let mut store = store_with_generations(2);
    write_quarantine_raw(&store, &[entry("com.example.thirdparty", "1.0.0")]);
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    assert!(plan.re_enabled.contains(&plugin_ref("com.example.thirdparty", "1.0.0")));
    assert!(plan.requires_confirmation);
    // Без явного согласия карантин не снимается.
    assert!(matches!(store.rollback(&plan, false), Err(StoreError::ConfirmationRequired { .. })));
    // confirmed=true — согласие ровно с планом; journal пишет quarantine_after.
    let report = store.rollback(&plan, true).unwrap();
    assert!(report.quarantined.iter().all(|e| e.id.as_str() != "com.example.thirdparty"));
}

```


- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test boot rollback_restores_config`
Expected: FAIL — `cannot find function 'rollback_plan'`.

- [ ] **Step 3: Implement**

`journal.rs` — `PendingChange` 1 MiB, strict serde, `change_version: 1`, phases §6.2
(`quarantine_restored` — no-op, если набор равен), atomic write **до** первого изменения;
payload `quarantine`/`release`/`disable_third_party`/`rollback` §6.2. `rollback_plan` —
`Previous` = структурно валидный `parent_gen`, иначе `last_good`, иначе
`NoUsableGeneration`; `Generation(id)`/`LastGood` структурно §4.6; effective set под текущий
quarantine; `re_enabled`, `quarantine_hash(H(Q))`, `requires_confirmation`. `rollback`:
stale `plan.quarantine_hash` → `RollbackPlanStale`; `confirmed=true` — согласие ровно с планом,
`quarantine_after` снимает только `re_enabled`; без `confirmed` — `ConfirmationRequired`.
Восстановление из `generations/<to>/` — единственный источник обоих снимков;
`--restore-data` → `Unsupported`. `boot` шаг 3 — consume журнала до latch/trial; `phase ==
done`; или `last_good == to` **и** trial снят **и** живые config/lock равны снимкам `to` →
удалить журнал и продолжить Normal. `open` (F8) replay-ит durable журнал до возврата хосту.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test boot --test identity --test corrupt` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store .config/test-manifest.toml
git commit -m "feat(m3): журнальный откат config и lock, rollback_plan" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** откат перезаписывает пользовательский `config.toml`; защита —
подтверждение, текст §6.1, журнал, `data/` не трогается. Откат кода — revert; данные
пользователя в M3 store не пишутся. Human decision P4 (№1 §12.3) обязателен для закрытия.

---

### Task 10: `release`, `disable_third_party` и fail-closed база corrupt quarantine

**Files:**
- Modify: `src/quarantine.rs` (`quarantine`, `release`, `disable_third_party`)
- Modify: `src/safe_mode.rs` (`disable_third_party` action)
- Modify: `src/journal.rs` (payload/фазы release/disable)
- Modify: `tests/identity.rs`, `tests/corrupt.rs`, `tests/boot.rs`

**Interfaces:**
- Consumes: `QuarantineEntry`, `QuarantineReason`, `GenerationManifest`, `GenerationSpec`,
  `PendingChange`, `write_atomic`, `quarantine_hash`.
- Produces (`design/47 §1.3`, `§5.3`, `§6.2`, `§9.8`):

```rust
// QuarantineEntry/QuarantineReason произведены Task 1b (src/report.rs); Task 10 их
// использует и не переопределяет.

pub struct ActionOutcome {
    pub activation: Option<Activation>,   // None — активация не менялась
    pub skipped: Vec<SkippedPlugin>,      // optional, выключенные карантином
    pub warnings: Vec<StoreWarning>,
}
// Любой Some(activation) проходит eff(g,Q_after); required-конфликт -> SafeMode(QuarantineConflict).

impl Store {
    pub fn quarantine(&mut self, spec: Option<&GenerationSpec>, id: &PluginId,
                      version: PrefixVersion, reason: QuarantineReason)
        -> Result<ActionOutcome, StoreError>;
    pub fn release(&mut self, spec: Option<&GenerationSpec>, id: &PluginId,
                   version: PrefixVersion) -> Result<ActionOutcome, StoreError>;
    pub fn disable_third_party(&mut self, spec: Option<&GenerationSpec>)
        -> Result<SafeMode, StoreError>;
}
```

`disable_third_party` перечисляет id из объединения **всех** каталогов поколений
(включая `enabled=false`) и `Option<&GenerationSpec>`; каждый каталог структурно
валидируется, нечитаемый `generation.toml` durable помечается broken и действие
отказывается писать (неполный инвентарь); `quarantine_after` — **объединение** текущего
quarantine (включая ручные Builtin-записи) и всех `source != Builtin` с `UserSafeMode`;
журнал делает решение и снятие trial атомарными; если перечислять нечего —
`available=false`, `ActionUnavailable::NoThirdParty`. `release` снимает ровно
`(id, version)`; при corrupt `quarantine.json` сначала материализуется fail-closed база
(все non-Builtin из **полного** инвентаря: все поколения читаемы; `spec` допускается
`None`, если config битый), затем удаляется запрошенная запись; если хотя бы одно
поколение нечитаемо — `SafeMode(CorruptQuarantine)` и **ничего не пишется**; пустой/
частичный набор никогда не публикуется. `release` **не трогает trial/current**
(`trial_cancelled=false`, `activation: None`); `disable_third_party` снимает trial и
пишет `trial_cancelled=true` при наличии trial (`current_after=null`). `quarantine` — отдельное журналируемое
действие (kind `quarantine`): во время Trial оно снимает trial, durable возвращает
`current=current_after` (безопасный `last_good` или `null`) и только затем пишет запись;
если `last_good` конфликтует с новым
карантином — `current` удаляется, `SafeMode(QuarantineConflict)`. `quarantine`/`release`
используют журнал. `open` не удаляет corrupt `pending-change.json`: он оставляет файл, а
`boot` возвращает `SafeMode(CorruptJournal)`; release/disable/quarantine отказываются
писать при любом нечитаемом поколении (инвентарь неполон), помечая его broken.

**Latch (R-A):** `quarantine`/`release`/`rollback`/`disable_third_party` обязаны снимать
durable `Explicit`-запись (включая `failed_identity=None`) через `safe_mode::clear_latch`
даже тогда, когда перечислять нечего (`NoThirdParty`, пустой quarantine): решение действия
durable и journaled, и отсутствие записей не должно оставлять пользователя в safe mode без
доступного действия. `rollback` реализуется в Task 9, остальные — в Task 10; obligation
общая. Ручной аварийный выход задокументирован в `design/47 §5.3` (`safe_mode: null` в
`state/boot.json` при остановленном хосте).

- [ ] **Step 1: Write the failing tests**

Правило фикстур: `write_partial_journal` всегда заполняет `quarantine_after` полным
целевым набором (для `release` — текущий набор минус запись; для `disable` — union;
для `quarantine` — текущий плюс запись), иначе strict-recovery вернёт
`SafeMode(CorruptJournal)`, а не `JournalCompleted`. Тесты, которые проверяют именно
corrupt-journal, вызывают `write_partial_journal_without_payload` и ожидают
`CorruptJournal` (I21).

```rust
// tests/identity.rs
#[test]
fn release_journal_payload_recovers() {
    let mut store = store_in_safe_mode_with_quarantine(&[("com.example.a", "1.0.0"),
                                                          ("com.example.b", "1.0.0")]);
    write_partial_journal(&store, ChangeKind::Release, ChangePhase::Prepared,
                          None, None, Some(plugin_ref("com.example.a", "1.0.0")));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
    assert!(quarantined_ids(&report).contains("com.example.b"));
    assert!(!quarantined_ids(&report).contains("com.example.a"));
}

#[test]
fn corrupt_quarantine_release_one_keeps_others_quarantined() {
    let mut store = store_with_corrupt_quarantine_and_generations(&["com.example.a", "com.example.b"]);
    store.release(Some(&spec()), &plugin_id("com.example.a"), version("1.0.0")).unwrap();
    let written = read_quarantine(&store);
    assert!(!written.contains(&plugin_ref("com.example.a", "1.0.0")));
    assert!(written.contains(&plugin_ref("com.example.b", "1.0.0")));
    assert!(!written.is_empty()); // пустая карта не публикуется
}

#[test]
fn release_without_inventory_refuses() {
    let mut store = store_with_corrupt_quarantine_and_no_generations();
    let out = store.release(Some(&spec()), &plugin_id("com.example.a"), version("1.0.0")).unwrap();
    assert!(matches!(out.activation,
        Some(Activation::SafeMode(SafeMode { reason: SafeModeReason::CorruptQuarantine, .. }))));
    assert_no_quarantine_write(&store);
}

#[test]
fn release_from_corrupt_refuses_on_partial_inventory() {
    let mut store = store_with_corrupt_quarantine_and_one_unreadable_generation();
    let out = store.release(Some(&spec()), &plugin_id("com.example.a"), version("1.0.0")).unwrap();
    assert!(matches!(out.activation,
        Some(Activation::SafeMode(SafeMode { reason: SafeModeReason::CorruptQuarantine, .. }))));
    assert_no_quarantine_write(&store);
}

#[test]
fn action_return_is_quarantine_checked() {
    let mut store = store_with_trial_and_conflicting_last_good(gen(2));
    let out = store.quarantine(Some(&spec()), &plugin_id("com.example.thirdparty"),
                               version("1.0.0"), QuarantineReason::Manual).unwrap();
    assert!(matches!(out.activation,
        Some(Activation::SafeMode(SafeMode { reason: SafeModeReason::QuarantineConflict, .. }))));
    assert!(store.current().unwrap().is_none()); // конфликтный last_good не оставлен
}

#[test]
fn release_during_trial_returns_none() {
    let mut store = store_with_trial(gen(2), attempt: 0, current: gen(2));
    let out = store.release(Some(&spec()), &plugin_id("com.example.a"), version("1.0.0")).unwrap();
    assert!(out.activation.is_none());
    assert!(read_boot_marker_json(&store).unwrap().trial.is_some()); // release trial не трогает
}

#[test]
fn release_during_trial_preserves_trial_across_kill() {
    let mut store = store_with_trial(gen(2), attempt: 0, current: gen(2));
    // write_partial_journal заполняет quarantine_after (см. правило фикстур выше);
    // без payload recovery вернул бы CorruptJournal.
    write_partial_journal(&store, ChangeKind::Release, ChangePhase::DecisionWritten,
                          None, None, Some(plugin_ref("com.example.a", "1.0.0")));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(read_boot_marker_json(&store).unwrap().trial.is_some()); // trial сохранён
    assert!(matches!(report.activation, Activation::Trial { attempt: 1, .. }));
    assert_journal_absent(&store);
}

#[test]
fn disable_preserves_builtin_quarantine() {
    let mut store = store_with_manual_builtin_quarantine();
    store.disable_third_party(Some(&spec())).unwrap();
    let written = read_quarantine(&store);
    assert!(written.contains(&plugin_ref("com.android.builtin", "1.0.0"))); // ручная запись не потеряна
    assert!(written.contains(&plugin_ref("com.example.thirdparty", "1.0.0")));
}

#[test]
fn release_exact_version_only_keeps_other_version() {
    let mut store = store_with_quarantine_versions(&[("com.example.a", "1.0.0"),
                                                     ("com.example.a", "2.0.0")]);
    store.release(Some(&spec()), &plugin_id("com.example.a"), version("1.0.0")).unwrap();
    let written = read_quarantine(&store);
    assert!(!written.contains(&plugin_ref("com.example.a", "1.0.0")));
    assert!(written.contains(&plugin_ref("com.example.a", "2.0.0")));
}

#[test]
fn quarantine_journal_clears_trial_before_activation() {
    let mut store = store_with_trial(gen(2), attempt: 0, current: gen(2));
    store.quarantine(Some(&spec()), &plugin_id("com.example.thirdparty"), version("1.0.0"),
                     QuarantineReason::Manual).unwrap();
    assert_eq!(store.current().unwrap(), store.last_good().unwrap());
    assert!(read_boot_marker_json(&store).unwrap().trial.is_none());
}

#[test]
fn quarantine_is_journaled() {
    let mut store = store_with_current(gen(2));
    store.quarantine(Some(&spec()), &plugin_id("com.example.a"), version("1.0.0"),
                     QuarantineReason::Manual).unwrap();
    write_partial_journal(&store, ChangeKind::Quarantine, ChangePhase::Prepared,
                          None, None, Some(plugin_ref("com.example.a", "1.0.0")));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(quarantined_ids(&report).contains("com.example.a"));
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
}

#[test]
fn quarantine_decision_write_recovers() {
    let mut store = store_with_current(gen(2));
    store.quarantine(Some(&spec()), &plugin_id("com.example.a"), version("1.0.0"),
                     QuarantineReason::Manual).unwrap();
    write_partial_journal(&store, ChangeKind::Quarantine, ChangePhase::DecisionWritten,
                          None, None, Some(plugin_ref("com.example.a", "1.0.0")));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(quarantined_ids(&report).contains("com.example.a"));
    assert_journal_absent(&store);
}

#[test]
fn disable_during_trial_kill_matches_completed() {
    let mut store = store_with_trial_and_third_party(gen(2));
    store.disable_third_party(Some(&spec())).unwrap();
    assert!(read_boot_marker_json(&store).unwrap().trial.is_none()); // completed снимает trial
    let mut store = store_with_trial_and_third_party(gen(2));
    write_partial_journal(&store, ChangeKind::DisableThirdParty, ChangePhase::Prepared,
                          None, None, None);
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(read_boot_marker_json(&store).unwrap().trial.is_none()); // kill-recovery тоже
    assert!(recovered_contains(&report, RecoveryKind::JournalCompleted));
}

#[test]
fn release_clears_safe_mode_with_trial_returns_none() {
    let mut store = store_with_safe_mode_trial_and_quarantined_plugin();
    let out = store.release(Some(&spec()), &plugin_id("com.example.a"), version("1.0.0")).unwrap();
    assert!(out.activation.is_none()); // trial приоритетнее Normal
    assert!(read_boot_marker_json(&store).unwrap().trial.is_some());
}

#[test]
fn auto_quarantine_unions_existing() {
    let mut store = store_with_quarantine(&[("com.example.a", "1.0.0")]);
    fail_twice_to_safe_mode(&mut store, plugin_ref("com.example.b", "1.0.0")); // retry + abort
    let written = read_quarantine(&store);
    assert!(written.contains(&plugin_ref("com.example.a", "1.0.0"))); // не затёрт
    assert!(written.contains(&plugin_ref("com.example.b", "1.0.0")));
}

#[test]
fn quarantine_during_trial_cancels_and_commit_refused() {
    let mut store = store_with_trial(gen(2), attempt: 0, current: gen(2));
    let trial = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap().activation;
    store.quarantine(Some(&spec()), &plugin_id("com.example.thirdparty"), version("1.0.0"),
                     QuarantineReason::Manual).unwrap();
    assert_eq!(store.current().unwrap(), store.last_good().unwrap());
    assert!(matches!(store.commit(&trial).unwrap(),
                     Activation::SafeMode(SafeMode { reason: SafeModeReason::QuarantineConflict, .. })));
}

#[test]
fn disable_third_party_marks_unreadable_generation_broken() {
    let mut store = store_with_unreadable_generation();
    let sm = store.disable_third_party(Some(&spec())).unwrap();
    assert_eq!(sm.reason, SafeModeReason::CorruptQuarantine);
    assert!(broken_contains(&store, gen(1)));
}

#[test]
fn disable_then_rollback_keeps_third_party_disabled() {
    let mut store = store_with_third_party_generations(2);
    store.disable_third_party(Some(&spec())).unwrap();
    let plan = store.rollback_plan(RollbackTarget::Generation(gen(1)), None).unwrap();
    assert!(store.rollback(&plan, false).is_err()); // без подтверждения — отказ
    assert!(read_quarantine(&store).iter().any(|e| e.id.as_str() == "com.example.thirdparty"));
}

#[test]
fn disable_third_party_quarantines_every_non_bundled() {
    let mut store = store_with_bundled_and_third_party_generations();
    store.disable_third_party(Some(&spec())).unwrap();
    let written = read_quarantine(&store);
    assert!(written.contains(&plugin_ref("com.example.thirdparty", "1.0.0")));
    assert!(!written.contains(&plugin_ref("com.android.builtin", "1.0.0")));
}
```

```rust
// tests/boot.rs
#[test]
fn safe_mode_active_set_is_bundle_only() {
    let mut store = store_with_bundled_and_third_party_generations();
    let _ = store.disable_third_party(Some(&spec())).unwrap();
    let safe = store.enter_safe_mode().unwrap();
    // Explicit не sticky: boot после него не гарантирует SafeMode, поэтому
    // проверяем сам отчёт действия: disabled содержит только non-bundled.
    assert!(safe.disabled.iter().all(|d| d.id.as_str() != "com.android.builtin"));
    assert!(safe.disabled.iter().any(|d| d.id.as_str() == "com.example.thirdparty"));
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test identity corrupt_quarantine_release_one`
Expected: FAIL — `cannot find function 'release'`.

- [ ] **Step 3: Implement**

`quarantine.rs` — key `(PluginId, PrefixVersion)`; корректный файл: quarantined получает
`enabled=false` до `target_set_hash`, dependents → `DependencyDisabled`; corrupt →
`SafeMode(CorruptQuarantine)` и quarantined все non-Builtin; `release` — fail-closed база
§9.8, затем удаление ровно запрошенной записи; `disable_third_party` — полный набор; оба
через журнал (§6.2 payload), `decision_written` означает `quarantine.json` уже заменён.
`quarantine_hash` входит в identity, поэтому изменение quarantine создаёт новое поколение
и trial. Записи quarantine GC не удаляет.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test identity --test corrupt --test boot` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.
Run: `cargo run -q -p xtask -- verify --only forbidden_api` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store .config/test-manifest.toml
git commit -m "feat(m3): release, disable_third_party и fail-closed quarantine" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** release из corrupt-файла с пустой картой снял бы весь карантин;
тесты `corrupt_quarantine_release_one_keeps_others_quarantined` и
`release_without_inventory_refuses` — критические (C-N1/C-N2). Откат — revert;
`quarantine.json` temp.

---

### Task 11: GC — keep-set, достижимость, fail-closed, tombstone и trash

**Files:**
- Create: `src/gc.rs`
- Modify: `src/lib.rs` (re-export `gc`, `GcOptions`, `GcReport`)
- Create: `tests/gc.rs`
- Modify: `src/data.rs` (`--purge` → `Unsupported`)

**Interfaces:**
- Consumes: `GenerationManifest`, `GenerationId`, `Hash`, `PendingChange` (нет),
  `pins.json`, `quarantine.json`, `gc.json`, `write_atomic`, `Clock`.
- Produces (`design/47 §1.3`, `§7.1–7.5`):

```rust
pub struct GcOptions { pub artifact_grace_secs: u64, pub keep_recent: usize }
pub struct GcReport {
    pub removed_generations: Vec<GenerationId>,
    pub removed_artifacts: Vec<Hash>,
    pub removed_trees: Vec<Hash>,
    pub pending: Vec<PendingDeletion>,
    pub kept: Vec<KeepEntry>,
    pub freed_bytes: u64,
    pub errors: Vec<GcError>,
}
pub enum GcKind { Generation, Artifact, Tree }
pub struct PendingDeletion { pub kind: GcKind, pub key: String, pub marked_at_unix: u64 }
pub struct KeepEntry { pub kind: GcKind, pub key: String, pub reason: KeepReason }
pub enum KeepReason { Current, LastGood, Trial, Recent, Pinned }
pub struct GcError { pub path: PathBuf, pub code: &'static str, pub detail: String }

impl Store {
    pub fn gc(&mut self, options: &GcOptions) -> Result<GcReport, StoreError>;
}
```

Keep = `current` (структурно валиден), `last_good` (никогда не удаляется), `trial.target_gen`,
`keep_recent` (5) новейших структурно валидных, `pins.json`. Если keep-поколение не
читается — удаление деревьев/артефактов отменяется (`GcIncomplete`/warning). Reachable
trees — все `tree_hash` keep-поколений, включая `enabled=false`; reachable artifacts — по
`meta.json.tree_hash` + манифестные `artifact_hash`. Deletion set — свежий pending,
отфильтрованный свежим keep; старый tombstone не удаляет promoted generation. Удаление —
`rename` в `store/trash/<nonce>`, затем unlink; `NotFound` — успех; ошибка → `GcError`,
остальные продолжаются. `gc.json` пишется durable до удаления.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/gc.rs
#[test]
fn gc_never_removes_last_good_or_its_tree() {
    let mut store = store_with_generations(6);
    make_last_good(&store, gen(2));
    let report = store.gc(&gc_options()).unwrap();
    assert!(store.generation_path(gen(2)).exists());
    assert!(store.tree_path(tree_of(gen(2))).unwrap().exists());
    assert!(report.kept.iter().any(|k| k.kind == GcKind::Generation && k.reason == KeepReason::LastGood));
}

#[test]
fn gc_promoted_generation_survives_stale_tombstone() {
    let mut store = store_with_stale_tombstone_for(gen(3));
    make_current(&store, gen(3));
    let report = store.gc(&gc_options()).unwrap();
    assert!(store.generation_path(gen(3)).exists());
    assert!(!report.removed_generations.contains(&gen(3)));
}

#[test]
fn corrupt_pins_aborts_gc() {
    let mut store = store_with_corrupt_pins();
    // §7.2: corrupt truth -> GcReport.errors, fail-closed; Err не используется.
    let report = store.gc(&gc_options()).unwrap();
    assert!(!report.errors.is_empty());
    assert_no_tree_or_artifact_removed(&store);
}

#[test]
fn unreadable_keep_generation_preserves_trees() {
    let mut store = store_with_generations(6);
    corrupt_generation_toml(&store, gen(1));
    let err = store.gc(&gc_options()).unwrap_err();
    assert!(matches!(err, StoreError::GcIncomplete { .. }));
    assert_no_tree_or_artifact_removed(&store);
}

#[test]
fn gc_grace_boundaries() {
    let mut store = store_with_unreachable_artifact(marked_at_unix: now() - 7 * 86_400);
    let first = store.gc(&gc_options()).unwrap();
    assert!(first.removed_artifacts.is_empty());
    assert!(!first.pending.is_empty());
    advance_clock(7 * 86_400);
    let second = store.gc(&gc_options()).unwrap();
    assert!(!second.removed_artifacts.is_empty());
}

#[test]
fn gc_clock_back_no_early_delete() {
    let mut store = store_with_unreachable_artifact(marked_at_unix: now() + 86_400);
    let report = store.gc(&gc_options()).unwrap();
    assert!(report.removed_artifacts.is_empty()); // saturating_sub → 0
}

#[test]
fn gc_never_touches_plugin_data() {
    // Публичного purge/purge_data нет (§1.3); `--purge` — M6. Здесь доказываем,
    // что GC не заходит в data/.
    let mut store = store_with_data_file();
    store.gc(&gc_options()).unwrap();
    assert!(store.data_dir(&plugin_id("com.example.a")).unwrap().join("blob.bin").exists());
}

#[test]
fn gc_while_open_does_not_self_block() {
    let mut store = store_with_generations(3);
    store.gc(&gc_options()).unwrap(); // тот же Store, без второго open
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test gc gc_promoted_generation`
Expected: FAIL — `cannot find function 'gc'` / `GcReport`.

- [ ] **Step 3: Implement**

`gc.rs` — keep/reachable §7.1, fail-closed §7.2, tombstone/trash §7.3, `GcReport` §7.5.
`keep_recent = 5` новейших структурно валидных; `last_good` — исключение из достижимости
и не удаляется никогда. `pins.json` читается fail-closed; API pins в M3 нет.
`quarantine.json` не влияет на keep поколений; записи quarantine не удаляются.
`data/` не посещается. `gc.json` — bounded 1 MiB, atomic; corrupt → пересчитать pending с
нуля. `artifact_grace_secs` по умолчанию `7 * 86_400`; грация по `marked_at_unix`, не mtime;
`elapsed = now.saturating_sub(marked_at)`. `gc_while_open` не берёт второй flock.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test gc` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.
Run: `cargo run -q -p xtask -- verify --only forbidden_api` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store .config/test-manifest.toml
git commit -m "feat(m3): GC с keep-set, fail-closed и trash" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** GC удаляет поколения и деревья; `last_good` — единственное
исключение, тесты `gc_never_removes_last_good_or_its_tree` и
`gc_promoted_generation_survives_stale_tombstone` блокируют. Откат — revert; удалённое в
`store/` — кеш, повторно устанавливается; `data/` не трогается.

---

### Task 12: диагностика и экспорт

**Files:**
- Modify: `src/safe_mode.rs` (`export_diagnostics`)
- Create: `tests/report.rs` (diagnostics-часть)
- Modify: `src/lib.rs` (re-export)
- Create: `tests/fixtures/diagnostics_sentinel.json` (секрет-сентинел)

**Interfaces:**
- Consumes: `BootReport`, `GenerationManifest`, `QuarantineEntry`, `FailureRecord`,
  `SafeRelPath`, `write_atomic`/`create_new`, `Clock`.
- Produces (`design/47 §1.3`, `§5.3`, `§9.7`):

```rust
impl Store {
    pub fn export_diagnostics(&self, path: &Path) -> Result<(), StoreError>;
}
```

Один JSON: версии, boot, поколения, quarantine, последний failure, инвентарь. Allowlist
полей; секреты редактируются; `$APP_DATA` внутри запрещён (`DiagnosticsRefused`); файл
0600; открытие `create_new` (существующий не перезаписывается); источник «последних
ошибок» — `boot.json.last_failure` + `broken/*.json` + инвентарь, не лог.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/report.rs
#[test]
fn diagnostics_redacts_sentinel_secret() {
    let store = store_with_secret("SENTINEL-SECRET-42");
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("diag.json"); // ещё не существует: create_new
    store.export_diagnostics(&out).unwrap();
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(!text.contains("SENTINEL-SECRET-42"));
    assert!(text.contains("[redacted]"));
}

#[test]
fn diagnostics_allowlisted_fields_only() {
    let text = export_text(&store_with_full_state());
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_allowed_keys(&json);        // список §9.7
    assert!(!json.get("config_toml").is_some());
    assert!(!json.get("private_key").is_some());
}

#[test]
fn diagnostics_export_refuses_app_data_path() {
    let store = seeded_store();
    let inside = store.root().join("diagnostics.json");
    assert_eq!(store.export_diagnostics(&inside),
               Err(StoreError::DiagnosticsRefused));
    assert!(!inside.exists());
}

#[test]
fn diagnostics_file_mode_0600() {
    let store = seeded_store();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("diag.json");
    store.export_diagnostics(&out).unwrap();
    assert_eq!(mode(&out) & 0o777, 0o600);
}

#[test]
fn diagnostics_refuses_existing_file() {
    let store = seeded_store();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("diag.json");
    std::fs::write(&out, b"occupied").unwrap();
    assert_eq!(store.export_diagnostics(&out), Err(StoreError::DiagnosticsRefused));
}

#[test]
fn diagnostics_last_errors_source_defined() {
    let store = store_with_broken_and_failure();
    let json = export_json(&store);
    assert!(json["last_failure"].is_object());
    assert!(json["broken"].as_array().unwrap().len() == 1);
    assert!(json.get("health_log").is_none());
}

// export_file_mode_0600 был дубликатом diagnostics_file_mode_0600 — один тест, один запуск.
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-store --test report diagnostics_redacts`
Expected: FAIL — `cannot find function 'export_diagnostics'`.

- [ ] **Step 3: Implement**

`export_diagnostics` — allowlist §9.7, редакция секретов, отказ внутрь `$APP_DATA`,
`OpenOptions::new().write(true).create_new(true).mode(0o600)`; ошибка существующего файла
— `DiagnosticsRefused`; `serde_json::to_vec` bounded; никаких `println!`. `create_new`
закрывает TOCTOU-перезапись. `boot.json.last_failure` и `broken/*.json` — единственный
источник ошибок; `health.log` в M3 нет.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-store --test report` → PASS.
Run: `cargo run -q -p xtask -- verify --only forbidden_api` → ok.
Run: `cargo run -q -p xtask -- verify --only imports` → ok.

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store .config/test-manifest.toml
git commit -m "feat(m3): диагностика с allowlist и редакцией секретов" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** утечка секрета в диагностику; сентинел-тест и allowlist блокируют.
Откат — revert; файл создаётся только по явному пути.

---

### Task 13: host adapter и общие контракты compose

**Files:**
- Create: `contracts/fixtures/store/host_adapter.tsv` (векторы §8.1a)
- Create: `crates/fastform-conformance/tests/host_adapter.rs`
- Create: `crates/fastform-conformance/tests/locking.rs` (`locking_two_processes`)
- Create: `crates/fastform-compose/tests/store_contract.rs`
- Create: `crates/fastform-compose/tests/host_pipeline.rs`
- Modify: `crates/fastform-conformance/Cargo.toml` (вернуть dev-deps `fastform-store`/`fastform-compose`, убранные в Task 1 fix)
- Modify: `crates/fastform-compose/src/manifest.rs` (общая проекция, если её нет)

**Interfaces:**
- Consumes: `fastform_store::{parse_plugin_ref, parse_interface_ref, TargetSet,
  GenerationSpec, GenerationPlugin, SourceClass}`, `fastform_compose::{Config, Lock,
  Manifest, Preset}`, `contracts/fixtures/store/*.tsv`.
- Produces:
  - `fastform-conformance/tests/host_adapter.rs` — lock-fixture → `GenerationSpec` e2e без
    линковки compose в store;
  - compose-стороны общих фикстур: `store_contract.rs` (capability projection,
    `SafeRelPath`), `host_pipeline.rs` (`--frozen`, `non_full_preset_rejected`).

- [ ] **Step 1: Write the failing tests**

```rust
// crates/fastform-conformance/tests/host_adapter.rs
#[test]
fn host_adapter_vectors() {
    let spec = build_spec_from_fixture("contracts/fixtures/store/host_adapter.tsv");
    let parsed = fastform_store::parse_plugin_ref("com.example.a@1.2.3").unwrap();
    assert_eq!(parsed.version, PrefixVersion::new(1, 2, 3));
    assert_eq!(spec.target.plugins().len(), 2);
    assert!(spec.validate().is_ok());
}
```

```rust
// crates/fastform-compose/tests/store_contract.rs
#[test]
fn safe_rel_path_vectors() {
    for row in read_tsv("contracts/fixtures/store/safe_rel_path.tsv") {
        assert_eq!(ComposeSafeRelPath::parse(&row.input).is_ok(), row.accept);
    }
}

#[test]
fn capability_projection_vectors() {
    for row in read_tsv("contracts/fixtures/store/capability_projection.tsv") {
        assert_eq!(compose_projection(&row.toml), row.expected);
    }
}
```

```rust
// crates/fastform-compose/tests/host_pipeline.rs
#[test]
fn frozen_mismatch_fails_before_boot() {
    let pipeline = fixture_pipeline_with_stale_lock();
    assert!(matches!(pipeline.boot(frozen()), Err(HostError::FrozenMismatch { .. })));
    assert!(!pipeline.boot_reached_store());
}

#[test]
fn boot_never_writes_lock() {
    let before = std::fs::read(lock_path()).unwrap();
    fixture_pipeline().boot(default()).unwrap();
    assert_eq!(std::fs::read(lock_path()).unwrap(), before);
}

#[test]
fn non_full_preset_rejected() {
    let pipeline = fixture_with_preset("minimal");
    assert_eq!(pipeline.resolve(), Err(HostError::Unsupported { what: "preset" }));
    assert!(pipeline.spec_built().is_none());
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p fastform-conformance --test host_adapter`
Expected: FAIL — `cannot find function 'build_spec_from_fixture'`.

Run: `cargo test -p fastform-compose --test store_contract`
Expected: FAIL — `no test target store_contract`.

- [ ] **Step 3: Implement**

Conformance-адаптер использует compose только в dev-dependencies; store не линкует compose.
Грамматика `id@v`/`ns:name@v` — `fastform_store::host_adapter` (Task 3); отсутствие `@` —
ошибка до `install_artifact`. Compose-тесты читают те же TSV, что store; расхождение любой
стороны с фикстурой — падение. `host_pipeline.rs` — только хост-режимы §8.3/§8.2; store
не видит preset и не пишет lock. `store_contract.rs` — общая проекция `[capabilities]` +
`[permissions]` и `SafeRelPath`; `optional_dependencies` — отдельный список.

- [ ] **Step 4: Verify**

Run: `cargo nextest run -p fastform-conformance --test host_adapter` → PASS.
Run: `cargo nextest run -p fastform-compose --test store_contract --test host_pipeline` → PASS.
Run: `cargo run -q -p xtask -- verify --only imports` → ok (store не получает compose).
Run: `cargo tree -p fastform-store -e normal` → нет `fastform-compose`.

- [ ] **Step 5: Commit**

```bash
git add contracts/fixtures/store crates/fastform-conformance crates/fastform-compose .config/test-manifest.toml
git commit -m "test(m3): host adapter, общие фикстуры и frozen/preset" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** адаптер, читающий lock в store, нарушил бы inputs-only; `imports` и
`cargo tree` блокируют. Откат — revert; контрактные фикстуры не golden.

---

### Task 14: crash-harness — 30 точек, `kill -9` × 100, CSV и boot verify

**Files:**
- Create: `src/failpoint.rs`, `src/fixtures.rs`, `src/bin/fastform-store-crash.rs`
- Modify: `src/atomic.rs`, `src/install.rs`, `src/boot.rs`, `src/journal.rs`, `src/gc.rs`
  (вставка `failpoint::hit`)
- Create: `crates/fastform-conformance/tests/kill9.rs`, `tests/boot_verify.rs`
- Modify: `crates/fastform-conformance/Cargo.toml` (dev-deps `fastform-store`/`fastform-compose` уже возвращены в Task 13; здесь только target'ы)
- Create: `reports/store/kill9_<target>.csv`, `boot_verify_<target>.csv`
- Modify: `Cargo.toml` (`[[bin]] required-features`, feature `crash-harness`)
- Modify: `mise.toml` (только если Task 0 оставил заглушку)

**Interfaces:**
- Consumes: все durable-точки задач 5–11; `FixedClock`, `BundleInventory` из фикстуры,
  `SignaturePolicy::AcceptAll` (только feature).
- Produces (`design/47 §10.2–10.6`):

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailPoint {
    BeforeStagingExtract, AfterStagingExtractFsync, BeforeTreePublish,
    AfterTreePublish, AfterArtifactPublish,
    BeforeGenerationTmpWrite, AfterGenerationTmpFsync, AfterGenerationRename,
    BeforeTrialWrite, AfterTrialWrite, BeforeCurrentSwap, AfterCurrentSwap,
    AfterBootReturn, AfterAbortCounterWrite,
    BeforeCommitMarker, AfterCommitMarker, BeforeLastGoodPointer, AfterLastGoodPointer,
    BeforeGcTombstoneWrite, AfterGcDelete,
    AfterRollbackConfigRestore, AfterRollbackLockRestore, AfterRollbackTrialWrite,
    AfterReleaseJournalWrite, AfterRollbackQuarantineWrite, AfterReleaseDecisionWrite,
    AfterQuarantineJournalWrite, AfterAutoQuarantineWrite, AfterDisableDecisionWrite,
    AfterQuarantineDecisionWrite,
}

#[cfg(feature = "crash-harness")]
pub(crate) fn hit(point: FailPoint);          // без feature — no-op
pub fn seed(root: &Path) -> Result<Seed, StoreError>; // cfg(test/crash-harness)
```

`fastform-store-crash --root <tmp> --profile default --op <op> --failpoint <point>
--host-outcome success|fail|fail-twice`: сеет/открывает store, доходит до точки, пишет
`READY <point>\n` через `std::io::Write` и блокируется на stdin. Родитель читает строку,
`Child::kill()` (SIGKILL), `wait()`, открывает store в том же root и проверяет инварианты
§10.4. Watchdog 10 с; `kill -9` в любой точке — смерть между durable-записями.
Режим отчёта: `fastform-store-crash --report --root <tmp> [--profile default]` открывает
профиль через `Store::open_for_report`, строит `BootReport` из durable state
(`Store::read_report`, без boot-мутаций) и печатает `render_report` через
`std::io::Write`; нечитаемое состояние — ненулевой exit. `--help` печатает обе формы.

- [ ] **Step 1: Write the failing tests**

```rust
// crates/fastform-conformance/tests/kill9.rs
#[test]
fn kill9_matrix_covers_all_30_points() {
    assert_eq!(FAILPOINTS.len(), 30);
    assert_eq!(OPS.len(), 9); // install, boot, commit, abort, rollback, release, quarantine, gc, disable
    for point in FAILPOINTS { assert_eq!(points_for_op(point).len(), 1); }
}

#[test]
fn kill9_every_point_recovers_to_old_new_or_safe() {
    let iterations = kill9_iterations();       // KILL9_ITERATIONS, default 100
    for point in selected_points() {
        for iteration in 0..iterations {
            let run = run_one(point, iteration); // seed, spawn, READY, SIGKILL, recovery
            assert!(run.recovered.is_ok(), "{point} #{iteration}: {run:?}");
            assert!(matches!(run.kind, Outcome::Old | Outcome::New | Outcome::Safe(_)));
            assert_eq!(run.actual, run.expected, "{point} #{iteration}");
            assert_invariants(&run);            // §10.4.1–11
            write_csv_row("reports/store/kill9_<target>.csv", &run);
        }
    }
}
```

```rust
// crates/fastform-store/tests (inline в failpoint.rs)
#[test]
fn every_failpoint_hit_once() {
    for point in FailPoint::ALL {
        let counter = FailPoint::counter_for_test(point);
        hit(point);
        assert_eq!(counter.get(), 1, "{point:?}");
        hit(point);
        assert_eq!(counter.get(), 1); // hit идемпотентен по счётчику
    }
}
```

```rust
// crates/fastform-conformance/tests/boot_verify.rs
#[test]
#[ignore = "measures boot verification; run via mise run store-boot-verify"]
fn boot_verify_p99_within_budget() {
    let samples = measure_boot_verify(N);      // 100 прогонов, FixedClock
    let p99 = percentile(&samples, 99);
    write_boot_verify_csv(p99, &samples);
    assert!(p99 <= BOOT_VERIFY_BUDGET_US, "p99 {p99} > {BOOT_VERIFY_BUDGET_US}");
}
```

- [ ] **Step 2: Run and verify failure**

Run: `KILL9_POINTS=BeforeTrialWrite KILL9_ITERATIONS=1 cargo test -p fastform-conformance --test kill9`
Expected: FAIL — `cannot find function 'run_one'` / binary not found.

Run: `cargo test -p fastform-store --lib every_failpoint_hit_once`
Expected: FAIL — `cannot find type FailPoint`.

- [ ] **Step 3: Implement**

Точки строго из таблицы §10.3; `hit` вызывается один раз в каждой. `seed` — bundle
descriptor + подписанный demo-плагин + три community-плагина `alpha`/`beta`/`gamma`,
установленных из фабрикованных архивов через `Store::open_harness`/`AcceptAll` (разные
id/версии, чтобы release одного проверял, что остальные остаются quarantined) + baseline,
чей target set содержит все пять; приватного ключа нет, поэтому подпись этих трёх
пропускается только в harness-сторе (обычные тесты проверяют подпись через `TrustStore`).
`--op` — 9 операций; `release` использует `AfterReleaseJournalWrite`/`AfterReleaseDecisionWrite`;
`rollback` — четыре точки (`AfterRollbackQuarantineWrite` добавлена F1); `quarantine` —
`AfterQuarantineJournalWrite`/`AfterQuarantineDecisionWrite`, `disable` —
`AfterDisableDecisionWrite`, `abort` — `AfterAutoQuarantineWrite`. Драйвер собирает бинарь один раз:
`cargo build --locked -p fastform-store --features crash-harness --bin fastform-store-crash`,
ищет `target/<profile>/fastform-store-crash`, каждую итерацию пересеивает root. CSV — 13
колонок §10.6 (`point,iteration,outcome,expected,activation,current,last_good,
config_unchanged,commit_ok,next_boot,next_boot_new_generation,safe_mode_reason,
trial_attempt`); `next_boot` доказывает §10.4.7, `safe_mode_reason`/`trial_attempt` —
согласованность evidence. Re-run точки 11 на `trial(G, attempt=0), current=old` объявляет
`expected=SafeMode(CrashLoop, 2)`: первый recovery-boot убит после `attempt=1` до swap,
второй видит `attempt=1` и возвращает safe mode; это отдельные строки с тем же ключом
`point=BeforeCurrentSwap` внутри тех же 30 точек, поэтому различных ключей — 30, а
строк — `31 × N` (`2N` у `BeforeCurrentSwap`; гейт Task 15 это и требует). Новые
точки 25–30 объявлены в таблице §10.3 и не увеличивают счётчик сверх 30. `pending-change.json` — единственное исключение из
§10.4.8: durable журнал явного действия может снять safe mode, и это записано в CSV. `boot_verify` пишет `machine,os,toolchain,target,N,p50_us,
p95_us,p99_us,tree_count,tree_bytes`; бюджет — старт ≤ 400 мс (`design/41 §5.3`); при
превышении — отдельное решение D-10, не тихое.

- [ ] **Step 4: Verify**

Run: `KILL9_POINTS=BeforeTrialWrite,AfterTrialWrite,BeforeCurrentSwap KILL9_ITERATIONS=1 mise run store-kill9` → PASS (smoke).
Run: `KILL9_ITERATIONS=1 mise run store-kill9` → PASS (30 точек).
Run: `mise run store-kill9` → PASS (30 точек, 31N строк).
Run: `mise run store-boot-verify` → PASS, CSV записан.
Run: `cargo run -q -p xtask -- verify --only features` → ok (crash-harness не default).
Run: `cargo run -q -p xtask -- verify --only forbidden_api` → ok (`READY` через `Write`).

- [ ] **Step 5: Commit**

```bash
git add crates/fastform-store crates/fastform-conformance reports/store mise.toml .config/test-manifest.toml
git commit -m "test(m3): crash-harness 30 точек и 31N строк CSV" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** «зелёный» harness, который не убивает процесс или пропускает точку,
хуже отсутствия harness; `every_failpoint_hit_once`, watchdog и `kill9_matrix_covers_all_30_points`
блокируют. Откат — revert; CSV — артефакты прогона, не golden.

---

### Task 15: test-manifest, red-check, CI-обвязка и CSV отчётов

**Files:**
- Create: `xtask/src/store_tests_csv.rs` (или модуль в `xtask/src/main.rs`)
- Create: `xtask/tests/store_gates.rs`
- Modify: `.config/test-manifest.toml` (финальная генерация)
- Modify: `.config/tool-versions.toml` (`cargo-public-api`, если человек подтвердит pin)
- Modify: `mise.toml` (`store-tests` вызывает reporter)
- Create: `reports/store/tests_<target>.csv`

**Interfaces:**
- Consumes: nextest JUnit/JSON output; `xtask::manifest`; `cargo tree`/`cargo metadata`.
- Produces: CSV `suite,command,test_count,passed,failed,sha`; seeded-гейты:
  `store_manifest_covers_every_new_test`, `crash_harness_is_not_a_default_feature`,
  `normal_dependencies_exclude_compose_and_plugins`, `store_test_csv_schema`,
  `unreachable_pub_is_denied`.

- [ ] **Step 1: Write the failing tests**

```rust
// xtask/tests/store_gates.rs
#[test]
fn store_manifest_covers_every_new_test() {
    let manifest = read_manifest(".config/test-manifest.toml");
    for path in discover_tests("crates/fastform-store") {
        assert!(manifest.contains(&path), "{path}");
    }
}

#[test]
fn crash_harness_is_not_a_default_feature() {
    let cargo = read_toml("crates/fastform-store/Cargo.toml");
    assert_eq!(cargo["features"]["default"], Vec::<String>::new());
    assert_eq!(cargo["features"]["crash-harness"], Vec::<String>::new());
    // §10.7: release/CI-команды не включают feature.
    for file in ["mise.toml", ".github/workflows/ci.yml"] {
        assert!(!read_text(file).contains("crash-harness"), "{file}");
    }
}

#[test]
fn normal_dependencies_exclude_compose_and_plugins() {
    let tree = cargo_tree_normal("fastform-store");
    assert!(!tree.contains("fastform-compose"));
    assert!(!tree.contains("fastform-plugin-"));
    assert!(!tree.contains("fastform-core"));
}

#[test]
fn store_test_csv_schema() {
    let csv = read_csv("reports/store/tests_<target>.csv");
    assert_eq!(csv.header(), "suite,command,test_count,passed,failed,sha");
    for suite in ["boot", "corrupt", "gc", "identity", "signature", "path", "report",
                  "properties", "fresh_root", "locking", "host_adapter"] {
        assert_eq!(csv.rows_for(suite).len(), 1, "{suite}");
    }
}

#[test]
fn purge_is_unsupported() {
    // Отклонение (фиксируется в отчёте M3): §13 называет `purge_is_unsupported`, но CLI
    // в M3 нет, поэтому недостижимый `--purge` нечем вызвать. Доказываем отсутствие
    // операции в публичной поверхности; acceptance-строка помечается deviation.
    let api = cargo_public_api("fastform-store");
    assert!(!api.contains("purge"));
    assert!(!api.contains("restore_data")); // §6.1/B-#12: операции нет в M3
}

#[test]
fn kill9_csv_one_row_per_point_iteration() {
    let csv = read_csv("reports/store/kill9_<target>.csv");
    assert_eq!(csv.distinct("point").len(), 30);
    for point in csv.distinct("point") {
        // The declared re-run of BeforeCurrentSwap writes N more rows under the
        // same key: 100 normal + 100 re-run.
        let expected = if point == "BeforeCurrentSwap" { 200 } else { 100 };
        assert_eq!(csv.rows_for_point(&point).len(), expected, "{point}");
    }
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test store_gates normal_dependencies_exclude`
Expected: FAIL — `no test target store_gates` / CSV отсутствует.

- [ ] **Step 3: Implement**

`store-tests-csv` читает nextest JSON/JUnit, пишет строку на suite и `<sha>` (git HEAD).
`store-tests` = nextest + reporter. `test-manifest generate` фиксирует все тесты store;
`red-check` работает за счёт `NEW_CRATES` (Task 0). `crash-harness` не default проверяется
`features` + seeded-тест. `cargo tree -p fastform-store -e normal` не содержит compose,
core, plugins. `unreachable_pub` — workspace-lint, L2 clippy `-D warnings`; `cargo
public-api` snapshot добавляется только при подтверждённом pin (иначе — запись о
tooling-отклонении в report, не тихий пропуск). `cargo deny`/`shear` остаются зелёными.

- [ ] **Step 4: Verify**

Run: `cargo test -p xtask --test store_gates` → PASS.
Run: `cargo run -q -p xtask -- test-manifest check` → ok.
Run: `cargo run -q -p xtask -- red-check --test <new_test> --parent <M3-base> --out target/red.json` → ok.
Run: `mise run verify-l2` → exit 0.
Run: `mise run store-tests` → PASS, CSV записан.
Run: `cargo tree -p fastform-store -e normal` → без compose/core/plugins.

- [ ] **Step 5: Commit**

```bash
git add xtask .config mise.toml reports/store .config/test-manifest.toml
git commit -m "chore(m3): test-manifest, red-check и CSV отчётов store" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** reporter может «позеленить» упавший suite; `store_test_csv_schema` и
`test-manifest check` сверяют counts. Откат — revert; CSV пересоздаётся прогоном.

---

### Task 16: пакет M3 — `plan/milestones/M3.md`, задачи, отчёт, подпись

**Files:**
- Create: `plan/milestones/M3.md` (`status: review`, 18 задач, поля подписи)
- Create: `tasks/T-0020.md` … `tasks/T-0036.md` — по одной на Task 0–16
- Create: `xtask/tests/milestone_m3.rs`
- Create: `.superpowers/sdd/58-m3-store/report.md`
- Modify: `tasks/index.md` (через `xtask tasks index`), `.config/test-manifest.toml`

**Interfaces:**
- Produces: `plan/milestones/M3.md` с таблицей «порог / факт / вердикт / CSV / N»;
  задачи `T-0020…T-0036`; `report.md`; пересобранный `tasks/index.md`.
- Гейты: `xtask test-manifest check`, `xtask tasks check`, `xtask codegen --check`,
  `cargo test -p xtask --test milestone_m3`, `xtask agents check`.

- [ ] **Step 1: Write the failing tests**

```rust
// xtask/tests/milestone_m3.rs
#[test]
fn m3_milestone_lists_every_task_and_every_link_resolves() {
    let m = read_milestone("plan/milestones/M3.md");
    assert_eq!(m.task_rows().len(), 18);
    for row in m.task_rows() {
        assert!(Path::new(&format!("tasks/{}.md", row.id)).exists(), "{}", row.id);
    }
}

#[test]
fn plan_m3_numbers_cite_existing_csv() {
    let m = read_milestone("plan/milestones/M3.md");
    for number in m.number_rows() {
        if number.verdict == "not measured" {
            assert!(number.human_approved_reason.is_some(), "{}", number.text);
            continue;
        }
        assert!(number.csv_path.starts_with("reports/store/"), "{number:?}");
        let csv = std::fs::read_to_string(&number.csv_path).unwrap();
        assert!(csv.lines().count() > number.n);
        assert!(!number.verdict.is_empty());
    }
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test milestone_m3`
Expected: FAIL — `plan/milestones/M3.md` does not exist.

- [ ] **Step 3: Run the full contour**

Run: `mise run verify` → exit 0.
Run: `mise run verify-l2` → exit 0.
Run: `mise run test` → PASS.
Run: `mise run store-tests` → PASS, `reports/store/tests_*.csv`.
Run: `mise run store-kill9` → 30 точек, 31N строк, `reports/store/kill9_*.csv`.
Run: `mise run store-boot-verify` → p50/p95/p99, `reports/store/boot_verify_*.csv`.
Run: `cargo run -q -p xtask -- codegen --check` → ok.
Run: `cargo run -q -p xtask -- tasks check` → ok.
Run: `cargo run -q -p xtask -- agents check` → ok.

- [ ] **Step 4: Human gates**

- Подтвердить восемь решений §12.3 (P4, P6, ключи, bundle inventory, safe cuts, профиль,
  P9, P12). Без этого `M3.md` остаётся `status: review`.
- Создать dev-ключ `minisign -G -p ~/.config/fastform/dev/minisign.pub -s
  ~/.config/fastform/dev/minisign.key` (0600); приватный ключ не коммитится.
- Ревью golden BootReport и отчёта; подпись M3 человеком.

- [ ] **Step 5: Tasks, report, review**

Создать `T-0020…T-0037` (`milestone: M3`; задачи 0, 1, 1b, 2–16 — `done` с отчётами, T-0037 —
`review` до подписи; `depends_on`, `touches`, `acceptance`), пересобрать `tasks/index.md`,
написать `report.md`: обещано/сделано, числа из CSV, контракты и решения, риски, следующий
шаг. `report.md` фиксирует отклонения `purge_is_unsupported` и отсутствие `restore_data`
(нет CLI/операции в M3) с полем `approved_by` человека. Числа — только «порог / факт /
вердикт» со ссылкой на CSV и N. Свежий ревьюер + V2; дефекты — один фикс-раунд, scoped
re-review.

- [ ] **Step 6: Verify the package gates**

Run: `cargo test -p xtask --test milestone_m3` → PASS.
Run: `cargo run -q -p xtask -- tasks check` → ok.
Run: `cargo run -q -p xtask -- test-manifest check` → ok.
Run: `cargo run -q -p xtask -- codegen --check` → ok.

- [ ] **Step 7: Commit**

```bash
git add plan/milestones/M3.md tasks .superpowers/sdd/58-m3-store xtask .config/test-manifest.toml
git commit -m "docs(m3): приёмка store и отказоустойчивости" \
  -m "Co-Authored-By: Claude Code <noreply@anthropic.com>"
```

**Risks / rollback:** пакет без подписи не закрывает M3; откат — revert документационного
коммита. Числа без CSV не принимаются.

---

## Дополнительное покрытие r1

Закрывает I19. Каждый пункт — именованный тест в указанной задаче:

| Что | Задача | Тест |
|---|---|---|
| `boot_version > 1` | 6 | `boot_version_too_new_enters_safe_mode` |
| `FirstRun` | 6 | `fresh_root_returns_first_run` |
| `TrialExpired` (config исправлен) | 6 | `config_fix_expires_trial` |
| demotion `last_good` | 6 | `broken_last_good_is_demoted_once` |
| `open_for_report` не пишет | 4 | `open_for_report_refuses_mutators` |
| `store.dir_fsync` warning | 4 | `missing_dir_fsync_is_a_warning` |
| corrupt `pending-change.json` | 7 | `corrupt_journal_enters_safe_mode` |
| `FormatTooNew` на boot | 7 | `manifest_schema_2_rejected_at_boot` → broken + `SafeMode(NoUsableGeneration)`; `VersionTooNew` остаётся только для boot_version |
| GC fail-closed `gc/identities/meta/quarantine` | 11 | `gc_corrupt_truth_files_fail_closed` |
| `--restore-data` | 15 | public-api: нет `restore_data` (Task 15, `purge_is_unsupported`) |
| `reason=lock` | 6 | `lock_only_change_creates_reason_lock` |
| `NoThirdParty`/`available=false` | 10 | `disable_without_third_party_is_unavailable` |
| лимиты §2.3 вне архива | 3/6 | `state_file_limits`, `plugin_count_limit`, `interface_capability_limits` |
| identities cache recovery | 4 | `identities_cache_rebuilt_from_generations` |
| setuid/FIFO/socket | 2 | `special_file_modes_rejected` |
| report CSV gate body | 15 | `kill9_csv_one_row_per_point_iteration` |
| `TargetSet` API | 3 | тесты используют `Vec<GenerationPlugin>` + публичные функции, не поля |
| property: `boot.json` roundtrip | 6 (inline `src/boot.rs`) | `boot_json_roundtrip` |
| property: GC keep ≥ last_good | 11 | `gc_keep_never_below_last_good` |
| property: rollback не трогает `data/` | 9 | `rollback_plan_touches_no_data` |

Тела этих тестов принадлежат **Step 1 указанной в таблице задачи** (здесь сведены для
ревью; при реализации вставляются в её набор тестов). Helper'ы — из `tests/support.rs`:

```rust
#[test] fn boot_version_too_new_enters_safe_mode() {
    let mut store = store_with_boot_version(2);
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::VersionTooNew, .. })));
}
#[test] fn fresh_root_returns_first_run() {
    let mut store = fresh_store();
    let report = store.boot(&boot_options(), BootInput::Unresolved(Unresolved::NoProfile)).unwrap();
    assert!(matches!(report.activation, Activation::FirstRun));
}
#[test] fn config_fix_expires_trial() {
    let mut store = store_with_trial_and_changed_config(gen(2));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(recovered_contains(&report, RecoveryKind::TrialExpired));
}
#[test] fn broken_last_good_is_demoted_once() {
    let mut store = store_with_broken_last_good(gen(1));
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(recovered_contains(&report, RecoveryKind::LastGoodDemoted));
    let again = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(!recovered_contains(&again, RecoveryKind::LastGoodDemoted));
}
#[test] fn open_for_report_refuses_mutators() {
    let mut store = Store::open_for_report(root_path(), profile("default")).unwrap();
    assert!(matches!(store.enter_safe_mode(), Err(StoreError::Unsupported { .. } | StoreError::Invariant { .. })));
}
#[test] fn missing_dir_fsync_is_a_warning() {
    let report = store_on_fs_without_dir_fsync().boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(report.warnings.iter().any(|w| w.code == "store.dir_fsync"));
}
#[test] fn corrupt_journal_enters_safe_mode() {
    let mut store = store_with_corrupt_journal();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation, Activation::SafeMode(SafeMode { reason: SafeModeReason::CorruptJournal, .. })));
}
#[test] fn gc_corrupt_truth_files_fail_closed() {
    for setup in [corrupt_gc_json, corrupt_identities_json, corrupt_meta_json, corrupt_quarantine_json] {
        let mut store = setup();
        let report = store.gc(&gc_options()).unwrap();
        assert!(!report.errors.is_empty());
        assert_no_tree_or_artifact_removed(&store);
    }
}
// restore_data проверяется в Task 15 (`purge_is_unsupported`): в M3 нет
// публичной операции restore_data (§6.1/B-#12), это фиксируется в public-api snapshot.
#[test] fn lock_only_change_creates_reason_lock() {
    let mut store = store_with_current(gen(1));
    let spec = same_target_new_lock_hash();
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec)).unwrap();
    assert!(matches!(report.activation, Activation::Trial { .. }));
    assert_eq!(store.load_generation(store.current().unwrap().unwrap()).unwrap().reason, Reason::Lock);
}
#[test] fn disable_without_third_party_is_unavailable() {
    let safe = store_with_bundle_only().disable_third_party(Some(&spec())).unwrap();
    let action = safe.available_actions.iter()
        .find(|a| a.action == SafeAction::DisableThirdParty).unwrap();
    assert!(!action.available);
    assert_eq!(action.unavailable_reason, Some(ActionUnavailable::NoThirdParty));
}
#[test] fn state_file_limits() {
    for mut bad in [store_with_oversized_config(), store_with_oversized_lock(),
                store_with_oversized_generation_toml(), store_with_oversized_state()] {
        assert!(matches!(bad.boot(&boot_options(), BootInput::Resolved(&spec())),
                         Ok(r) if matches!(r.activation, Activation::SafeMode(_))));
    }
}
#[test] fn plugin_count_limit() {
    assert!(TargetSet::new(vec![plugin(); 4097]).is_err());
}
#[test] fn interface_capability_limits() {
    assert!(TargetSet::new(vec![plugin_with_interfaces(257)]).is_err());
}
#[test] fn identities_cache_rebuilt_from_generations() {
    let mut store = store_with_deleted_identities_cache();
    assert!(store.boot(&boot_options(), BootInput::Resolved(&spec())).is_ok());
    assert!(store.root().join("store/identities.json").exists());
}
#[test] fn special_file_modes_rejected() {
    assert!(matches!(extract_fixture("setuid.tar.zst"),
                     Err(StoreError::InvalidArchive { .. })));
    assert!(matches!(extract_fixture("fifo.tar.zst"),
                     Err(StoreError::InvalidArchive { .. })));
}
// boot_json_roundtrip — inline-тест в src/boot.rs (BootMarker pub(crate), §1.5):
// serde_json::to_string/from_str сохраняют все поля маркера.
#[test] fn gc_keep_never_below_last_good() {
    let mut store = store_with_gc_pressure();
    let report = store.gc(&gc_options()).unwrap();
    assert!(report.kept.iter().any(|k| k.kind == GcKind::Generation && k.key == gen(1).to_string()));
}
#[test] fn quarantine_current_after_exact() {
    let mut store = store_with_trial_and_conflicting_last_good(gen(2));
    // Журнал после завершённого действия удалён, поэтому проверяем recovery
    // незавершённого decision_written с current_after:null (точки 27/30).
    write_partial_journal_with_current(&store, ChangeKind::Quarantine,
        ChangePhase::DecisionWritten, Some(plugin_ref("com.example.thirdparty", "1.0.0")),
        None);
    let report = store.boot(&boot_options(), BootInput::Resolved(&spec())).unwrap();
    assert!(matches!(report.activation,
        Activation::SafeMode(SafeMode { reason: SafeModeReason::QuarantineConflict, .. })));
    assert_eq!(store.current().unwrap(), None); // current_after:null применён
}
#[test] fn rollback_plan_touches_no_data() {
    let plan = store_with_generations(2).rollback_plan(RollbackTarget::LastGood, None).unwrap();
    assert!(plan_operations(&plan).iter().all(|p| !p.starts_with("data/")));
}
```

## Out of scope

Скопировано из `design/47 §0.1`; реализация, которая тянет не-цель, отклоняется:

- WASM-рантайм, загрузка и исполнение плагинов, health check (его делает хост);
- сеть, канал, индекс и его подпись, T1/T2, `Channel`-активация;
- миграции данных, snapshot, `--restore-data`, `--purge`, tombstones данных, GC данных;
- UI, строки, локализация (M4); iCloud; Windows; несколько профилей; несколько процессов;
- `fastform lock`/`write_lock`, rate limiting, API pins, post-commit crash streak,
  `wit_hash`, power-loss durability, `F_FULLFSYNC`;
- `compose`/`core` в store; `Document`/`ChangeSet` в store; второй реестр плагинов.

## Self-Review

**Spec coverage.** `§0` → Goal/Out of scope/Global Constraints; `§1.1–1.6` → Tasks 1, 3, 4,
5, 13; `§2.1–2.5` → Task 4; `§3.1–3.5` → Tasks 2, 3, 5; `§4.1–4.9` → Tasks 6, 7, 8;
`§5.1–5.4` → Tasks 7, 8, 12; `§6.1–6.4` → Task 9; `§7.1–7.5` → Task 11; `§8.1–8.5` →
Task 13; `§9.1–9.8` → Tasks 2, 3, 5, 10, 12; `§10.1–10.7` → Tasks 0, 14, 15; `§11` →
File structure; `§12` → Prerequisites/Review Focus; `§13` → Task 16. Приложение A
(must-fix) распределено по задачам; Приложение C (safe cuts) — Out of scope.

**Type consistency.** `Hash`/`GenerationId`/`ProfileName`/`StoreError` — Task 1, используются
везде. `SafeRelPath`/`tree_hash` — Task 2, используются Tasks 3/5/6/13. `GenerationSpec`/
`TargetSet`/`GenerationPlugin`/`BundleInventory` — Task 3, используются Tasks 4–14;
`GenerationPlugin.interfaces` — `fastform_api::InterfaceRef` (`u16`), store своего типа не
заводит. `ActionOutcome` — Task 10.
`Store::open`/pointers/atomic — Task 4. `Artifact`/`TrustStore` — Task 5, используются
Tasks 6/14. `BootReport`/`Activation`/`SafeMode` — Tasks 6–8, используются Tasks 9–16.
`PendingChange`/`RollbackPlan` — Task 9, `QuarantineEntry` — Tasks 3/6/10/12/14.
`GcReport` — Task 11. `FailPoint`/`Seed` — Task 14. `host_adapter` — Tasks 3/13.

**Dependency order.** `0 → 1 → 1b → {2, 4} → 3 → 5 → 6 → 7 → 8 → {9, 10} → 11 → 12 →
13 → 14 → 15 → 16`; Task 13 может идти параллельно 9–12 после Task 5 (разные файлы), но не
более двух worktree (`design/44 §11`). Task 6 и 7 — один писатель `src/boot.rs`, только
последовательно. Task 10 после Task 8/9; Task 12 после Task 10. Task 14 — последний
интеграционный коммит перед гейтами.

**Named tests.** Все имена из `design/47 §10.5` распределены по первым наборам задач:
Task 1 — `profile_plugin_version_traversal_rejected`; Task 2 — `safe_rel_path_vectors`,
`manifest_path_escape_is_rejected`, `symlink_in_archive_is_rejected`,
`hardlink_in_archive_is_rejected`, `pax_xattr_in_archive_is_rejected`,
`case_collision_in_archive_is_rejected`, `zstd_bomb_rejected`, `entry_count_limit`,
`truncated_tree_file_is_hash_mismatch`, `tree_hash_invariant_to_signature_bytes`;
Task 3 — `interface_ref_u16_grammar`, `interface_ref_prefix_version_rejected`,
`capability_projection_vectors`, `capability_false_omitted`,
`capability_empty_array_omitted`, `permission_escalation_detected`,
`manifest_schema_2_rejected`, `manifest_schema_unknown_fields_within_schema_1`,
`api_level_mismatch_rejected_by_store`, `dependency_version_mismatch_rejected_by_store`,
`tampered_snapshot_bytes_are_rejected`, `historical_generation_loads`,
`host_adapter_vectors`; Task 4 — `state_dirs_mode_0700`, `generation_scan_six_digits_only`,
`garbage_current_falls_back_to_last_good`, `short_write_never_replaces_target`,
`atomic_write_orders_fsync_before_rename_and_parent_after`, `locking_second_open`,
`locking_two_processes`; Task 5 — `tree_symlink_rejected_after_install`, `signed_fixture_verifies_end_to_end`,
`signature_is_rejected_before_tree_install`, `unknown_signing_key_is_rejected`,
`corrupted_plugin_toml_fails_signature`, `artifact_hash_mismatch_is_rejected`,
`bundle_pin_mismatch_rejected`, `local_core_claim_rejected`, `channel_source_rejected`,
`allow_local_sources_false_rejects_before_generation_write`, `declarative_install_rejected`,
`static_rust_non_bundled_rejected`, `duplicate_id_version_different_tree_rejected`,
`lock_manifest_mismatch_rejected`, `corrupt_plugin_toml_in_tree_is_not_activated`;
Task 6 — `fallback_last_good_applies_current_quarantine`,
`quarantine_json_duplicate_records_rejected`,
`corrupt_generation_toml_falls_back_to_last_good`, `broken_generation_is_not_reused`,
`generation_exhausted`, `missing_tree_reextracts_from_artifact`,
`partial_tree_with_valid_artifact_reextracts`, `partial_tree_without_artifact_is_artifact_unavailable`,
`partial_tree_with_valid_artifact_reextracts_and_activates`,
`missing_store_reinstall_artifact_reactivates_same_generation`,
`bundle_descriptor_tree_installs_and_activates`, `quarantine_corrupt_fails_closed`,
`parseable_broken_returns_safe_mode_variants`, `manifest_schema_2_rejected_at_boot`,
`corrupt_boot_json_enters_safe_mode_and_writes_marker`,
`missing_boot_json_with_state_enters_safe_mode`, `oversized_boot_json_rejected`,
`identity_comment_only_edit_reuses_current`; Task 7 — `abort_builtin_failure_not_auto_quarantined`,
`commit_rechecks_required_dependents`, `required_dependent_of_quarantined_conflicts`,
`abort_auto_quarantine_keeps_trial_evidence`,
`broken_trial_fallback_applies_current_quarantine`, `trial_conflict_only_required_plugins`,
`commit_rechecks_quarantine`, `trial_recovery_applies_current_quarantine`
(Critical C-N1), `attempt_255_enters_safe_mode`, `abort_twice_same_attempt_is_noop`,
`two_in_process_failures_reach_safe_mode`, `kill_at_abort_counter_advances_exactly_once`,
`abort_normal_twice_does_not_reset_counter`, `abort_normal_with_existing_trial_is_noop`;
Task 8 — `safe_mode_explicit_boot_does_not_write`, `enter_safe_mode_writes_and_clears_trial`,
`golden_boot_report_safe_mode`; Task 9 — `rollback_plan_rejects_stale_quarantine_hash`,
`rollback_plan_incomplete_inventory_refuses`,
`rollback_forward_writes_quarantine_after`,
`rollback_kill_at_lock_restored_with_re_enabled_applies_quarantine`,
`rollback_journal_done_requires_snapshots`,
`open_replays_journal_before_host_resolution`,
`rollback_restores_config_and_lock_byte_for_byte`,
`confirmation_required_blocks_rollback`, `rollback_recovers_from_kill_between_restores`,
`rollback_journal_payload_restores_quarantine_after`,
`rollback_requires_release_for_quarantined_plugin` (Critical C-N1),
`disable_then_rollback_keeps_third_party_disabled`; Task 10 —
`action_return_is_quarantine_checked`, `release_during_trial_returns_none`,
`release_during_trial_preserves_trial_across_kill`, `disable_preserves_builtin_quarantine`,
`auto_quarantine_unions_existing`, `quarantine_decision_write_recovers`,
`disable_during_trial_kill_matches_completed`,
`release_clears_safe_mode_with_trial_returns_none`,
`release_from_corrupt_refuses_on_partial_inventory`,
`release_exact_version_only_keeps_other_version`,
`quarantine_journal_clears_trial_before_activation`,
`quarantine_is_journaled`, `quarantine_during_trial_cancels_and_commit_refused`,
`disable_third_party_marks_unreadable_generation_broken`,
`release_journal_payload_recovers`, `corrupt_quarantine_release_one_keeps_others_quarantined`
(Critical C-N2), `release_without_inventory_refuses`, `disable_third_party_quarantines_every_non_bundled`,
`safe_mode_active_set_is_bundle_only`; Task 11 — `gc_never_removes_last_good_or_its_tree`,
`gc_promoted_generation_survives_stale_tombstone`, `corrupt_pins_aborts_gc`,
`unreadable_keep_generation_preserves_trees`, `gc_grace_boundaries`,
`gc_clock_back_no_early_delete`, `gc_never_touches_plugin_data`,
`gc_while_open_does_not_self_block`; Task 12 — `diagnostics_redacts_sentinel_secret`,
`diagnostics_allowlisted_fields_only`, `diagnostics_export_refuses_app_data_path`,
`diagnostics_file_mode_0600`, `diagnostics_last_errors_source_defined`,
`export_file_mode_0600`; Task 13 — `host_adapter_vectors` (compose/conformance),
`safe_rel_path_vectors` (compose), `capability_projection_vectors` (compose),
`frozen_mismatch_fails_before_boot`, `boot_never_writes_lock`, `non_full_preset_rejected`;
Task 14 — `every_failpoint_hit_once`, `kill9_csv_one_row_per_point_iteration`,
`kill9_matrix_covers_all_30_points`; Task 15 — `store_manifest_covers_every_new_test`,
`crash_harness_is_not_a_default_feature`, `normal_dependencies_exclude_compose_and_plugins`,
`store_test_csv_schema`; Task 16 — `m3_milestone_lists_every_task_and_every_link_resolves`,
`plan_m3_numbers_cite_existing_csv`.

**Critical quarantine and cache-miss.** Два Critical-теста quarantine —
`trial_recovery_applies_current_quarantine` (Task 7) и
`corrupt_quarantine_release_one_keeps_others_quarantined` (Task 10); плюс
`rollback_requires_release_for_quarantined_plugin` и
`disable_then_rollback_keeps_third_party_disabled` (Task 9) закрывают C-N1. Cache-miss:
`missing_tree_reextracts_from_artifact`, `partial_tree_with_valid_artifact_reextracts`,
`partial_tree_without_artifact_is_artifact_unavailable`,
`partial_tree_with_valid_artifact_reextracts_and_activates`,
`missing_store_reinstall_artifact_reactivates_same_generation` (Task 6).

**Proportion.** План не переписывает алгоритмы `design/47`: boot — ссылка на §4.2, откат —
на §6.3, GC — на §7.3, crash-матрица — на §10.3. Код в плане — сигнатуры, тесты и команды.

## Next plan

M4 — UI и CLI: палитра, ластик, группы, save/open, настройки, `fastform lock` и
`--restore-data` по триггерам Приложения C. M4 начинается после подписи M3 и решений
U1–U8; `store` уже отдаёт `BootReport`, `RollbackPlan`, `SafeMode` и `export_diagnostics`.
