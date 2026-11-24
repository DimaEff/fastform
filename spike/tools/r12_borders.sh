#!/bin/bash
# R12: замер стоимости границы — C ABI и wasm-bindgen.
#
# Собирает стенд, гоняет три драйвера (C, Rust-базовая линия, node) и складывает строки
# в reports/r12-borders.csv. Любой ненулевой код возврата останавливает скрипт: молча
# недособранный стенд дал бы «числа» из несуществующего пути.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT=$(pwd)
mkdir -p reports logs/r12 borders/out

LOG=logs/r12/borders.log
exec > >(tee "$LOG") 2>&1

step() { echo; echo "== $* =="; }

step "сборка стендовых Rust-крейтов (borders)"
cargo build --manifest-path borders/Cargo.toml --release -p borders-touch -p borders-baseline -p borders-bindgen
echo "сборка borders: код 0"

step "сборка продуктовой статиблиблиотеки (ws)"
cargo build --manifest-path ws/Cargo.toml --release -p fastform-spike-ffi
echo "сборка ws: код 0"

step "драйвер на C"
clang -O2 -Wall -Wextra -I app/App -o borders/out/bench_c \
    borders/c/bench.c borders/c/empty.c \
    borders/target/release/libborders_touch.a \
    ws/target/release/libfastform_spike.a
echo "clang: код 0"

step "сырой wasm-модуль (экспорт указателями)"
cargo build --manifest-path borders/Cargo.toml --release \
    --target wasm32-unknown-unknown -p borders-bindgen
cp borders/target/wasm32-unknown-unknown/release/borders_bindgen.wasm borders/out/raw.wasm

step "модуль с обвязкой wasm-bindgen"
cargo build --manifest-path borders/Cargo.toml --release \
    --target wasm32-unknown-unknown -p borders-bindgen --features bindgen
wasm-bindgen --target nodejs --out-dir borders/out/pkg \
    borders/target/wasm32-unknown-unknown/release/borders_bindgen.wasm
echo "wasm-bindgen: код 0"

CSV=reports/r12-borders.csv
printf 'граница,вид,путь,N,p50_мкс,p95_мкс,p99_мкс\n' > "$CSV"

step "C ABI: C-драйвер"
borders/out/bench_c >> "$CSV"

step "C ABI: базовая линия из Rust"
borders/target/release/baseline >> "$CSV"

step "wasm-bindgen: node-драйвер"
node borders/node/bench.mjs borders/out/raw.wasm borders/out/pkg/borders_bindgen.js >> "$CSV"

echo
echo "строк в CSV: $(($(wc -l < "$CSV") - 1))"
column -s, -t < "$CSV" || cat "$CSV"
