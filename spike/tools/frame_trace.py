#!/usr/bin/env python3
"""R5b: гистограмма ожидания буфера по кадрам из `session.log`.

Ожидание свободного drawable живёт на кадре, а не на событии: в CSV кадр виден только через
события, которые в него попали, и кадры без ввода туда не попадают вовсе. Поэтому приложение
пишет по строке на каждый кадр:

    R5: кадры ячейки <name>: frame wait_ms work_ms present_ms events gpu_ms
    frame 12 wait=16.31 work=0.21 present=33.29 events=1 gpu=0.42

Скрипт печатает по каждой ячейке: число кадров, сколько из них пустых (0 событий), p50/p95
ожидания, работы и пути до экрана, и доли кадров по корзинам ожидания. Пустые кадры — те, что
коммитились без нового ввода: их стоимость и есть предмет R5b.

Запуск: python3 -I tools/frame_trace.py logs/<вариант>/session.log
Код возврата 1 — кадровых строк нет (диагностика не включена или лог не тот).
"""

import math
import re
import sys

HEADER = re.compile(r"R5: кадры ячейки (\S+):")
FRAME = re.compile(
    r"^frame (\d+) wait=([-\d.]+) work=([-\d.]+) present=([-\d.]+) events=(\d+) gpu=([-\d.]+)$")
# Корзины ожидания буфера, мс. Границы — по делу: 0 — «буфер свободен», 16 — один интервал
# 60 Гц, 33 — два, 50+ — уже не ожидание, а обрыв.
BUCKETS = [("<1", 0, 1), ("1–15", 1, 15), ("15–17", 15, 17), ("17–32", 17, 32),
           ("32–50", 32, 50), (">50", 50, float("inf"))]


def percentile(values, p):
    if not values:
        return math.nan
    ordered = sorted(values)
    index = max(0, math.ceil(len(ordered) * p) - 1)
    return ordered[min(index, len(ordered) - 1)]


def parse(path):
    cells = {}
    current = None
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            line = line.strip()
            header = HEADER.search(line)
            if header:
                current = cells.setdefault(header.group(1), [])
                continue
            match = FRAME.match(line)
            if match and current is not None:
                current.append({
                    "frame": int(match.group(1)),
                    "wait": float(match.group(2)),
                    "work": float(match.group(3)),
                    "present": float(match.group(4)),
                    "events": int(match.group(5)),
                    "gpu": float(match.group(6)),
                })
    return cells


def main():
    if len(sys.argv) != 2:
        print("usage: frame_trace.py <session.log>", file=sys.stderr)
        sys.exit(2)
    cells = parse(sys.argv[1])
    cells = {name: frames for name, frames in cells.items() if frames}
    if not cells:
        print(f"R5b: ОШИБКА: в {sys.argv[1]} нет строк «R5: кадры ячейки …»")
        sys.exit(1)

    print(f"{'ячейка':22s} {'кадров':>6s} {'пустых':>6s} {'событий':>7s} "
          f"{'ожидание p50/p95':>17s} {'работа p95':>10s} {'путь p50/p95':>15s}")
    for name in sorted(cells):
        frames = cells[name]
        waits = [f["wait"] for f in frames]
        works = [f["work"] for f in frames]
        presents = [f["present"] for f in frames]
        empty = sum(1 for f in frames if f["events"] == 0)
        events = sum(f["events"] for f in frames)
        print(f"{name:22s} {len(frames):6d} {empty:6d} {events:7d} "
              f"{percentile(waits, 0.5):8.2f}/{percentile(waits, 0.95):7.2f} "
              f"{percentile(works, 0.95):10.2f} "
              f"{percentile(presents, 0.5):7.2f}/{percentile(presents, 0.95):7.2f}")

    print()
    for name in sorted(cells):
        frames = cells[name]
        total = len(frames)
        parts = []
        for label, low, high in BUCKETS:
            count = sum(1 for f in frames if low <= f["wait"] < high)
            if count:
                parts.append(f"{label}: {count * 100.0 / total:.0f}%")
        print(f"R5b: ожидание буфера {name}: " + ", ".join(parts))


if __name__ == "__main__":
    main()
