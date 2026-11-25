#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""R11b: куда попали события — таблица 5 отчёта, воспроизводимая из закоммиченных CSV.

Читает `reports/r11b-latency.csv` и `reports/r11b-frames.csv` (оба в коммите) и печатает
разложение событий по кадрам. Ничего не решает и не падает: это расчёт для отчёта, приёмка —
`tools/r11b_stats.py`.

**Сдвиг номеров кадров.** Колонка `frame` в журнале задержек — это `frameIndex` из
`App.swift:2946` (с 0), а колонка `кадр` в журнале кадров — `r11FrameNo` из `App.swift:2992`
(с 1); обе присвоены одному и тому же коммиту. Поэтому `latency.frame n` ↔ `frames.кадр n+1`.
Скрипт печатает число расхождений «строк задержки в кадре = событий кадра» при сдвиге 0 и +1 —
по нему видно, какой сдвиг верный (нашла проверка V2: первая редакция отчёта читала «номер
в номер» и приписала медленные события не тем кадрам).

Определения (объявлены до счёта):
- пустой кадр — коммит с `новых_вершин` = 0 (событие пришло, геометрии не дало);
- «в самом пустом кадре» — события, которые забрал пустой кадр;
- «кадр сразу после пустого» — первый следующий коммит той же ячейки, предыдущий коммит которого
  пустой;
- «второй коммит в цикле» — `коммит_в_цикле` ≥ 2;
- «обычный кадр» — не пустой, не сразу после пустого и не второй в цикле (код и объявление
  совпадают: прежняя редакция добавляла события кадра после пустого и в «обычные», нашла
  повторная проверка V2).
Категории пересекаются: кадр сразу после пустого часто и есть второй коммит — скрипт печатает
пересечение отдельно.

Первые 100 событий каждой ячейки — прогрев, в разложение не входят (как в приёмке).

    python3 -I tools/r11b_attribution.py [--latency L] [--frames F]
"""

import argparse
import csv
import math
from collections import defaultdict

CELLS = [("replay_static_a1", "A₁"), ("replay_static_b1", "b1"),
         ("replay_static_b2", "b2"), ("replay_static_b", "b"),
         ("replay_static_a2", "A₂")]
WARMUP_EVENTS = 100


def percentile(values, p):
    if not values:
        return None
    ordered = sorted(values)
    index = max(0, min(len(ordered) - 1, math.ceil(len(ordered) * p) - 1))
    return ordered[index]


def fmt(values):
    if not values:
        return "0 / — / —"
    return "%d / %.2f / %.2f" % (len(values), percentile(values, 0.5), max(values))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--latency", default="reports/r11b-latency.csv")
    parser.add_argument("--frames", default="reports/r11b-frames.csv")
    args = parser.parse_args()

    latency = defaultdict(list)
    with open(args.latency, newline="", encoding="utf-8-sig") as handle:
        for row in csv.DictReader(handle):
            latency[row["cell"]].append({"event": int(row["event"]), "frame": int(row["frame"]),
                                         "ms": float(row["latency_ms"]),
                                         "submit": float(row["t_submit_us"]),
                                         "present": float(row["t_presented_us"])})
    frames = defaultdict(dict)
    with open(args.frames, newline="", encoding="utf-8-sig") as handle:
        for row in csv.DictReader(handle):
            frames[row["ячейка"]][int(row["кадр"])] = {
                "new": int(row["новых_вершин"]), "cycle": int(row["коммит_в_цикле"]),
                "events": int(row["событий"])}

    print("сдвиг кадров: расхождения «строк задержки = событий кадра» по ячейкам")
    for name, label in CELLS:
        per_frame = defaultdict(int)
        for row in latency[name]:
            per_frame[row["frame"]] += 1
        zero = sum(1 for number, data in frames[name].items()
                   if per_frame.get(number, 0) != data["events"])
        one = sum(1 for number, data in frames[name].items()
                  if per_frame.get(number - 1, 0) != data["events"])
        print("  %-3s расхождений при сдвиге 0: %d, при сдвиге +1: %d из %d кадров"
              % (label, zero, one, len(frames[name])))

    print("")
    print("ячейка | событий | в самом пустом кадре | кадр сразу после пустого | "
          "из них второй коммит | обычный кадр, p95")
    print("       |         | N / p50 / max, мс   | N / p50 / max, мс        | "
          "N / p50 / max, мс     | мс")
    for name, label in CELLS:
        rows = [row for row in latency[name] if row["event"] > WARMUP_EVENTS]
        empty, after, second, ordinary, second_rows = [], [], [], [], []
        for row in rows:
            number = row["frame"] + 1
            if number not in frames[name]:
                continue
            here = frames[name][number]
            previous = frames[name].get(number - 1)
            if here["new"] == 0:
                empty.append(row["ms"])
                continue
            # «Обычный кадр» по объявлению исключает и кадр сразу после пустого: иначе одни и те
            # же события попадают и в свою категорию, и в «обычные», и p95 обычного кадра
            # считается по смеси (нашла повторная проверка V2: у b2 50,28 против 49,99).
            previous_empty = previous is not None and previous["new"] == 0
            if previous_empty:
                after.append(row["ms"])
            if here["cycle"] >= 2:
                second.append(row["ms"])
                second_rows.append(row)
            elif not previous_empty:
                ordinary.append(row["ms"])
        ordinary_p95 = percentile(ordinary, 0.95)
        print("%-3s    | %7d | %-19s | %-24s | %-21s | %s"
              % (label, len(rows), fmt(empty), fmt(after), fmt(second),
                 "—" if ordinary_p95 is None else "%.2f" % ordinary_p95))

    print("")
    print("пересечение «второй коммит» × «кадр сразу после пустого», событий:")
    for name, label in CELLS:
        rows = [row for row in latency[name] if row["event"] > WARMUP_EVENTS]
        second_rows = [row for row in rows
                       if frames[name].get(row["frame"] + 1, {}).get("cycle", 0) >= 2]
        inter = [row for row in second_rows
                 if frames[name].get(row["frame"], {}).get("new") == 0]
        print("  %-3s %d из %d" % (label, len(inter), len(second_rows)))

    print("")
    print("кадры (не события): пустых, сразу после пустого, вторых в цикле")
    for name, label in CELLS:
        numbers = sorted(frames[name])
        empty_frames = [n for n in numbers if frames[name][n]["new"] == 0]
        after_frames = [n for n in numbers if n - 1 in frames[name]
                        and frames[name][n - 1]["new"] == 0 and frames[name][n]["new"] != 0]
        second_frames = [n for n in numbers if frames[name][n]["cycle"] >= 2]
        print("  %-3s пустых %d, сразу после пустого %d, вторых в цикле %d"
              % (label, len(empty_frames), len(after_frames), len(second_frames)))

    print("")
    print("время от подачи до показа, медиана по событиям второго коммита против остальных, мс")
    for name, label in CELLS:
        rows = [row for row in latency[name] if row["event"] > WARMUP_EVENTS]
        gap = [row for row in rows if frames[name].get(row["frame"] + 1, {}).get("cycle", 0) >= 2]
        rest = [row for row in rows if row not in gap]
        if not gap:
            print("  %-3s второй коммит в цикле не встречался (0 событий)" % label)
            continue
        print("  %-3s второй коммит %.2f (N %d), обычные %.2f (N %d)"
              % (label,
                 percentile([(row["present"] - row["submit"]) / 1000.0 for row in gap], 0.5),
                 len(gap),
                 percentile([(row["present"] - row["submit"]) / 1000.0 for row in rest], 0.5),
                 len(rest)))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
