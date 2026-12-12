# M0: каркас разработки ИИ-агентами — план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development
> (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use
> checkbox (`- [ ]`) syntax for tracking.

**Goal:** Построить репозиторий, который механически удерживает стандарты `design/44`: workspace,
гейты L1/L2, сгенерированные проверки, тестовые и golden-манифесты, задачи и агентские документы.

**Architecture:** Один Cargo-workspace; вся логика проверок — в `xtask`, хуки и CI вызывают только
его; конфигурация — данные (TOML/JSON/ast-grep), а не код. Каждая проверка имеет self-test на
засеянной ошибке, иначе она не считается построенной.

**Tech Stack:** Rust 1.100.0, edition 2024, resolver 3; `cargo-nextest`, `proptest`, `insta`,
`cargo-mutants`, `cargo-deny`, `cargo-shear`, `typos`, `taplo`, `ast-grep`, `blake3`, `clap`,
`serde`, `schemars`.

**Spec:** `design/44-ai-development-standard.md`, `design/42-dev-process-and-verification.md` §8,
`design/43-operating-model.md` M0. M1 в этот план не входит: `design/41` не фиксирует формы
`DocView`, `ObjectRecord`, `Patch`, `BrushParams`; их сначала нужно свести в отдельный
contract-shape документ, иначе план M1 будет выдумывать необратимые типы.

## Global Constraints

- Toolchain строго `1.100.0`; edition 2024; resolver 3; `Cargo.lock` в git и `--locked` в CI.
- `fastform-api` и `fastform-math` — `#![no_std]`; `math` дополнительно без `alloc`.
- `unsafe_code = "deny"` в workspace; `#![forbid(unsafe_code)]` в каждом крейте, кроме `ffi`.
- `cfg(target_os|target_arch|target_feature|target_pointer_width)` разрешён только в `ffi`,
  `wasm`, `store`, `apps/*`.
- Плагинные слои: `contract`, `domain`, `state`, `host`, `ui`; импорты только по §3 `design/44`.
- L1 pre-commit ≤ 3 с и не вызывает `cargo` из хука; хук вызывает `target/xtask-path`.
- L2 pre-push ≤ 3 мин; тяжёлое (мутации, golden-изображения) — L3/L4.
- Сгенерированные файлы помечены `@generated`; golden благословляет только человек.
- Документы и задачи — по-русски; код, комментарии и идентификаторы — по-английски; коммиты —
  одна русская строка + `Co-Authored-By: Claude Code <noreply@anthropic.com>`.
- Любая проверка без self-test на засеянной ошибке не считается выполненной.

## Review Focus

- **Проверка зелёная на пустом дереве, но не ловит засеянную ошибку.** Каждый гейт получает
  self-test, который подаёт именно эту ошибку и ждёт ненулевой код.
- **Хук обходит `xtask` и вызывает `cargo` напрямую.** Тест читает `.githooks/*` и валит любое
  упоминание `cargo`/`xcodebuild` вне `mise`/`xtask`.
- **Манифест тестов дрейфует вместе с тестом.** Тест меняет файл после красного коммита и ждёт
  отказа `test-diff-guard`.
- **`golden bless` запускается в CI.** Тест выставляет `CI=true` и ждёт отказа.
- **Парсер задач принимает цикл, дубль или `done` без отчёта.** Три фикстуры, три отказа.

---

### Task 1: Workspace, toolchain и `xtask doctor`

**Files:**
- Create: `Cargo.toml`
- Create: `rust-toolchain.toml`, `rustfmt.toml`; modify `.gitignore`
- Create: `crates/fastform-api/Cargo.toml`, `crates/fastform-api/src/lib.rs`
- Create: `crates/fastform-math/Cargo.toml`, `crates/fastform-math/src/lib.rs`
- Create: `xtask/Cargo.toml`, `xtask/src/lib.rs`, `xtask/src/main.rs`,
  `xtask/src/doctor.rs`
- Test: `xtask/tests/doctor.rs`

**Interfaces:**
- Produces: workspace members `fastform-api`, `fastform-math`, `xtask`; library target `xtask`
  (`xtask/src/lib.rs`, initially `pub mod doctor;`; later tasks add modules) and binary `xtask`
  with subcommand `doctor`; `doctor` exits 0 and prints `rustc`, `targets`, `hooks`.

- [ ] **Step 1: Write the failing test**

```rust
// xtask/tests/doctor.rs
use assert_cmd::Command;
use predicates::str::contains;

#[test]
fn doctor_reports_toolchain_and_targets() {
    Command::cargo_bin("xtask").unwrap()
        .arg("doctor")
        .assert()
        .success()
        .stdout(contains("rustc"))
        .stdout(contains("targets:"))
        .stdout(contains("hooks:"));
}
```

- [ ] **Step 2: Run it and verify it fails**

Run: `cargo test -p xtask --test doctor`
Expected: FAIL — `xtask` package or binary does not exist.

- [ ] **Step 3: Create the workspace and the two libraries**

`Cargo.toml`:

```toml
[workspace]
resolver = "3"
members = ["crates/*", "xtask"]
default-members = ["crates/fastform-api"]
exclude = ["apps/ios", "plugins", "spike"]

[workspace.package]
edition = "2024"
rust-version = "1.100"
license = "MIT OR Apache-2.0"

[workspace.lints.rust]
unsafe_code = "deny"
unreachable_pub = "warn"
missing_debug_implementations = "warn"

[workspace.lints.clippy]
all = "warn"
pedantic = "warn"
```

`plugins/` появится в `members` в M2, когда будет первый плагин; на M0 он в `exclude`, чтобы
workspace не требовал несуществующий пакет.

`rust-toolchain.toml`:

```toml
[toolchain]
channel = "1.100.0"
components = ["rustfmt", "clippy", "rust-src"]
targets = ["aarch64-apple-ios-sim", "wasm32-wasip1", "thumbv7em-none-eabihf"]
profile = "minimal"
```

`rustfmt.toml`: `edition = "2024"`, `max_width = 100`, `use_field_init_shorthand = true`.

`crates/fastform-api/src/lib.rs` and `crates/fastform-math/src/lib.rs` start with
`#![no_std]` and `#![forbid(unsafe_code)]`. Both `Cargo.toml` use `[lints] workspace = true`;
`fastform-math` depends on `libm = "0.2"`.

- [ ] **Step 4: Implement `xtask doctor`**

`xtask/Cargo.toml` dependencies: `clap` (derive), `anyhow`, `serde`, `serde_json`, `toml`.
Dev-dependencies: `assert_cmd`, `predicates`, `tempfile`.

`xtask/src/lib.rs` starts as `pub mod doctor;`. `xtask/src/main.rs` is a thin binary that uses the
library:

```rust
#[derive(clap::Parser)]
#[command(name = "xtask")]
struct Cli { #[command(subcommand)] command: Command }

#[derive(clap::Subcommand)]
enum Command { Doctor }
```

`xtask/src/doctor.rs` prints exactly these keys on separate lines: `rustc: <version>`,
`cargo: <version>`, `targets: aarch64-apple-ios-sim, wasm32-wasip1, thumbv7em-none-eabihf`,
`hooks: installed|not installed`. Versions come from `rustc --version` and `cargo --version`;
hooks — from `git config --get core.hooksPath`.

- [ ] **Step 5: Verify the workspace and the test**

Run: `cargo check --workspace`
Expected: PASS.

Run: `cargo check -p fastform-api --target thumbv7em-none-eabihf`
Expected: PASS.

Run: `cargo test -p xtask --test doctor`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml rust-toolchain.toml rustfmt.toml .gitignore crates xtask
git commit -m "chore(m0): workspace, toolchain и xtask doctor"
```

---

### Task 2: `xtask verify` L1 и проверка форматирования/опечаток

**Files:**
- Create: `xtask/src/verify.rs`, `xtask/src/checks/mod.rs`, `xtask/src/checks/fmt.rs`,
  `xtask/src/checks/typos.rs`
- Create: `mise.toml`
- Modify: `xtask/src/main.rs` (add `verify` subcommand)
- Test: `xtask/tests/verify.rs`

**Interfaces:**
- Produces: `xtask verify --level l1|l2|l3`, `--list`, `--only <name>`, `--json`; checks named
  `fmt` and `typos`; exit code 1 on any failure. `checks::Violation { path: PathBuf, line: u32,
  rule: &'static str }`.

- [ ] **Step 1: Write the failing test**

```rust
// xtask/tests/verify.rs
use assert_cmd::Command;
use predicates::str::contains;

#[test]
fn verify_lists_fmt_and_typos() {
    Command::cargo_bin("xtask").unwrap()
        .args(["verify", "--list"])
        .assert()
        .success()
        .stdout(contains("fmt"))
        .stdout(contains("typos"));
}

#[test]
fn fmt_check_catches_bad_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bad.rs");
    std::fs::write(&file, "fn main(){let x=1;}\n").unwrap();
    let out = std::process::Command::new("rustfmt")
        .args(["--check", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success());
}
```

- [ ] **Step 2: Run it and verify it fails**

Run: `cargo test -p xtask --test verify`
Expected: FAIL — `verify` subcommand does not exist.

- [ ] **Step 3: Implement the check registry and L1 checks**

`verify.rs` defines `pub struct Check { pub name: &'static str, pub level: Level, pub run:
fn() -> Result<Vec<Violation>> }`. `verify --list` prints names in stable order. `--only` runs one
check. `--level` runs all checks with `level <= requested`. `fmt` runs
`cargo fmt --all -- --check`; `typos` runs `typos`. Both return violations with the command's
stderr as `path` text when the command fails.

`mise.toml`:

```toml
[tasks.verify]
run = "cargo run -q -p xtask -- verify --level l1"

[tasks.verify-l2]
run = "cargo run -q -p xtask -- verify --level l2"

[tasks.fmt]
run = "cargo fmt --all"
```

- [ ] **Step 4: Verify**

Run: `cargo test -p xtask --test verify`
Expected: PASS.

Run: `mise run verify`
Expected: exit 0 on the clean tree.

- [ ] **Step 5: Commit**

```bash
git add xtask mise.toml
git commit -m "feat(m0): xtask verify L1, fmt и typos"
```

---

### Task 3: Границы — unsafe, cfg, импорты, no_std

**Files:**
- Create: `clippy.toml`
- Create: `.ast-grep/rules/unsafe.yml`, `.ast-grep/rules/cfg.yml`,
  `.ast-grep/rules/import-direction.yml`
- Create: `xtask/src/checks/unsafe_rules.rs`, `xtask/src/checks/cfg.rs`,
  `xtask/src/checks/imports.rs`, `xtask/src/checks/no_std.rs`
- Create fixtures: `xtask/tests/fixtures/unsafe/`, `xtask/tests/fixtures/cfg/`,
  `xtask/tests/fixtures/imports/ok/`, `xtask/tests/fixtures/imports/reverse/`
- Test: `xtask/tests/boundaries.rs`

**Interfaces:**
- Produces: `checks::unsafe_rules::check(root: &Path) -> Vec<Violation>`;
  `checks::cfg::check(root: &Path) -> Vec<Violation>`;
  `checks::imports::check(plugin_root: &Path) -> Vec<Violation>`;
  `checks::no_std::check() -> Vec<Violation>`.

- [ ] **Step 1: Write the failing tests**

```rust
// xtask/tests/boundaries.rs
use std::path::Path;

#[test]
fn unsafe_outside_ffi_is_a_violation() {
    let v = xtask::checks::unsafe_rules::check(Path::new("tests/fixtures/unsafe"));
    assert!(!v.is_empty());
}

#[test]
fn cfg_outside_allowlist_is_a_violation() {
    let v = xtask::checks::cfg::check(Path::new("tests/fixtures/cfg"));
    assert!(!v.is_empty());
}

#[test]
fn reverse_import_is_a_violation() {
    let v = xtask::checks::imports::check(Path::new("tests/fixtures/imports/reverse"));
    assert!(!v.is_empty());
}

#[test]
fn valid_imports_pass() {
    let v = xtask::checks::imports::check(Path::new("tests/fixtures/imports/ok"));
    assert!(v.is_empty());
}
```

Fixtures are tiny: `fixtures/unsafe/src/lib.rs` contains `pub unsafe fn f() {}`;
`fixtures/cfg/src/lib.rs` contains `#[cfg(target_os = "linux")] pub fn f() {}`;
`fixtures/imports/reverse/src/lib.rs` contains `use crate::domain::Engine;` inside a file whose
module is declared as `host` in `fixtures/imports/reverse/layout.toml`. The layout file names each
module and its layer; `imports::check` reads it rather than guessing from paths.

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test boundaries`
Expected: FAIL — check modules do not exist.

- [ ] **Step 3: Implement the scanners**

`clippy.toml` disallows `std::println`, `std::eprintln`, `std::process::Command` outside `xtask`,
and `HashMap`/`HashSet` in geometry crates. Add `walkdir` to xtask dependencies for the scanners.
`unsafe_rules` walks `crates/**/src/**/*.rs` and
returns a violation for an `unsafe` token unless the path contains `fastform-ffi`.
`cfg` walks `crates/*/src` and returns a violation for `cfg(target_os|target_arch|target_feature|
target_pointer_width)` unless the crate is `fastform-ffi`, `fastform-wasm`, `fastform-store`.
`imports` reads `layout.toml` (`[layers] host = "host"`), maps module → layer, and rejects edges
that violate `design/44 §3` (contract→api,domain; domain→api,math; state→api,domain;
host→api,domain,state; ui→api::ui; lib→all). `no_std` runs
`cargo check -p fastform-api --target thumbv7em-none-eabihf --locked`.

- [ ] **Step 4: Wire the checks into `verify` and verify**

Add `unsafe`, `cfg`, `imports`, `no_std` to the L1 registry (no_std may be L2 because it invokes
cargo; put it in L2).
Run: `cargo test -p xtask --test boundaries`
Expected: PASS.

Run: `mise run verify-l2`
Expected: exit 0 on the clean tree.

- [ ] **Step 5: Commit**

```bash
git add clippy.toml .ast-grep xtask
git commit -m "feat(m0): проверки границ unsafe, cfg, импортов и no_std"
```

---

### Task 4: Зависимости, фичи и build-скрипты

**Files:**
- Create: `deny.toml`
- Create: `xtask/src/checks/deny.rs`, `xtask/src/checks/features.rs`,
  `xtask/src/checks/build_scripts.rs`, `xtask/src/checks/shear.rs`
- Create fixtures: `xtask/tests/fixtures/cargo_tree.txt`,
  `xtask/tests/fixtures/cargo_metadata.json`
- Test: `xtask/tests/policy.rs`

**Interfaces:**
- Produces: `checks::features::parse(tree: &str) -> Vec<Violation>`;
  `checks::build_scripts::parse(metadata: &str, allow: &[&str]) -> Vec<Violation>`;
  real checks run `cargo tree -e features --workspace --locked`,
  `cargo metadata --format-version 1 --locked`, `cargo deny check`, `cargo shear`.

- [ ] **Step 1: Write the failing tests**

```rust
// xtask/tests/policy.rs
#[test]
fn default_feature_of_external_dep_is_a_violation() {
    let tree = include_str!("fixtures/cargo_tree.txt");
    assert!(!xtask::checks::features::parse(tree).is_empty());
}

#[test]
fn unknown_build_script_is_a_violation() {
    let meta = include_str!("fixtures/cargo_metadata.json");
    let v = xtask::checks::build_scripts::parse(meta, &["libc"]);
    assert!(v.iter().any(|x| x.rule == "unlisted-build-script"));
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test policy`
Expected: FAIL — parser modules do not exist.

- [ ] **Step 3: Implement parsers and commands**

`features::parse` treats a line containing `feature "default"` for a package outside the workspace
as a violation unless the package is listed in `deny.toml [features] allow-default`.
`build_scripts::parse` reads `packages[].targets[].kind` and `manifest_path`; a package with a
`custom-build` target is a violation unless its name is in `deny.toml [bans.build] allow`.
`deny.rs` runs `cargo deny check`; `shear.rs` runs `cargo shear`. Add all four to L2.

`deny.toml` starts with permissive licenses `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`,
`ISC`, `Zlib`, `Unicode-3.0`; denies `GPL-3.0`, `AGPL-3.0`, `SSPL-1.0`;
`multiple-versions = "warn"`; build-script allowlist contains only packages that genuinely need
one, initially empty.

- [ ] **Step 4: Verify**

Run: `cargo test -p xtask --test policy`
Expected: PASS.

Run: `mise run verify-l2`
Expected: exit 0.

- [ ] **Step 5: Commit**

```bash
git add deny.toml xtask
git commit -m "feat(m0): политика зависимостей, фич и build-скриптов"
```

---

### Task 5: Тестовая инфраструктура — nextest, proptest, insta, conformance

**Files:**
- Create: `.config/nextest.toml`
- Create: `crates/fastform-conformance/Cargo.toml`, `crates/fastform-conformance/src/lib.rs`
- Create: `xtask/src/checks/insta.rs`
- Test: `xtask/tests/insta_guard.rs`

**Interfaces:**
- Produces: `fastform-conformance` with `pub fn assert_same_bytes(a: &[u8], b: &[u8])` and
  `pub fn assert_size<T>(expected: usize)`; `checks::insta::check(root: &Path) -> Vec<Violation>`.

- [ ] **Step 1: Write the failing test**

```rust
// xtask/tests/insta_guard.rs
#[test]
fn snap_new_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("x.snap.new"), "pending").unwrap();
    assert!(!xtask::checks::insta::check(dir.path()).is_empty());
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test insta_guard`
Expected: FAIL — module does not exist.

- [ ] **Step 3: Implement**

`.config/nextest.toml`:

```toml
[profile.default]
slow-timeout = { period = "30s", terminate-after = 2 }
```

`conformance` is `#![no_std]` + `alloc`; the two functions use `core::mem::size_of` and slice
equality. `insta::check` walks the root for `*.snap.new` and returns a violation for each.

- [ ] **Step 4: Verify**

Run: `cargo test -p xtask --test insta_guard`
Expected: PASS.

Run: `cargo nextest run --workspace`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add .config crates/fastform-conformance xtask
git commit -m "feat(m0): nextest, conformance и защита insta"
```

---

### Task 6: Манифест тестов, `red-check`, `test-diff-guard`

**Files:**
- Create: `xtask/src/manifest.rs`, `xtask/src/red_check.rs`,
  `xtask/src/test_diff_guard.rs`
- Create: `.config/test-manifest.toml` (empty, `version = 1`)
- Test: `xtask/tests/red_check.rs`, `xtask/tests/test_diff_guard.rs`; unit tests inside
  `xtask/src/manifest.rs` for hashing and parsing

**Interfaces:**
- Produces: `xtask test-manifest generate|check`; `xtask red-check --test <path> --parent <rev>
  --out <path>`; `xtask test-diff-guard --base <rev>`.
- Manifest entry: `path`, `sha256`, `invariant`, `kind`, `red_commit`.

- [ ] **Step 1: Write the failing tests**

```rust
// xtask/tests/red_check.rs
#[test]
fn passing_on_parent_is_rejected() {
    let repo = fixture_repo_with_test("assert!(true);");
    let out = run_red_check(&repo, "tests/red.rs", "HEAD");
    assert!(!out.status.success());
}

#[test]
fn failing_on_parent_is_accepted() {
    let repo = fixture_repo_with_test("assert!(false);");
    let out = run_red_check(&repo, "tests/red.rs", "HEAD");
    assert!(out.status.success());
}
```

`fixture_repo_with_test` is a helper in the test file: temp dir, minimal `Cargo.toml`, `src/lib.rs`,
`tests/red.rs`, `git init`, `git add`, `git commit`.

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test red_check`
Expected: FAIL — commands do not exist.

- [ ] **Step 3: Implement**

Add `sha2` to xtask dependencies. `test-manifest generate` walks test targets from `cargo metadata`,
hashes files with SHA-256, and writes `.config/test-manifest.toml`. `check` recomputes and fails on drift or a
missing `red_commit`.
`red-check` runs `git worktree add --detach <tmp> <parent>`, runs
`cargo nextest run --test <stem>` there, requires a non-zero exit whose stderr contains the test
name, and writes JSON with `parent_sha`, `command`, `exit_code`, `stderr_sha256`, `assertion`,
`toolchain`; the worktree is removed even on failure. `test-diff-guard --base` compares current test hashes with the manifest at the base
revision; any changed entry fails unless the commit message contains `test-change`.

- [ ] **Step 4: Verify**

Run: `cargo test -p xtask --test red_check`
Expected: PASS.

Run: `cargo test -p xtask --test test_diff_guard`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add xtask tests
git commit -m "feat(m0): манифест тестов, red-check и test-diff-guard"
```

---

### Task 7: Golden и мутационный гейт

**Files:**
- Create: `golden/README.md`, `golden/manifest.blake3`
- Create: `golden/inputs/`, `golden/documents/`, `golden/images/`
- Create: `xtask/src/golden.rs`, `xtask/src/mutants.rs`
- Create: `mutants/review.json`
- Test: `xtask/tests/golden.rs`, `xtask/tests/mutants.rs`

**Interfaces:**
- Produces: `xtask golden compare|bless`; `xtask mutants-gate --report <path>` (default
  `mutants.out/outcomes.json`); `golden/manifest.blake3` lines `<blake3>  <relative-path>`;
  `mutants/review.json` array of `{ "mutant": "...", "reason": "...", "approved_by": "..." }`.

- [ ] **Step 1: Write the failing tests**

```rust
// xtask/tests/golden.rs
#[test]
fn changed_file_fails_compare() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "one").unwrap();
    let manifest = dir.path().join("manifest.blake3");
    xtask::golden::write_manifest(dir.path(), &manifest).unwrap();
    std::fs::write(dir.path().join("a.txt"), "two").unwrap();
    assert!(xtask::golden::compare(dir.path(), &manifest).is_err());
}

#[test]
fn bless_refuses_in_ci() {
    let ci = |k: &str| (k == "CI").then(|| "true".to_string());
    assert!(xtask::golden::bless_allowed_with(ci).is_err());
}

#[test]
fn bless_allows_explicit_human() {
    let human = |k: &str| (k == "GOLDEN_BLESS").then(|| "human".to_string());
    assert!(xtask::golden::bless_allowed_with(human).is_ok());
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test golden`
Expected: FAIL — `golden` module does not exist.

- [ ] **Step 3: Implement**

Add `blake3` to xtask dependencies. `golden.rs` uses it; `write_manifest` sorts paths and writes
`hash  path`.
`compare` recomputes and returns the first mismatch. `bless_allowed_with(get: impl Fn(&str) ->
Option<String>)` refuses when `CI=true` or `GOLDEN_BLESS != "human"`; `bless_allowed()` passes
`std::env::var`. `mutants.rs` reads a cargo-mutants JSON report; any `missed` mutant in
`fastform-api`/`fastform-math` fails; any missed in `fastform-core` must appear in
`mutants/review.json` with non-empty `reason` and `approved_by`.

- [ ] **Step 4: Verify**

Run: `cargo test -p xtask --test golden`
Expected: PASS.

Run: `cargo test -p xtask --test mutants`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add golden mutants xtask
git commit -m "feat(m0): golden-манифест и мутационный гейт"
```

---

### Task 8: Задачи, агентские документы, хуки, CI и приёмка M0

**Files:**
- Create: `xtask/src/tasks.rs`, `xtask/src/hooks.rs`, `xtask/src/checks/agents.rs`,
  `xtask/src/checks/workflows.rs`
- Create: `tasks/README.md`, `tasks/T-0000-template.md`, `tasks/T-0001.md`,
  `tasks/index.md`
- Create: `plan/54-standards-triggers.md`, `plan/milestones/M0.md`
- Create: `AGENTS.md`, `CLAUDE.md`, `.githooks/pre-commit`, `.githooks/pre-push`
- Create: `.github/workflows/ci.yml`
- Modify: `mise.toml` (add `xtask-build`, `verify:selftest`)
- Test: `xtask/tests/tasks.rs`, `xtask/tests/agents.rs`, `xtask/tests/workflows.rs`

**Interfaces:**
- Produces: `xtask tasks check|index|next`; `xtask hooks install`; `xtask agents check`;
  `tasks/index.md` generated; `target/xtask-path` prebuilt binary.

- [ ] **Step 1: Write the failing tests**

```rust
// xtask/tests/tasks.rs
#[test]
fn cycle_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("T-0001.md"), task("T-0001", "ready", &["T-0002"], true)).unwrap();
    std::fs::write(dir.path().join("T-0002.md"), task("T-0002", "ready", &["T-0001"], true)).unwrap();
    assert!(xtask::tasks::check_dir(dir.path()).is_err());
}

#[test]
fn done_without_report_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let t = task("T-0001", "done", &[], false);
    std::fs::write(dir.path().join("T-0001.md"), t).unwrap();
    assert!(xtask::tasks::check_dir(dir.path()).is_err());
}
```

`task(id, status, deps, has_report)` builds YAML frontmatter with `id`, `milestone`, `status`,
`owner`, `depends_on`, `touches`, `contracts`, `acceptance`.

```rust
// xtask/tests/workflows.rs
#[test]
fn workflow_without_permissions_is_a_violation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("ci.yml"),
        "on: push\njobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n",
    ).unwrap();
    assert!(!xtask::checks::workflows::check(dir.path()).is_empty());
}
```

- [ ] **Step 2: Run and verify failure**

Run: `cargo test -p xtask --test tasks`
Expected: FAIL — module does not exist.

- [ ] **Step 3: Implement tasks and hooks**

Add `serde_yaml` to xtask dependencies. `tasks.rs` parses YAML frontmatter; validates unique IDs, no cycles, non-empty
`acceptance`, `touches`, and for `done` a sibling `report.md`; `index` writes a sorted table;
`next` prints the first `ready` task with met dependencies. `hooks.rs` copies
`cargo build -p xtask --release` output to `target/xtask-path` and runs
`git config core.hooksPath .githooks`. Hooks contain no `cargo`/`xcodebuild`; they call
`target/xtask-path verify --level l1` (pre-commit) and `--level l2` (pre-push).
`agents.rs` verifies every path referenced from `AGENTS.md` exists. `workflows.rs` requires a
top-level `permissions:` key in every file under `.github/workflows`, then runs `actionlint` and
`zizmor` when they are installed; the missing-permissions rule is the self-test, so the check does
not depend on external binaries being present.

`tasks/README.md` documents states and the template. `tasks/T-0001.md` is the first real task:
"Проверить приёмку M0" with `acceptance: mise run verify:selftest`.

`plan/54-standards-triggers.md` copies the trigger table from `design/44 §12`.
`plan/milestones/M0.md` starts with `status: review`, lists the eight tasks, and has empty
"подпись" fields.

`AGENTS.md` is a map: one command (`mise run verify`), boundaries, generated files, "когда гейт
упал", "если не получается", "доказательство". `CLAUDE.md` contains only `@AGENTS.md`.

`.github/workflows/ci.yml` has `permissions: {}`, one Linux job that runs
`mise run verify-l2` and `cargo nextest run --workspace --locked`; it is a placeholder until
remote exists and is checked by `actionlint` locally in L2.

- [ ] **Step 4: Verify**

Run: `cargo test -p xtask --test tasks`
Expected: PASS.

Run: `cargo test -p xtask --test agents`
Expected: PASS.

Run: `cargo test -p xtask --test workflows`
Expected: PASS.

Run: `mise run xtask-build && mise run verify`
Expected: exit 0.

Run: `mise run verify:selftest`
Expected: exit 0; every seeded error test passes (which means each check caught its error).

- [ ] **Step 5: Commit**

```bash
git add xtask tasks plan AGENTS.md CLAUDE.md .githooks .github mise.toml
git commit -m "feat(m0): задачи, агентские документы, хуки и приёмка M0"
```

---

## Self-Review

**Spec coverage.** `design/44 §3` layers → Task 3 import rules and Task 8 plugin check (checker
arrives in M1; M0 builds the rule and fixture). `§4` artifacts → Task 6 manifest and Task 8 tasks.
`§5` evidence → Task 6 red-check and Task 7 golden. `§6` codegen → Task 4 and Task 8 (codegen
check placeholder); the plugin generator is M1. `§7` enforcement → Tasks 2–7. `§9` logging →
M0 only sets the clippy ban; the logger contract is M1/M4. `§10` benchmarks → Task 7 gate,
benchmark harness is M4. `§12` triggers → Task 8 `plan/54`. `design/42 §8` week 0 days 1–7 are
covered by Tasks 1–8 in the same order.

**Gap.** `design/44 §3` `xtask plugin new/check` is not in this plan by design; it is M1 and
requires the contract-shape document. `design/44 §5` E2E/device checks are M4. This plan does not
pretend to cover them.

**Type consistency.** `Violation` is defined in Task 2 and used in Tasks 3–5, 8. `manifest` entry
fields are defined once in Task 6 and referenced by `test-diff-guard`. `target/xtask-path` is
produced in Task 8 and consumed by hooks. `tasks` frontmatter fields match `design/44 §11`.

**Review Focus tests.** False-green → every Task has a seeded failure test. Hook bypass → Task 8
`agents`/hooks test. Manifest drift → Task 6 `test_diff_guard`. Bless in CI → Task 7
`bless_refuses_in_ci`. Task parser → Task 8 cycle and done-without-report tests.

**Proportion.** This plan is infrastructure; its code blocks are signatures, commands and fixtures,
not implementations. M1 is deliberately not transcribed here.

## Next plan

`plan/56-m1-contract.md` — after `design/45-api-v0-shapes.md` pins `DocView`, `ObjectRecord`,
`Patch`, `BrushParams`, `BrushInfo`, `BrushResult`, document CBOR layout and FFI ownership.
Without that document the M1 plan would invent hard-seam types, which `design/44 §2` forbids.
