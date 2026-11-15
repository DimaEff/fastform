#!/usr/bin/env python3
"""R5c: задержка первого события после паузы ввода — против всех остальных.

Пауза — промежуток между `t0` соседних событий внутри ячейки. На живой руке это «перо подняли
и снова коснулись»; на реплее в ритме дампа (`-r5-rhythm recorded`) — те же паузы, что были
в записи. Вопрос прогона: платит ли первое событие после паузы лишний интервал, когда кадров
давно не было и компоновщик простаивал.

Запуск: python3 -I tools/pause_latency.py reports/latency-rhythm-recorded.csv [порог-мс ...]
По умолчанию пороги 100, 300, 1000 мс. Код 1 — строк нет или пауз нет ни на одном пороге.
"""

import csv
import math
import sys

STAGES = (
    # (ключ, из, в, подпись)
    ("delivery", "t0_us", "t_proc_us", "доставка"),
    ("toFrame", "t_proc_us", "t_frame_us", "до кадра"),
    ("wait", "t_frame_us", "t_drawable_us", "ожидание буф."),
    ("work", "t_drawable_us", "t_submit_us", "работа"),
    ("present", "t_submit_us", "t_presented_us", "презентация"),
)


def percentile(values, p):
    ordered = sorted(values)
    index = max(0, min(math.ceil(len(ordered) * p) - 1, len(ordered) - 1))
    return ordered[index]


def stage(row, start, end):
    return (int(row[end]) - int(row[start])) / 1000.0


def read(path):
    cells = {}
    with open(path, newline="", encoding="utf-8") as handle:
        for row in csv.DictReader(handle):
            cells.setdefault(row["cell"], []).append(row)
    for rows in cells.values():
        rows.sort(key=lambda r: int(r["event"]))
    return cells


def report(cell, rows, thresholds):
    t0 = [int(r["t0_us"]) / 1e6 for r in rows]
    latency = [float(r["latency_ms"]) for r in rows]
    print(f"\nR5c: ячейка {cell}: событий {len(rows)}")
    for threshold in thresholds:
        after = [i for i in range(1, len(t0)) if t0[i] - t0[i - 1] > threshold / 1000.0]
        # Первое событие ячейки тоже идёт «после паузы»: до него кадров не было вовсе.
        after = [0] + after if t0 else after
        if not after:
            print(f"  пауза > {threshold} мс: нет ни одной")
            continue
        picked = set(after)
        rest = [latency[i] for i in range(len(latency)) if i not in picked]
        chosen = [latency[i] for i in after]
        line = (f"  пауза > {threshold:4d} мс: n={len(chosen):4d} ({len(chosen) / len(latency):5.1%}) "
                f"p50 {percentile(chosen, 0.5):6.1f}  p95 {percentile(chosen, 0.95):6.1f}  "
                f"max {max(chosen):6.1f}")
        if rest:
            line += (f"  | остальные n={len(rest):4d} p50 {percentile(rest, 0.5):6.1f}  "
                     f"p95 {percentile(rest, 0.95):6.1f}")
        print(line)
        if threshold == thresholds[0]:
            for key, start, end, label in STAGES:
                values = [stage(rows[i], start, end) for i in after]
                others = [stage(rows[i], start, end) for i in range(len(rows)) if i not in picked]
                print(f"    {label:13s} p50 {percentile(values, 0.5):6.2f}  p95 {percentile(values, 0.95):6.2f}"
                      + (f"   остальные p50 {percentile(others, 0.5):6.2f}" if others else ""))


def main(argv):
    if len(argv) < 2:
        print("usage: python3 -I tools/pause_latency.py <latency.csv> [порог-мс ...]")
        return 2
    thresholds = [int(x) for x in argv[2:]] or [100, 300, 1000]
    cells = read(argv[1])
    if not cells:
        print(f"R5c: ОШИБКА: в {argv[1]} нет строк")
        return 1
    total = 0
    for cell in sorted(cells):
        report(cell, cells[cell], thresholds)
        t0 = [int(r["t0_us"]) / 1e6 for r in cells[cell]]
        total += sum(1 for i in range(1, len(t0)) if t0[i] - t0[i - 1] > max(thresholds) / 1000.0)
    print(f"\nR5c: пауз больше {max(thresholds)} мс во всех ячейках: {total}")
    if total == 0:
        print("R5c: ОШИБКА: пауз нет — выборки для вопроса прогона нет")
        return 1
    print("R5c: ПРИЁМКА ПРОЙДЕНА")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
