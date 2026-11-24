#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""R11: самопроверка приёмки — приёмка обязана падать на испорченном входе.

Берёт настоящие `reports/r11-latency.csv` и `reports/r11-frames.csv`, по одному разу портит
их копии и требует код 1 с сообщением «ПРИЁМКА НЕ ПРОЙДЕНА». Нетронутая копия обязана
проходить. Порчи: N < 300 после прогрева, нет ячейки, NaN, отрицательная задержка, схема B
с двумя коммитами в цикле, схема B не лучше A по пустым кадрами, схема ячейки подменена,
пустой файл, повтор номера кадра, дубль после показа без нового события, пропавшая колонка
`причина`, единицы задержки /1000, событие записано дважды, дрейф A₂ на 50 %, событие не доехало
до журнала кадров, схема подменена в середине файла.

    python3 -I tools/r11_selftest.py
"""

import csv
import io
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LATENCY = ROOT / "reports" / "r11-latency.csv"
FRAMES = ROOT / "reports" / "r11-frames.csv"
STATS = ROOT / "tools" / "r11_stats.py"


def read_rows(path: Path) -> list[list[str]]:
    with open(path, newline="", encoding="utf-8-sig") as handle:
        return [row for row in csv.reader(handle) if row]


def dump(rows: list[list[str]]) -> str:
    buffer = io.StringIO()
    csv.writer(buffer, lineterminator="\n").writerows(rows)
    return buffer.getvalue()


def column(rows: list[list[str]], name: str) -> int:
    return rows[0].index(name)


def with_cell(rows, cell: str, change):
    """Портит первую строку нужной ячейки; возвращает копию всего файла."""
    result = [list(row) for row in rows]
    for row in result[1:]:
        if row[0].endswith("_" + cell):
            change(row)
            return result
    raise SystemExit(f"порча не нашла ячейку {cell}")


def run_stats(latency: Path, frames: Path, summary: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-I", str(STATS),
         "--latency", str(latency), "--frames", str(frames), "--csv", str(summary)],
        capture_output=True, text=True,
    )


def make_corruptions(latency, frames):
    lat_event = column(latency, "event")
    lat_value = column(latency, "latency_ms")
    fr_new = column(frames, "новых_вершин")
    fr_events = column(frames, "событий")
    fr_ordinal = column(frames, "коммит_в_цикле")
    fr_scheme = column(frames, "схема")
    fr_reason = column(frames, "причина")
    fr_shown = column(frames, "показан")

    def nan(l, f):
        return with_cell(l, "a1", lambda row: row.__setitem__(lat_value, "nan")), f

    def negative(l, f):
        return with_cell(l, "a2", lambda row: row.__setitem__(lat_value, "-1.0")), f

    def few_events(l, f):
        # Оставить 200 событий после прогрева: всё, что позже 300-го события по счёту.
        kept = [row for row in l[1:] if int(row[lat_event]) <= 300]
        return [l[0]] + kept, f

    def no_b(l, f):
        return [row for row in l if row[0] == "cell" or not row[0].endswith("_b")], \
               [row for row in f if row[0] == "ячейка" or not row[0].endswith("_b")]

    def two_commits(l, f):
        return l, with_cell(f, "b", lambda row: row.__setitem__(fr_ordinal, "2"))

    def b_not_better(l, f):
        # Схема B перестаёт отличаться от A: все кадры пустые — доля 100 % против прежней.
        result = [list(row) for row in f]
        for row in result[1:]:
            if row[0].endswith("_b"):
                row[fr_new] = "0"
        return l, result

    def wrong_scheme(l, f):
        return l, with_cell(f, "b", lambda row: row.__setitem__(fr_scheme, "a"))

    def empty_frames(l, f):
        return l, [f[0]]

    def duplicate_frame(l, f):
        return l, [list(row) for row in f] + [list(f[1])]

    def repeat_after_presentation(l, f):
        return l, with_cell(f, "b", lambda row: (row.__setitem__(fr_reason, "показ"),
                                                 row.__setitem__(fr_new, "0"),
                                                 row.__setitem__(fr_events, "0")))

    def repeat_with_tick_reason(l, f):
        # Тот же дубль, но причина подменена на «тик»: правило не должно зависеть от причины.
        return l, with_cell(f, "a1", lambda row: (row.__setitem__(fr_reason, "тик"),
                                                  row.__setitem__(fr_new, "0"),
                                                  row.__setitem__(fr_events, "0")))

    def no_reason_column(l, f):
        index = fr_reason
        return l, [row[:index] + row[index + 1:] for row in f]

    def wrong_units(l, f):
        # Единицы, перепутанные в 1000 раз: задержки становятся 0,03–0,1 мс.
        result = [list(row) for row in l]
        for row in result[1:]:
            row[lat_value] = "%.6f" % (float(row[lat_value]) / 1000.0)
        return result, f

    def duplicate_event(l, f):
        # Строка одного события скопирована: N вырастет, распределение — нет.
        result = [list(row) for row in l]
        index = next(i for i, row in enumerate(result)
                     if row[0].endswith("_b") and int(row[lat_event]) > 200)
        return result + [list(result[index])], f

    def drift(l, f):
        # Контроль A₁/A₂ объявлен условием приёмки: сдвиг A₂ на 50 % обязан её валить.
        result = [list(row) for row in l]
        for row in result[1:]:
            if row[0].endswith("_a2"):
                row[lat_value] = "%.3f" % (float(row[lat_value]) * 1.5)
        return result, f

    def lost_events(l, f):
        # Событие не доехало до журнала кадров: сумма событий ячейки станет 999.
        return l, with_cell(f, "b", lambda row: row.__setitem__(fr_events, "0"))

    def scheme_mid_file(l, f):
        # Подмена схемы не в первой строке ячейки, а глубже — проверка обязана увидеть и её.
        result = [list(row) for row in f]
        seen = 0
        for row in result[1:]:
            if row[0].endswith("_b"):
                seen += 1
                if seen == 50:
                    row[fr_scheme] = "a"
                    return l, result
        raise SystemExit("порча не нашла подходящую строку схемы")

    _ = fr_shown
    return [
        ("NaN в задержке", nan),
        ("отрицательная задержка", negative),
        ("200 событий после прогрева", few_events),
        ("нет ячейки B", no_b),
        ("схема B: второй коммит в цикле", two_commits),
        ("схема B пустых не меньше A", b_not_better),
        ("ячейка B записана схемой a", wrong_scheme),
        ("кадров нет", empty_frames),
        ("номер кадра повторён", duplicate_frame),
        ("дубль после показа без события", repeat_after_presentation),
        ("нет колонки причина", no_reason_column),
        ("дубль с причиной тик", repeat_with_tick_reason),
        ("единицы задержки /1000", wrong_units),
        ("событие записано дважды", duplicate_event),
        ("дрейф A₂ на 50 %", drift),
        ("событие не доехало до кадров", lost_events),
        ("схема подменена в середине файла", scheme_mid_file),
    ]


def main() -> int:
    for path in (LATENCY, FRAMES):
        if not path.exists():
            print(f"ПРИЁМКА НЕ ПРОЙДЕНА — нет {path}: сначала make r11", file=sys.stderr)
            return 1

    latency = read_rows(LATENCY)
    frames = read_rows(FRAMES)
    failures = 0
    checks = 0

    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        l = tmp_dir / "latency.csv"
        f = tmp_dir / "frames.csv"
        s = tmp_dir / "summary.csv"

        l.write_text(dump(latency), encoding="utf-8")
        f.write_text(dump(frames), encoding="utf-8")
        result = run_stats(l, f, s)
        checks += 1
        if result.returncode != 0:
            failures += 1
            print(f"ПРОВАЛ: нетронутая копия отвергнута: {result.stderr.strip()}",
                  file=sys.stderr)

        for name, corruption in make_corruptions(latency, frames):
            corrupt_l, corrupt_f = corruption(latency, frames)
            l.write_text(dump(corrupt_l), encoding="utf-8")
            f.write_text(dump(corrupt_f), encoding="utf-8")
            result = run_stats(l, f, s)
            checks += 1
            if result.returncode != 1:
                failures += 1
                print(f"ПРОВАЛ: порча «{name}» дала код {result.returncode}, ожидался 1",
                      file=sys.stderr)
            elif "НЕ ПРОЙДЕНА" not in result.stderr:
                failures += 1
                print(f"ПРОВАЛ: порча «{name}» отвергнута без сообщения приёмки", file=sys.stderr)

    print(f"проверок {checks}, провалов {failures}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
