#!/usr/bin/env python3
"""R12: приёмка стенда границы и сборки.

Читает `reports/r12-borders.csv` и `reports/r12-build.csv`, проверяет, что все пути замера
на месте и числа осмысленны (N, конечность, положительность, монотонность перцентилей),
печатает таблицы и вердикты W2/W7, кладёт `reports/r12-summary.csv`.

Любая нехватка — отказ с кодом 1: приёмка, которая проходит на пустом или испорченном
файле, ничего не проверяет.

    python3 -I tools/r12_stats.py [--borders PATH] [--build PATH] [--summary PATH]
"""

import argparse
import csv
import math
import statistics
import sys

MIN_N = 2000
GATE_CA_ABI_US = 1.0
GATE_WASM_US = 3.0
FAIL_US = 10.0
GATE_BUILD_S = 90.0

BORDERS_HEADER = ["граница", "вид", "путь", "N", "p50_мкс", "p95_мкс", "p99_мкс"]
BUILD_HEADER = ["прогон", "вид_сборки", "изменённый_плагин", "секунды"]

REQUIRED_BORDERS = [
    ("C ABI", "ff_touch (пакет 1000)", "через границу"),
    ("C ABI", "local_touch (пакет 1000)", "базовая линия"),
    ("C ABI", "цикл без вызова (пакет 1000)", "базовая линия"),
    ("C ABI", "ff_stroke_vertices", "через границу"),
    ("C ABI", "ff_stroke_vertices", "extern C из Rust"),
    ("C ABI", "ff_stroke_vertices (в процессе)", "базовая линия"),
    ("C ABI", "stroke_strip", "геометрия без обвязки"),
    ("wasm-bindgen", "пустой цикл", "базовая линия"),
    ("wasm-bindgen", "raw_copy", "через границу"),
    ("wasm-bindgen", "bench_copy", "через границу"),
    ("wasm-bindgen", "raw_vertices", "через границу"),
    ("wasm-bindgen", "bench_vertices_in", "через границу"),
    ("wasm-bindgen", "raw_vertices (пара с Vec)", "через границу"),
    ("wasm-bindgen", "bench_vertices", "через границу"),
]


def fail(message: str) -> "None":
    print(f"ОТКАЗ: {message}", file=sys.stderr)
    sys.exit(1)


def read_table(path: str, header: list[str]) -> list[dict[str, str]]:
    try:
        with open(path, newline="", encoding="utf-8") as handle:
            reader = csv.reader(handle)
            rows = list(reader)
    except OSError as error:
        fail(f"не читается {path}: {error}")
    if not rows:
        fail(f"{path} пуст")
    if rows[0] != header:
        fail(f"{path}: шапка {rows[0]}, ожидалась {header}")
    body = rows[1:]
    if not body:
        fail(f"{path}: нет ни одной строки данных")
    for index, row in enumerate(body, start=2):
        if len(row) != len(header):
            fail(f"{path}:{index}: {len(row)} полей вместо {len(header)}")
    return [dict(zip(header, row)) for row in body]


def positive_number(raw: str, where: str) -> float:
    try:
        value = float(raw)
    except ValueError:
        fail(f"{where}: «{raw}» не число")
    if not math.isfinite(value):
        fail(f"{where}: {value} не конечное число")
    if value <= 0.0:
        fail(f"{where}: {value} ≤ 0")
    return value


def read_borders(path: str) -> dict[tuple[str, str, str], tuple[int, float, float, float]]:
    table: dict[tuple[str, str, str], tuple[int, float, float, float]] = {}
    for row in read_table(path, BORDERS_HEADER):
        key = (row["граница"], row["вид"], row["путь"])
        where = " / ".join(key)
        if key in table:
            fail(f"{where}: строка встречается дважды")
        try:
            n = int(row["N"])
        except ValueError:
            fail(f"{where}: N «{row['N']}» не целое")
        if n < MIN_N:
            fail(f"{where}: N = {n} < {MIN_N}")
        p50 = positive_number(row["p50_мкс"], f"{where}, p50")
        p95 = positive_number(row["p95_мкс"], f"{where}, p95")
        p99 = positive_number(row["p99_мкс"], f"{where}, p99")
        if not (p50 <= p95 <= p99):
            fail(f"{where}: перцентили не по порядку ({p50} / {p95} / {p99})")
        table[key] = (n, p50, p95, p99)

    for key in REQUIRED_BORDERS:
        if key not in table:
            fail(f"нет строки замера: {' / '.join(key)}")
    return table


def verdict(value_us: float, gate_us: float) -> str:
    if value_us <= gate_us:
        return "держит"
    if value_us <= FAIL_US:
        return "между"
    return "провал"


def read_build(path: str) -> tuple[float, list[tuple[str, float]]]:
    clean: list[float] = []
    incremental: list[tuple[str, float]] = []
    for row in read_table(path, BUILD_HEADER):
        kind = row["вид_сборки"]
        seconds = positive_number(row["секунды"], f"{row['прогон']}: секунды")
        if kind == "чистая":
            clean.append(seconds)
        elif kind == "инкрементальная":
            plugin = row["изменённый_плагин"]
            if not plugin:
                fail("инкрементальная сборка без имени плагина")
            incremental.append((plugin, seconds))
        else:
            fail(f"неизвестный вид сборки: «{kind}»")
    if len(clean) != 1:
        fail(f"чистых сборок {len(clean)}, нужна ровно одна")
    if len(incremental) < 3:
        fail(f"инкрементальных сборок {len(incremental)}, нужно три")
    return clean[0], incremental


def main() -> int:
    parser = argparse.ArgumentParser(description="R12: приёмка границы и сборки")
    parser.add_argument("--borders", default="reports/r12-borders.csv")
    parser.add_argument("--build", default="reports/r12-build.csv")
    parser.add_argument("--summary", default="reports/r12-summary.csv")
    args = parser.parse_args()

    borders = read_borders(args.borders)
    clean_seconds, incremental = read_build(args.build)

    def row(граница: str, вид: str, путь: str) -> tuple[int, float, float, float]:
        return borders[(граница, вид, путь)]

    print("== границы (мкс на вызов) ==")
    for (граница, вид, путь), (n, p50, p95, p99) in sorted(borders.items()):
        print(f"{граница:12} {вид:28} {путь:16} N={n:5} p50={p50:9.4f} p95={p95:9.4f} p99={p99:9.4f}")

    ca_boundary = row("C ABI", "ff_touch (пакет 1000)", "через границу")
    ca_local = row("C ABI", "local_touch (пакет 1000)", "базовая линия")
    ca_empty = row("C ABI", "цикл без вызова (пакет 1000)", "базовая линия")
    if ca_empty[2] >= ca_boundary[2]:
        fail(f"цикл без вызова стоит {ca_empty[2]} мкс, а вызов — {ca_boundary[2]}: "
             "вызовы выброшены компилятором, мерить нечего")
    ca_delta_p50 = ca_boundary[1] - ca_local[1]
    ca_delta_p95 = ca_boundary[2] - ca_local[2]

    wasm_raw_copy = row("wasm-bindgen", "raw_copy", "через границу")
    wasm_glue_copy = row("wasm-bindgen", "bench_copy", "через границу")
    wasm_raw_full = row("wasm-bindgen", "raw_vertices", "через границу")
    wasm_count_full = row("wasm-bindgen", "bench_vertices_in", "через границу")
    wasm_raw_vec = row("wasm-bindgen", "raw_vertices (пара с Vec)", "через границу")
    wasm_vec_full = row("wasm-bindgen", "bench_vertices", "через границу")

    # Разницы берутся только внутри пар, снятых вперемешку: между фазами частота хоста
    # успевает уплыть, и разница двух фаз меняла знак между прогонами (проверено).
    glue_delta = wasm_glue_copy[2] - wasm_raw_copy[2]
    count_delta = wasm_count_full[2] - wasm_raw_full[2]
    vec_delta = wasm_vec_full[2] - wasm_raw_vec[2]

    c_full = row("C ABI", "ff_stroke_vertices", "через границу")
    rust_via_abi = row("C ABI", "ff_stroke_vertices", "extern C из Rust")
    rust_local = row("C ABI", "ff_stroke_vertices (в процессе)", "базовая линия")
    geometry_only = row("C ABI", "stroke_strip", "геометрия без обвязки")
    # Пара «extern C» и «та же работа локально»: разница — только переход через ABI.
    full_inprocess_delta = rust_via_abi[2] - rust_local[2]

    print()
    print("== вердикты W2 (порог C ABI 1 мкс, wasm-bindgen 3 мкс, провал > 10 мкс) ==")
    print(f"C ABI, пустой вызов: p50 {ca_delta_p50:+.4f}, p95 {ca_delta_p95:+.4f} мкс — {verdict(ca_delta_p95, GATE_CA_ABI_US)}")
    print(f"C ABI, цикл без вызова: p95 {ca_empty[2]:.4f} мкс; вызов дороже цикла на "
          f"{ca_boundary[2] - ca_empty[2]:+.4f} (ff_touch) и {ca_local[2] - ca_empty[2]:+.4f} (local_touch) мкс")
    print(f"wasm-bindgen, только обвязка (копия 20 КБ): p95 {glue_delta:+.4f} мкс — {verdict(glue_delta, GATE_WASM_US)}")
    print(f"wasm-bindgen, вызов с числом вершин: p95 {count_delta:+.4f} мкс — {verdict(count_delta, GATE_WASM_US)}")
    print(f"wasm-bindgen, вызов с Vec<f32> наружу: p95 {vec_delta:+.4f} мкс — {verdict(vec_delta, GATE_WASM_US)}")
    print(f"C ABI, полный вызов в процессе Rust: extern C p95 {rust_via_abi[2]:.4f} мкс, "
          f"та же работа локально p95 {rust_local[2]:.4f} мкс, разница {full_inprocess_delta:+.4f} мкс — "
          f"{verdict(abs(full_inprocess_delta), GATE_CA_ABI_US)}")
    print(f"справка: геометрия без обвязки p95 {geometry_only[2]:.4f} мкс; "
          f"C-драйвер p95 {c_full[2]:.4f} мкс (межпроцессно, дрейф не контролируется)")

    incremental_seconds = [seconds for _, seconds in incremental]
    median_seconds = statistics.median(incremental_seconds)
    print()
    print("== вердикт W7 (порог 90 с, медиана трёх) ==")
    print(f"чистая сборка {clean_seconds:.3f} с")
    for plugin, seconds in incremental:
        print(f"инкрементальная, {plugin}: {seconds:.3f} с")
    print(f"медиана {median_seconds:.3f} с — {'держит' if median_seconds <= GATE_BUILD_S else 'провал'}")

    with open(args.summary, "w", newline="", encoding="utf-8") as handle:
        writer = csv.writer(handle)
        writer.writerow(["гейт", "величина", "значение", "единица", "порог", "вердикт"])
        writer.writerow(["W2", "C ABI, пустой вызов, p95", f"{ca_delta_p95:.4f}", "мкс", "1", verdict(ca_delta_p95, GATE_CA_ABI_US)])
        writer.writerow(["W2", "C ABI, полный вызов, |p95| разницы", f"{abs(full_inprocess_delta):.4f}", "мкс", "1",
                         verdict(abs(full_inprocess_delta), GATE_CA_ABI_US)])
        writer.writerow(["W2", "wasm-bindgen, обвязка, p95", f"{glue_delta:.4f}", "мкс", "3", verdict(glue_delta, GATE_WASM_US)])
        writer.writerow(["W2", "wasm-bindgen, вызов с числом, p95", f"{count_delta:.4f}", "мкс", "3", verdict(count_delta, GATE_WASM_US)])
        writer.writerow(["W2", "wasm-bindgen, вызов с Vec, p95", f"{vec_delta:.4f}", "мкс", "3", verdict(vec_delta, GATE_WASM_US)])
        writer.writerow(["W7", "инкрементальная сборка, медиана", f"{median_seconds:.3f}", "с", "90",
                         "держит" if median_seconds <= GATE_BUILD_S else "провал"])
    print()
    print(f"сводка: {args.summary}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
