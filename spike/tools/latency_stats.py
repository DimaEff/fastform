#!/usr/bin/env python3
"""Приёмка и сводка R5: latency.csv с устройства (формат — spike/app/App/Latency.swift).

Считает p50/p95/p99 по каждой ячейке `cell`, проверяет, что все 8 ячеек на месте и в каждой
N >= 1000 событий, и печатает вердикты:
  W1-A   — live/static: p95 <= 55 мс, p99 <= 60 мс (решение D5, 2026-11-28; исходные
           35/50 из plan/50 §1 недостижимы на 60 Гц — их съедает один показ кадра);
  W1-AΔ  — live: p95(wasm) - p95(static) <= 16,7 мс (один кадр 60 Гц);
  кадр   — p95(CPU) + p95(GPU) против бюджета 8,33 мс (F4).

Запуск: python3 -I tools/latency_stats.py [--scope full|replay] reports/latency.csv
        --scope replay — прогоны R5b и любая проверка без живых ячеек (4 реплея вместо 8).
Код возврата 1 — приёмка не пройдена (ячейки нет, N мало, NaN, порог пробит).
"""

import csv
import math
import sys

MIN_EVENTS = 1000
# D5 (2026-11-28): порог собран как 33,3 (два тика 60 Гц) + 3,0 (доставка пера) + 2,0 (наша
# работа) над худшей ячейкой R5g и возвращён числом. Отчёты R5b–R5l остаются с прежними порогами —
# это история; приёмка новых прогонов идёт по D5.
W1A_P95 = 55.0
W1A_P99 = 60.0
W1A_DELTA = 16.7
FRAME_BUDGET = 8.33

# `--scope replay` — приёмка прогонов R5b: там только реплеи (человека нет), живых ячеек быть
# не должно, и W1-A по ним не считается. Полная приёмка R5 — все восемь ячеек.
SCOPES = {
    "full": [f"{source}_{path}_{state}"
             for source in ("live", "replay")
             for path in ("static", "wasm")
             for state in ("cold", "warm")],
    "replay": [f"replay_{path}_{state}"
               for path in ("static", "wasm")
               for state in ("cold", "warm")],
}


def fail(message):
    print(f"R5: ОШИБКА: {message}")
    sys.exit(1)


def percentile(values, p):
    if not values:
        return math.nan
    ordered = sorted(values)
    index = max(0, math.ceil(len(ordered) * p) - 1)
    return ordered[min(index, len(ordered) - 1)]


def load(path):
    with open(path, newline="") as f:
        reader = csv.DictReader(f)
        expected = {"cell", "path", "source", "state", "event", "stroke", "samples",
                    "latency_ms", "t0_us", "t_proc_us", "t_frame_us", "t_drawable_us",
                    "t_submit_us", "t_presented_us", "cpu_ms", "gpu_ms", "frame"}
        missing = expected - set(reader.fieldnames or [])
        if missing:
            fail(f"в CSV нет колонок: {sorted(missing)}")
        rows = list(reader)
    if not rows:
        fail("CSV пуст")
    return rows


def group(rows):
    cells = {}
    for row in rows:
        cells.setdefault(row["cell"], []).append(row)
    return cells


def cell_stats(rows):
    latencies = []
    cpus = []
    works = []
    waits = []
    gpus = []
    gpu_missing = 0
    for row in rows:
        try:
            latency = float(row["latency_ms"])
            cpu = float(row["cpu_ms"])
            gpu = float(row["gpu_ms"])
            drawable = float(row["t_drawable_us"])
            submit = float(row["t_submit_us"])
            frame = float(row["t_frame_us"])
        except ValueError:
            fail(f"нечисловая ячейка в строке события {row['event']}")
        if math.isnan(latency) or math.isnan(cpu):
            fail(f"NaN в ячейке {row['cell']} на событии {row['event']}")
        latencies.append(latency)
        cpus.append(cpu)
        # Работа — от получения буфера до commit; ожидание буфера — от начала кадра до него.
        works.append((submit - drawable) / 1000)
        waits.append((drawable - frame) / 1000)
        # -1 — приложение не получило gpuStartTime/gpuEndTime и честно это записало
        if gpu >= 0:
            gpus.append(gpu)
        else:
            gpu_missing += 1
    strokes = len({row["stroke"] for row in rows})
    frames = len({row["frame"] for row in rows})
    return {
        "n": len(latencies),
        "p50": percentile(latencies, 0.50),
        "p95": percentile(latencies, 0.95),
        "p99": percentile(latencies, 0.99),
        "max": max(latencies),
        "cpu95": percentile(cpus, 0.95),
        "work95": percentile(works, 0.95),
        "wait95": percentile(waits, 0.95),
        "gpu95": percentile(gpus, 0.95) if gpus else math.nan,
        "gpuMissing": gpu_missing,
        "strokes": strokes,
        "frames": frames,
    }


def parse_args(argv):
    scope = "full"
    paths = []
    i = 1
    while i < len(argv):
        if argv[i] == "--scope":
            if i + 1 >= len(argv) or argv[i + 1] not in SCOPES:
                print(f"usage: --scope {{{'|'.join(SCOPES)}}}", file=sys.stderr)
                sys.exit(2)
            scope = argv[i + 1]
            i += 2
            continue
        paths.append(argv[i])
        i += 1
    if len(paths) != 1:
        print("usage: latency_stats.py [--scope full|replay] <latency.csv>", file=sys.stderr)
        sys.exit(2)
    return SCOPES[scope], paths[0]


def main():
    required, path = parse_args(sys.argv)
    rows = load(path)
    cells = group(rows)
    stats = {name: cell_stats(rows) for name, rows in cells.items()}

    print(f"{'ячейка':22s} {'N':>6s} {'штрих':>6s} {'кадр':>6s} "
          f"{'p50':>7s} {'p95':>7s} {'p99':>7s} {'max':>7s} "
          f"{'работа95':>9s} {'ожид.буф':>9s} {'CPU95':>7s} {'GPU95':>7s} {'без GPU':>8s}")
    for name in sorted(stats):
        s = stats[name]
        print(f"{name:22s} {s['n']:6d} {s['strokes']:6d} {s['frames']:6d} "
              f"{s['p50']:7.1f} {s['p95']:7.1f} {s['p99']:7.1f} {s['max']:7.1f} "
              f"{s['work95']:9.2f} {s['wait95']:9.2f} {s['cpu95']:7.2f} {s['gpu95']:7.2f} "
              f"{s['gpuMissing']:8d}")

    problems = []
    for name in required:
        if name not in stats:
            problems.append(f"нет ячейки {name}")
        elif stats[name]["n"] < MIN_EVENTS:
            problems.append(f"в {name} только {stats[name]['n']} событий, нужно {MIN_EVENTS}")

    verdicts = []
    for state in ("cold", "warm"):
        live_static = stats.get(f"live_static_{state}")
        live_wasm = stats.get(f"live_wasm_{state}")
        if live_static:
            ok = live_static["p95"] <= W1A_P95 and live_static["p99"] <= W1A_P99
            verdicts.append((
                f"W1-A ({state})",
                f"p95 {live_static['p95']:.1f} / p99 {live_static['p99']:.1f} мс "
                f"при пороге {W1A_P95:.0f} / {W1A_P99:.0f}",
                ok,
            ))
        # Гейт односторонний: WASM не должен быть медленнее static больше, чем на кадр.
        # Отрицательная дельта — WASM быстрее — гейт не нарушает.
        if live_static and live_wasm:
            delta = live_wasm["p95"] - live_static["p95"]
            verdicts.append((
                f"W1-AΔ live ({state})",
                f"p95 wasm {live_wasm['p95']:.1f} − static {live_static['p95']:.1f} = "
                f"{delta:+.1f} мс, порог {W1A_DELTA:.1f}",
                delta <= W1A_DELTA,
            ))
        replay_static = stats.get(f"replay_static_{state}")
        replay_wasm = stats.get(f"replay_wasm_{state}")
        if replay_static and replay_wasm:
            delta = replay_wasm["p95"] - replay_static["p95"]
            verdicts.append((
                f"W1-AΔ replay ({state})",
                f"p95 wasm {replay_wasm['p95']:.1f} − static {replay_static['p95']:.1f} = "
                f"{delta:+.1f} мс, порог {W1A_DELTA:.1f}",
                delta <= W1A_DELTA,
            ))

    for name in sorted(stats):
        s = stats[name]
        if math.isnan(s["gpu95"]):
            problems.append(f"{name}: GPU-времени кадра нет ни в одной строке")
            continue
        # Бюджет кадра — про наш конвейер: работа (t_drawable → commit) плюс GPU. Ожидание
        # свободного буфера презентации сюда не входит — это глубина конвейера системы.
        frame = s["work95"] + s["gpu95"]
        verdicts.append((
            f"кадр {name}",
            f"работа {s['work95']:.2f} + GPU {s['gpu95']:.2f} = {frame:.2f} мс "
            f"против бюджета {FRAME_BUDGET:.2f} (ожидание буфера p95 "
            f"{s['wait95']:.2f} мс — отдельно)",
            frame <= FRAME_BUDGET,
        ))

    print()
    for name, detail, ok in verdicts:
        print(f"R5: {name}: {detail} → {'выполнен' if ok else 'ПРОВАЛ'}")
        if not ok:
            problems.append(f"{name}: {detail}")

    if problems:
        for problem in problems:
            print(f"R5: {problem}")
        print("R5: ПРИЁМКА НЕ ПРОЙДЕНА")
        sys.exit(1)
    print("R5: ПРИЁМКА ПРОЙДЕНА")


if __name__ == "__main__":
    main()
