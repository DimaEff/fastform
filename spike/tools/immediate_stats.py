#!/usr/bin/env python3
"""R5d: сравнение базовой схемы и немедленного показа (`UIUpdateLink.wantsImmediatePresentation`).

Два артефакта на схему: `latency.csv` (стадии кадра, формат Latency.swift) и `session.log`
(строки `R5i:` из фазы UI-обновления). Считается:
  p50/p95 `t0 → presented`      — то, что видит человек (мс);
  p95 «коммит → показ»          — сколько пути остаётся после нашего кода;
  доля кадров с `expected = 1`  — включился ли немедленный показ вообще;
  доля промахов мимо отсечки    — коммит позже `completionDeadlineTime`;
  `presented − est`             — попал ли кадр в обещанное окно.

Запуск: python3 -I tools/immediate_stats.py --base logs/base --immediate logs/immediate
        [--csv reports/r5d-immediate.csv]
"""

import argparse
import csv
import math
import os
import re
import statistics
import sys

COMMIT = re.compile(
    r"R5i: кадр (\d+) t0=([\d.]+) commit=([\d.]+) deadline=([\d.]+) est=([\d.]+) "
    r"expected=(-?\d+) lowlat=(\d)"
)
SHOWN = re.compile(r"R5i: presented кадр (\d+) t=([\d.]+)")


def percentile(values, q):
    if not values:
        return float("nan")
    ordered = sorted(values)
    index = min(len(ordered) - 1, max(0, int(math.ceil(q * len(ordered))) - 1))
    return ordered[index]


def read_csv(path):
    rows = []
    with open(path, encoding="utf-8", newline="") as handle:
        for row in csv.DictReader(handle):
            try:
                rows.append({key: float(row[key]) for key in
                             ("latency_ms", "t0_us", "t_submit_us", "t_presented_us")})
            except (TypeError, ValueError):
                continue
    return [r for r in rows if r["t_presented_us"] > 0 and r["latency_ms"] > 0]


def read_frames(log_path):
    commits = {}
    shown = {}
    with open(log_path, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            match = COMMIT.search(line)
            if match:
                commits[int(match.group(1))] = {
                    "t0": float(match.group(2)),
                    "commit": float(match.group(3)),
                    "deadline": float(match.group(4)),
                    "est": float(match.group(5)),
                    "expected": int(match.group(6)),
                    "lowlat": int(match.group(7)),
                }
                continue
            match = SHOWN.search(line)
            if match:
                shown[int(match.group(1))] = float(match.group(2))
    frames = []
    for index, info in commits.items():
        presented = shown.get(index, 0.0)
        frames.append({
            "index": index,
            "commit": info["commit"],
            "est": info["est"],
            "expected": info["expected"],
            "lowlat": info["lowlat"],
            "late": (info["commit"] - info["deadline"]) * 1000.0 if info["deadline"] > 0 else None,
            "after_commit": (presented - info["commit"]) * 1000.0 if presented > 0 else None,
            "after_est": (presented - info["est"]) * 1000.0 if presented > 0 and info["est"] > 0 else None,
            "total": (presented - info["t0"]) * 1000.0 if presented > 0 and info["t0"] > 0 else None,
        })
    return frames


def summarise(name, folder):
    csv_path = os.path.join(folder, "latency.csv")
    log_path = os.path.join(folder, "session.log")
    result = {"схема": name, "файл": folder}
    rows = read_csv(csv_path) if os.path.exists(csv_path) else []
    if rows:
        totals = [r["latency_ms"] for r in rows]
        stage = [(r["t_presented_us"] - r["t_submit_us"]) / 1000.0 for r in rows]
        result.update({
            "кадров": len(rows),
            "p50_всего": statistics.median(totals),
            "p95_всего": percentile(totals, 0.95),
            "p95_показ": percentile(stage, 0.95),
        })
    else:
        result.update({"кадров": 0})
    frames = read_frames(log_path) if os.path.exists(log_path) else []
    if frames:
        expected = [f for f in frames if f["expected"] == 1]
        lateness = [f["late"] for f in frames if f["late"] is not None]
        after_commit = [f["after_commit"] for f in frames if f["after_commit"] is not None]
        after_est = [f["after_est"] for f in frames if f["after_est"] is not None]
        totals = [f["total"] for f in frames if f["total"] is not None]
        result.update({
            "кадров_с_инфо": len(frames),
            "expected_доля": len(expected) / len(frames),
            "позже_отсечки_доля": (sum(1 for x in lateness if x > 0) / len(lateness)) if lateness else None,
            "p50_коммит_показ": statistics.median(after_commit) if after_commit else None,
            "p95_коммит_показ": percentile(after_commit, 0.95) if after_commit else None,
            "p50_разница_с_оценкой": statistics.median(after_est) if after_est else None,
            "в_окне_доля": (sum(1 for x in after_est if abs(x) < 4.0) / len(after_est)) if after_est else None,
            "p95_всего_из_журнала": percentile(totals, 0.95) if totals else None,
        })
    else:
        result.update({"кадров_с_инфо": 0})
    return result


def show(row):
    def fmt(key, pattern="%.1f", scale=1.0):
        value = row.get(key)
        return "—" if value is None else pattern % (value * scale)

    print("%s: %s" % (row["схема"], row["файл"]))
    print("  кадров в latency.csv: %s" % (row.get("кадров", 0) or "—"))
    if row.get("кадров"):
        print("  t0 → показ: p50 %s, p95 %s мс; p95 «коммит → показ» %s мс"
              % (fmt("p50_всего"), fmt("p95_всего"), fmt("p95_показ")))
    if row.get("кадров_с_инфо"):
        print("  строк R5i: %d; немедленный показ ожидался в %s %% кадров; позже отсечки %s %%"
              % (row["кадров_с_инфо"], fmt("expected_доля", "%.0f", 100.0),
                 fmt("позже_отсечки_доля", "%.0f", 100.0)))
        print("  коммит → показ: p50 %s, p95 %s мс; presented − оценка: p50 %s мс, в окне ±4 мс %s %%"
              % (fmt("p50_коммит_показ"), fmt("p95_коммит_показ"),
                 fmt("p50_разница_с_оценкой"), fmt("в_окне_доля", "%.0f", 100.0)))
    else:
        print("  строк R5i нет: схема не просила немедленный показ")


def self_check():
    """Синтетика: сдвиг −16,7 мс должен находиться, сдвиг 0 — нет."""
    import tempfile
    failures = 0
    for name, shift_ms, expect_change in [("сдвиг 0", 0.0, False), ("сдвиг −16,7", -16.7, True)]:
        with tempfile.TemporaryDirectory() as folder:
            lines = []
            for index in range(1, 201):
                commit = 5.0 + index * 0.4
                est = commit + 0.033
                deadline = commit + 0.020
                shown = commit + 0.033 + shift_ms / 1000.0
                lines.append("R5i: кадр %d t0=%.6f commit=%.6f deadline=%.6f est=%.6f "
                             "expected=1 lowlat=0" % (index, commit - 0.004, commit,
                                                      deadline, est))
                lines.append("R5i: presented кадр %d t=%.6f" % (index, shown))
            with open(os.path.join(folder, "session.log"), "w", encoding="utf-8") as handle:
                handle.write("\n".join(lines) + "\n")
            row = summarise(name, folder)
            changed = row["p50_коммит_показ"] < 33.0 - 8.0
            ok = changed == expect_change
            print("самопроверка, %s: p50 «коммит → показ» %.1f мс — %s"
                  % (name, row["p50_коммит_показ"], "ок" if ok else "ПРОВАЛ"))
            failures += 0 if ok else 1
    return failures


def main():
    parser = argparse.ArgumentParser(description="R5d: базовая схема против немедленного показа")
    parser.add_argument("--base", help="папка с latency.csv и session.log базовой схемы")
    parser.add_argument("--immediate", help="папка с latency.csv и session.log немедленной схемы")
    parser.add_argument("--csv", help="куда положить сводку")
    args = parser.parse_args()

    if self_check() != 0:
        print("самопроверка не прошла: числам прибора верить нельзя")
        return 1
    if not args.base or not args.immediate:
        print("нужны --base и --immediate")
        return 2

    rows = [summarise("базовая", args.base), summarise("немедленная", args.immediate)]
    for row in rows:
        show(row)
    base, immediate = rows
    if base.get("p95_всего") and immediate.get("p95_всего"):
        delta = base["p95_всего"] - immediate["p95_всего"]
        if delta >= 8.0:
            verdict = "немедленный показ быстрее на %.1f мс (порог 8)" % delta
        elif delta <= -8.0:
            verdict = "немедленный показ МЕДЛЕННЕЕ на %.1f мс" % -delta
        else:
            verdict = "не решено: разница p95 %.1f мс меньше половины тика" % delta
        print()
        print("вердикт: %s" % verdict)
    if args.csv:
        keys = ["схема", "файл", "кадров", "p50_всего", "p95_всего", "p95_показ", "кадров_с_инфо",
                "expected_доля", "позже_отсечки_доля", "p50_коммит_показ", "p95_коммит_показ",
                "p50_разница_с_оценкой", "в_окне_доля"]
        with open(args.csv, "w", encoding="utf-8", newline="") as handle:
            writer = csv.DictWriter(handle, fieldnames=keys, extrasaction="ignore")
            writer.writeheader()
            for row in rows:
                writer.writerow({k: ("" if row.get(k) is None else
                                     ("%.3f" % row[k] if isinstance(row[k], float) else row[k]))
                                 for k in keys})
        print("сводка: %s" % args.csv)
    return 0


if __name__ == "__main__":
    sys.exit(main())
