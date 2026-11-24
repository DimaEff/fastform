#!/usr/bin/env python3
"""R12: самопроверка приёмки — приёмка обязана падать на испорченном входе.

Берёт настоящие `reports/r12-borders.csv` и `reports/r12-build.csv`, по одному разу портит
их копию (NaN, N < 2000, отрицательное время, перцентили не по порядку, пропавший путь
замера, пропавшая чистая или инкрементальная сборка, повтор строки) и требует код 1.
Затем проверяет, что нетронутая копия проходит с кодом 0.

    python3 -I tools/r12_selftest.py
"""

import csv
import io
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BORDERS = ROOT / "reports" / "r12-borders.csv"
BUILD = ROOT / "reports" / "r12-build.csv"
STATS = ROOT / "tools" / "r12_stats.py"


def read_rows(path: Path) -> list[list[str]]:
    with open(path, newline="", encoding="utf-8") as handle:
        return [row for row in csv.reader(handle) if row]


def dump(rows: list[list[str]]) -> str:
    buffer = io.StringIO()
    csv.writer(buffer, lineterminator="\n").writerows(rows)
    return buffer.getvalue()


def borders_with(rows, predicate, change):
    result = [list(row) for row in rows]
    for row in result[1:]:
        if predicate(row):
            change(row)
            return result
    raise SystemExit(f"порча не нашла строку: {predicate}")


def find_row(граница, вид, путь=None):
    def predicate(row):
        return row[0] == граница and row[1] == вид and (путь is None or row[2] == путь)

    return predicate


def make_corruptions(borders, build):
    def nan(b, c):
        def change(row):
            row[4] = "nan"

        return borders_with(b, find_row("wasm-bindgen", "raw_vertices"), change), c

    def small_n(b, c):
        return borders_with(b, find_row("C ABI", "ff_touch (пакет 1000)"),
                            lambda row: row.__setitem__(3, "100")), c

    def negative(b, c):
        return borders_with(b, find_row("wasm-bindgen", "bench_copy"),
                            lambda row: row.__setitem__(5, "-1.0")), c

    def unordered(b, c):
        return borders_with(b, find_row("C ABI", "stroke_strip"),
                            lambda row: (row.__setitem__(4, "9.0"), row.__setitem__(5, "5.0"))), c

    def no_wasm(b, c):
        return [row for row in b if row[0] != "wasm-bindgen"], c

    def no_clean(b, c):
        return b, c[1:]

    def no_incremental(b, c):
        return b, [row for row in c[1:] if row[1] == "чистая"]

    def duplicate(b, c):
        return [list(row) for row in b] + [list(b[1])], c

    return [
        ("NaN вместо перцентиля", nan),
        ("N = 100", small_n),
        ("отрицательное время", negative),
        ("перцентили не по порядку", unordered),
        ("нет ни одной строки wasm-bindgen", no_wasm),
        ("нет чистой сборки", no_clean),
        ("нет инкрементальных сборок", no_incremental),
        ("строка замера повторена", duplicate),
    ]


def run_stats(borders_path: Path, build_path: Path, summary_path: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-I", str(STATS),
         "--borders", str(borders_path),
         "--build", str(build_path),
         "--summary", str(summary_path)],
        capture_output=True,
        text=True,
    )


def main() -> int:
    for path in (BORDERS, BUILD):
        if not path.exists():
            print(f"ОТКАЗ: нет {path} — сначала make r12", file=sys.stderr)
            return 1

    borders = read_rows(BORDERS)
    build = read_rows(BUILD)
    failures = 0
    checks = 0

    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        b = tmp_dir / "borders.csv"
        c = tmp_dir / "build.csv"
        s = tmp_dir / "summary.csv"

        # Нетронутая копия обязана пройти.
        b.write_text(dump(borders), encoding="utf-8")
        c.write_text(dump(build), encoding="utf-8")
        result = run_stats(b, c, s)
        checks += 1
        if result.returncode != 0:
            failures += 1
            print(f"ПРОВАЛ: нетронутая копия отвергнута: {result.stderr.strip()}", file=sys.stderr)

        for name, corruption in make_corruptions(borders, build):
            corrupt_borders, corrupt_build = corruption(borders, build)
            b.write_text(dump(corrupt_borders), encoding="utf-8")
            c.write_text(dump(corrupt_build), encoding="utf-8")
            result = run_stats(b, c, s)
            checks += 1
            if result.returncode != 1:
                failures += 1
                print(f"ПРОВАЛ: порча «{name}» дала код {result.returncode}, ожидался 1", file=sys.stderr)
            elif "ОТКАЗ" not in result.stderr:
                failures += 1
                print(f"ПРОВАЛ: порча «{name}» отвергнута без сообщения ОТКАЗ", file=sys.stderr)

    print(f"проверок {checks}, провалов {failures}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
