#!/usr/bin/env python3
"""R4b: приёмка живого прогона «режим сравнения на живой руке» по журналу приложения.

Проверяет не числа, а пригодность журнала: три маркера ячеек на своих местах, по 25
законченных штрихов в каждой ячейке, не меньше 200 кадров на ячейку, отсутствие строк
ячейки A после B, растущие номера кадров, механическую и воспринимаемую задержку в
осмысленном диапазоне и согласованность `Δ_tip` с `Δ` (в A хвоста нет, в B он может
только отодвинуть кончик вперёд по времени). Печатает квантили по ячейкам и пишет CSV.

usage: python3 -I tools/r4b_stats.py <session.log> [--csv reports/r4b-latency.csv]
"""
import csv
import re
import sys

COLUMNS = ["cell", "kind", "metric", "n", "p50", "p95", "p99", "max"]

HEADER = "R4: полоса PencilKit"
MARK_A = "R4d: ячейка A — 25 штрихов"
MARK_B = "R4d: ячейка B — предсказание кончика включено"
MARK_END = "R4d: конец"

STROKE = re.compile(r"R4: штрих \d+, сэмплов \d+")
NO_TIME = re.compile(r"R4: presented кадр (\d+) штрих \d+ — времени нет")
# `R4: presented кадр 12 штрих 3 сэмплов 60 t_content=… t_presented=… Δ=33.68 ячейка=A
#  t_tip=… Δ_tip=…`
ROW = re.compile(r"R4: presented кадр (\d+) штрих \d+ сэмплов \d+ "
                 r"t_content=([\d.]+) t_presented=([\d.]+) Δ=(-?[\d.]+) "
                 r"ячейка=([AB]) штрих_ячейки=(\d+) t_tip=([\d.]+) Δ_tip=(-?[\d.]+)")

STROKES_PER_CELL = 25
MIN_FRAMES_PER_CELL = 200
DELTA_MIN, DELTA_MAX = 0.0, 1000.0
TIP_SAME_MAX = 2.0     # A: хвоста нет, кончик — тот же сэмпл
TIP_AHEAD_MAX = 2.0    # B: догадка не может оказаться позади доставленного
BROKEN_SHARE_MAX = 0.02
BROKEN_ABS_MAX = 3
EDGE_FRAMES = 4        # кадры у границ штриха: без предсказания и на подъёме пера


def quantile(values, percent):
    if not values:
        return 0.0
    index = min(len(values) - 1, int(percent / 100 * len(values)))
    return values[index]


def refuse(message):
    print(f"ОТКАЗ: {message}")
    return 1


def read(path):
    markers = {"A": [], "B": [], "end": []}
    headers = []
    strokes = []
    no_time = 0
    rows = []
    with open(path, encoding="utf-8", errors="replace") as handle:
        for number, line in enumerate(handle, 1):
            if HEADER in line:
                headers.append(number)
            if MARK_A in line:
                markers["A"].append(number)
            elif MARK_B in line:
                markers["B"].append(number)
            elif MARK_END in line:
                markers["end"].append(number)
            elif STROKE.search(line):
                strokes.append(number)
            elif NO_TIME.search(line):
                no_time += 1
            else:
                match = ROW.search(line)
                if match:
                    rows.append({"line": number, "index": int(match.group(1)),
                                 "content": float(match.group(2)),
                                 "presented": float(match.group(3)),
                                 "delta": float(match.group(4)),
                                 "cell": match.group(5),
                                 "stroke": int(match.group(6)),
                                 "tip": float(match.group(7)),
                                 "delta_tip": float(match.group(8))})
    return headers, markers, strokes, no_time, rows


def section_bounds(markers):
    a, b, end = markers["A"][0], markers["B"][0], markers["end"][0]
    return a, b, end


def stats(values):
    ordered = sorted(values)
    return {"n": len(ordered), "p50": quantile(ordered, 50), "p95": quantile(ordered, 95),
            "p99": quantile(ordered, 99), "max": ordered[-1] if ordered else 0.0}


def per_stroke_medians(rows, field):
    by_stroke = {}
    for row in rows:
        by_stroke.setdefault(row["stroke"], []).append(row[field])
    return [sorted(v)[len(v) // 2] for v in by_stroke.values()]


def main(argv):
    if not argv or argv[0].startswith("-"):
        print("R4b: нужен журнал: tools/r4b_stats.py <session.log> [--csv …]",
              file=sys.stderr)
        return 2
    path = argv[0]
    csv_path = None
    if "--csv" in argv:
        csv_path = argv[argv.index("--csv") + 1]

    headers, markers, stroke_lines, no_time, rows = read(path)
    if not headers:
        return refuse("в журнале нет строки запуска «R4: полоса PencilKit»")
    start = headers[-1]

    for name, title in (("A", "ячейки A"), ("B", "ячейки B"), ("end", "конца")):
        if len(markers[name]) != 1:
            return refuse(f"служебная строка {title} встречается {len(markers[name])} раз "
                          f"вместо одного раза")
    a, b, end = section_bounds(markers)
    if not start < a < b < end:
        return refuse(f"служебные строки не в порядке: запуск {start}, A {a}, B {b}, "
                      f"конец {end}")

    in_a = [line for line in stroke_lines if start < line < a]
    in_b = [line for line in stroke_lines if b < line < end]
    if len(in_a) != STROKES_PER_CELL:
        return refuse(f"в ячейке A {len(in_a)} законченных штрихов вместо {STROKES_PER_CELL}")
    if len(in_b) != STROKES_PER_CELL:
        return refuse(f"в ячейке B {len(in_b)} законченных штрихов вместо {STROKES_PER_CELL}")

    live = [row for row in rows if row["line"] > start and row["delta"] > DELTA_MIN
            and row["delta"] < DELTA_MAX]
    broken = [row for row in rows if row["line"] > start
              and not (DELTA_MIN < row["delta"] < DELTA_MAX)]
    limit = max(BROKEN_ABS_MAX, BROKEN_SHARE_MAX * len(rows))
    if len(broken) > limit:
        return refuse(f"задержка вне {DELTA_MIN:.0f}…{DELTA_MAX:.0f} мс в {len(broken)} строках "
                      f"из {len(rows)} (допуск {limit:.0f})")

    cell_a = [row for row in live if row["cell"] == "A"]
    cell_b = [row for row in live if row["cell"] == "B"]
    for cell, name in (("A", "A"), ("B", "B")):
        if len(cell_a if cell == "A" else cell_b) < MIN_FRAMES_PER_CELL:
            return refuse(f"в ячейке {name} {len(cell_a if cell == 'A' else cell_b)} кадров "
                          f"при минимуме {MIN_FRAMES_PER_CELL}")

    for cell, data in (("A", cell_a), ("B", cell_b)):
        ordinals = sorted({row["stroke"] for row in data})
        if ordinals[0] != 1 or ordinals[-1] != STROKES_PER_CELL \
                or ordinals[-1] - ordinals[0] + 1 != len(ordinals):
            return refuse(f"в ячейке {cell} кадры покрывают штрихи {ordinals[0]}…"
                          f"{ordinals[-1]} ({len(ordinals)} разных) вместо диапазона "
                          f"1…{STROKES_PER_CELL} без пропусков")

    first_b = min(row["line"] for row in cell_b)
    after = [row for row in cell_a if row["line"] > first_b]
    if after:
        return refuse(f"{len(after)} строк ячейки A после первой строки ячейки B "
                      f"(строка {first_b})")

    indexes = [row["index"] for row in live]
    for prev, cur in zip(indexes, indexes[1:]):
        if cur <= prev:
            return refuse(f"номера кадров не растут: {prev} → {cur}")

    same = [row for row in cell_a
            if abs(row["delta_tip"] - row["delta"]) > TIP_SAME_MAX]
    if same:
        return refuse(f"в ячейке A кончик расходится с доставленным сэмплом больше чем на "
                      f"{TIP_SAME_MAX} мс в {len(same)} строках (первая — {same[0]['index']})")
    ahead = [row for row in cell_b if row["delta_tip"] > row["delta"] + TIP_AHEAD_MAX]
    if ahead:
        return refuse(f"в ячейке B кончик оказался позади доставленного сэмпла в "
                      f"{len(ahead)} строках (первая — {ahead[0]['index']})")

    out_rows = []
    for cell, data in (("A", cell_a), ("B", cell_b)):
        for kind, values in (("frame", [row["delta"] for row in data]),
                             ("frame_tip", [row["delta_tip"] for row in data])):
            figure = stats(values)
            out_rows.append({"cell": cell, "kind": kind, "metric": "ms", **figure})
            print(f"R4b: ячейка {cell}, {kind}: N {figure['n']}, "
                  f"p50 {figure['p50']:.2f} / p95 {figure['p95']:.2f} / "
                  f"p99 {figure['p99']:.2f} / max {figure['max']:.2f} мс")
        for kind, field in (("stroke", "delta"), ("stroke_tip", "delta_tip")):
            medians = per_stroke_medians(data, field)
            figure = stats(medians)
            out_rows.append({"cell": cell, "kind": kind, "metric": "ms", **figure})
            print(f"R4b: ячейка {cell}, {kind}: штрихов {figure['n']}, "
                  f"p50 {figure['p50']:.2f} / p95 {figure['p95']:.2f} / "
                  f"p99 {figure['p99']:.2f} / max {figure['max']:.2f} мс")
        # Хвост и польза догадки живут в разных местах штриха: кадры без догадки — первые и
        # последние четыре кадра штриха (перо поднято или ещё не пришло предсказание), догадка
        # работает в середине. Эти разбиения — отчётные строки CSV, вердикт приёмки от них не
        # зависит. Позиция считается по порядку предъявления внутри штриха.
        by_stroke = {}
        for row in data:
            by_stroke.setdefault(row["stroke"], []).append(row)
        start = [row for rows_in_stroke in by_stroke.values()
                 for position, row in enumerate(sorted(rows_in_stroke,
                                                       key=lambda item: item["index"]))
                 if position < EDGE_FRAMES]
        end = [row for rows_in_stroke in by_stroke.values()
               for position, row in enumerate(sorted(rows_in_stroke,
                                                     key=lambda item: item["index"]))
               if position >= len(rows_in_stroke) - EDGE_FRAMES]
        middle = [row for rows_in_stroke in by_stroke.values()
                  for position, row in enumerate(sorted(rows_in_stroke,
                                                        key=lambda item: item["index"]))
                  if EDGE_FRAMES <= position < len(rows_in_stroke) - EDGE_FRAMES]
        for kind, rows_part, field in (("frame_start", start, "delta"),
                                       ("frame_mid", middle, "delta"),
                                       ("frame_end", end, "delta"),
                                       ("frame_tip_start", start, "delta_tip"),
                                       ("frame_tip_mid", middle, "delta_tip"),
                                       ("frame_tip_end", end, "delta_tip")):
            figure = stats([row[field] for row in rows_part])
            out_rows.append({"cell": cell, "kind": kind, "metric": "ms", **figure})
            print(f"R4b: ячейка {cell}, {kind}: N {figure['n']}, "
                  f"p50 {figure['p50']:.2f} / p95 {figure['p95']:.2f} / "
                  f"p99 {figure['p99']:.2f} / max {figure['max']:.2f} мс")

    print(f"R4b: кадров без времени показа {no_time}, отброшено по диапазону {len(broken)}")
    print(f"R4b: приёмка пройдена — A {len(cell_a)} кадров, B {len(cell_b)} кадров, "
          f"по {STROKES_PER_CELL} штрихов в ячейке")

    if csv_path:
        with open(csv_path, "w", encoding="utf-8", newline="") as handle:
            writer = csv.DictWriter(handle, fieldnames=COLUMNS)
            writer.writeheader()
            for row in out_rows:
                writer.writerow({key: (f"{row[key]:.2f}" if key in
                                      ("p50", "p95", "p99", "max") else row[key])
                                 for key in COLUMNS})
        print(f"R4b: записано {csv_path}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
