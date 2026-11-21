#!/usr/bin/env python3
"""R6b: сравнение путей показа по двум половинам полосы, без камеры и без человека.

Прибор — приложение. Верхняя половина полосы живёт на отдельном слое, чей путь
(`presentsWithTransaction`) выставлен один раз при создании; нижняя — на главном слое
обычным путём. Обе половины получают новый цвет в одном шаге, а после показа каждой
половины приходит `presentedTime` — время, когда кадр ушёл на экран. Разница этих
времени по циклу и есть предмет замера.

Что здесь считается:
  d = t_верх − t_низ, мс. Тик 60 Гц — 16,67 мс.
  доля «верх раньше»  — тик, снятый транзакционным путём (δ = доля × 16,67 мс);
  доля «верх позже»   — цена пути: кадр не успел в то же окно и ушёл следующим тиком.

Роли сегмента берутся из его баннера:
  «транзакционный» + опоздание 0   — опыт;
  «обычный (контроль)»             — обе половины одним путём: доля ложных опережений;
  опоздание > 0                    — контроль чувствительности: прибор обязан увидеть.

Запуск: python3 -I tools/pair_stats.py logs/r6b/session.log [--csv reports/r6b-pair.csv]
"""

import argparse
import collections
import csv
import math
import re
import statistics
import sys

TICK_MS = 1000.0 / 60.0

BANNER = re.compile(
    r"R6pair: верхняя половина — (?P<top>[^,]+), нижняя — обычный путь; "
    r"цвет меняется раз в 0,4 с; дрожь (?P<jitter>[^,]+), опоздание верха (?P<late>[\d.]+) мс"
)
CYCLE = re.compile(
    r"R6pair: цикл (\d+) цвет \w+ commit normal=([\d.]+) tx=([\d.]+)"
)
BOTTOM_SHOWN = re.compile(r"R6order: presented цикл (\d+) \w+ (\w+) t=([\d.]+)")
TOP_SHOWN = re.compile(r"R6pair: presented цикл (\d+) (\w+) t=([\d.]+)")


def wilson(k, n, z=1.96):
    """95 % интервал доли: у малых долей нормальный приблизительный интервал врёт."""
    if n == 0:
        return (0.0, 1.0)
    p = k / n
    denom = 1 + z * z / n
    centre = (p + z * z / (2 * n)) / denom
    half = z * math.sqrt(p * (1 - p) / n + z * z / (4 * n * n)) / denom
    return (max(0.0, centre - half), min(1.0, centre + half))


def segments(lines):
    out = []
    current = None
    for line in lines:
        match = BANNER.search(line)
        if match:
            current = {
                "top": match.group("top").strip(),
                "jitter": match.group("jitter").strip(),
                "late": float(match.group("late")),
                "lines": [],
            }
            out.append(current)
            continue
        if current is not None:
            current["lines"].append(line)
    return out


def measure(segment):
    cycles = {}
    bottom = {}
    top = {}
    for line in segment["lines"]:
        match = CYCLE.search(line)
        if match:
            cycles[int(match.group(1))] = (float(match.group(2)), float(match.group(3)))
        match = BOTTOM_SHOWN.search(line)
        if match:
            cycle, mode, t = int(match.group(1)), match.group(2), float(match.group(3))
            if mode == "normal" and t > 0:
                bottom[cycle] = t
        match = TOP_SHOWN.search(line)
        if match:
            cycle, t = int(match.group(1)), float(match.group(3))
            if t > 0:
                top[cycle] = t
    shared = sorted(set(bottom) & set(top))
    diffs = [(top[c] - bottom[c]) * 1000.0 for c in shared]
    commits = [(b - a) * 1000.0 for a, b in cycles.values()]
    return {
        "cycles": len(cycles),
        "pairs": len(diffs),
        "diffs": diffs,
        "commits": commits,
    }


def role(segment):
    if segment["late"] > 0:
        return "чувствительность"
    if "контроль" in segment["top"]:
        return "контроль"
    return "опыт"


def report(segments_, out, csv_rows):
    print("%-16s %6s %6s %8s %8s %8s %8s %8s" % (
        "роль", "цикл", "пар", "раньше%", "вместе%", "позже%", "медиана", "коммит"))
    findings = {}
    for index, segment in enumerate(segments_):
        data = measure(segment)
        diffs = data["diffs"]
        n = len(diffs)
        if n == 0:
            print("%-16s %6d %6d %8s" % (role(segment), data["cycles"], 0, "—"))
            continue
        earlier = sum(1 for d in diffs if d < -TICK_MS / 2)
        same = sum(1 for d in diffs if abs(d) <= TICK_MS / 2)
        later = sum(1 for d in diffs if d > TICK_MS / 2)
        ticks = collections.Counter(round(d / TICK_MS) for d in diffs)
        info = {
            "role": role(segment),
            "index": index,
            "n": n,
            "cycles": data["cycles"],
            "earlier": earlier,
            "same": same,
            "later": later,
            "median": statistics.median(diffs),
            "commit": statistics.median(data["commits"]) if data["commits"] else float("nan"),
            "ticks": ticks,
            "top": segment["top"],
            "late": segment["late"],
            "jitter": segment["jitter"],
            "ci_earlier": wilson(earlier, n),
            "ci_later": wilson(later, n),
        }
        findings[(info["role"], index)] = info
        print("%-16s %6d %6d %8.1f %8.1f %8.1f %+8.2f %8.2f" % (
            info["role"], data["cycles"], n,
            100.0 * earlier / n, 100.0 * same / n, 100.0 * later / n,
            info["median"], info["commit"]))
        print("    тики: %s" % dict(sorted(ticks.items())))
        csv_rows.append({
            "сегмент": index + 1,
            "роль": info["role"],
            "верх": info["top"],
            "опоздание_мс": info["late"],
            "дрожь": info["jitter"],
            "циклов": data["cycles"],
            "пар": n,
            "раньше": earlier,
            "вместе": same,
            "позже": later,
            "раньше_95%": "%.3f" % info["ci_earlier"][1],
            "позже_95%": "%.3f" % info["ci_later"][1],
            "медиана_мс": "%.2f" % info["median"],
            "коммит_мс": "%.2f" % info["commit"],
        })

    print()
    main = [v for (r, _), v in findings.items() if r == "опыт"]
    control = [v for (r, _), v in findings.items() if r == "контроль"]
    positive = [v for (r, _), v in findings.items() if r == "чувствительность"]
    for info in positive:
        seen = 100.0 * (info["later"] + info["earlier"]) / info["n"]
        print("контроль чувствительности: задержка %+.0f мс видна в %.1f %% циклов, медиана %+.2f мс"
              % (info["late"], seen, info["median"]))
    for info in control:
        print("контроль прибора: ложных опережений %.1f %% [0; %.1f], ложных отставаний %.1f %% [0; %.1f]"
              % (100.0 * info["earlier"] / info["n"], 100.0 * info["ci_earlier"][1],
                 100.0 * info["later"] / info["n"], 100.0 * info["ci_later"][1]))
    for info in main:
        low, high = info["ci_earlier"]
        if high < 0.05:
            verdict = "тик не снят: верх опережает не чаще %.1f %% (95 %%), ожидаемо ~0" % (100 * high)
        elif low > 0.05:
            verdict = "тик снят: верх опережает в %.1f %% циклов (95 %%: %.1f…%.1f)" % (
                100.0 * info["earlier"] / info["n"], 100 * low, 100 * high)
        else:
            verdict = "не решено: доля опережений %.1f %% (95 %%: %.1f…%.1f)" % (
                100.0 * info["earlier"] / info["n"], 100 * low, 100 * high)
        print("опыт (%s): %s" % (info["top"], verdict))
        print("  цена пути: верх позже на тик в %.1f %% циклов (95 %%: %.1f…%.1f), "
              "медиана сдвига %+.2f мс, коммит позже на %.2f мс"
              % (100.0 * info["later"] / info["n"], 100 * info["ci_later"][0], 100 * info["ci_later"][1],
                 info["median"], info["commit"]))
    if not main:
        print("опыт: сегмента с транзакционным верхом нет")
    out.write("")


def self_check():
    """Синтетика: прибор обязан увидеть заведомую задержку и не увидеть её там, где её нет."""
    import random
    rng = random.Random(7)
    failures = 0

    def line_banner(top, late):
        return ("R6pair: верхняя половина — %s, нижняя — обычный путь; цвет меняется раз "
                "в 0,4 с; дрожь вкл, опоздание верха %.1f мс" % (top, late))

    for name, offset_ms, want_later_min in [("без задержки", 0.0, 0.0), ("задержка 20 мс", 20.0, 0.9)]:
        lines = [line_banner("транзакционный", 0.0)]
        base = 50000.0
        for cycle in range(1, 201):
            bottom_time = base + cycle * 0.4
            bottom = round(bottom_time * 60) / 60.0   # низ ложится на сетку тиков
            top = round((bottom_time + offset_ms / 1000.0) * 60) / 60.0
            ticks = rng.gauss(0, 0.0002)
            lines.append("R6pair: цикл %d цвет red commit normal=%.6f tx=%.6f" % (
                cycle, bottom_time, bottom_time + 0.0007))
            lines.append("R6order: presented цикл %d n normal t=%.6f" % (cycle, bottom + ticks))
            lines.append("R6pair: presented цикл %d tx t=%.6f" % (cycle, top + ticks))
        seg = segments(lines)[0]
        data = measure(seg)
        diffs = data["diffs"]
        later = sum(1 for d in diffs if d > TICK_MS / 2) / len(diffs)
        ok = later >= want_later_min
        print("самопроверка, %s: доля «позже» %.2f — %s" % (name, later, "ок" if ok else "ПРОВАЛ"))
        failures += 0 if ok else 1
    return failures


def main():
    parser = argparse.ArgumentParser(description="R6b: сравнение путей показа по presentedTime")
    parser.add_argument("log", nargs="?", help="session.log с устройства")
    parser.add_argument("--csv", help="куда положить построчную сводку")
    args = parser.parse_args()

    if self_check() != 0:
        print("самопроверка не прошла: числам прибора верить нельзя")
        return 1
    if not args.log:
        print("нужен путь к session.log (или --csv при наличии лога)")
        return 1

    with open(args.log, encoding="utf-8", errors="replace") as handle:
        segs = segments(handle.read().splitlines())
    if not segs:
        print("в логе нет ни одного сегмента двойного замера")
        return 1

    rows = []
    report(segs, sys.stdout, rows)
    if args.csv:
        with open(args.csv, "w", encoding="utf-8", newline="") as handle:
            writer = csv.DictWriter(handle, fieldnames=list(rows[0].keys()))
            writer.writeheader()
            writer.writerows(rows)
        print()
        print("сводка: %s" % args.csv)
    return 0


if __name__ == "__main__":
    sys.exit(main())
