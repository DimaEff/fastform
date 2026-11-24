#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""R10: приёмка прогона масштаба документа (`runs/R10-scale.md`).

Читает три CSV, снятых с устройства, и **падает**, если:
  • хотя бы одна из 64 ячеек (4 документа × 4 варианта × 4 фазы) пуста;
  • в ячейке меньше 30 показанных кадров (p99 по меньшему числу — это максимум двух-трёх);
  • в числах есть NaN/inf или отрицательные времена;
  • нет строки 1M по любому из четырёх вариантов в `r10-docs.csv` или строк длинного
    штриха по обоим путям;
  • нет контроля дрейфа (`10k-control`);
  • числа не проходят проверку правдоподобия: нулевые или отрицательные времена, медиана
    стоимости ячейки вне 0,05…2000 мс, медиана интервала кадров не 60 Гц ± 5 %, открытие 1M
    вне 5…10000 мс, геометрия события вне 1…100000 мкс, footprint вне 1000…4000000 КБ,
    построение документа не положительно — так ловится перепутанная единица;
  • W4/E5 или E8 провалены (код возврата 1, чтобы `make r10` не зеленел на провале гейта);
  • «R10: конец» не был записан (тогда файлов вообще нет).

Печатает p50/p95/p99 стоимости кадра по каждой ячейке, вердикт W4/E5 и E8 — числами,
и кладёт сводку в `reports/r10-summary.csv`.

Стоимость кадра = `кодирование_мкс` + `gpu_мкс` (объявлено в файле прогона, п. 1).
Стоимость события рисования (E8) = `геометрия_мкс` + `кодирование_мкс` + `gpu_мкс` (п. 7).

usage: python3 -I tools/r10_stats.py [--frames F] [--docs D] [--stroke S] [--csv C]
"""

import argparse
import csv
import math
import os
import sys

DOCS = ["1k", "10k", "50k", "1m"]
VARIANTS = ["A", "B", "C", "D"]
PHASES = ["fit", "pan1to1", "zoom4", "zoomanim"]
MIN_FRAMES = 30
# «Установившийся режим» — все кадры фазы, кроме первых 20 (объявлено в файле прогона, п. 4).
# Отсев — по номеру кадра ВНУТРИ фазы, а не по сквозному номеру прогона: он растёт от начала
# сессии, и при сквозном счёте отсев срабатывал только в самой первой ячейке прогона.
STEADY_SKIP = 20
# Правдоподобие: медиана стоимости ячейки в миллисекундах и медиана интервала кадров.
COST_MIN_MS = 0.05
COST_MAX_MS = 2000.0
FRAME_INTERVAL_US = 16666.0
FRAME_INTERVAL_TOLERANCE = 0.05

W4_P95_PASS = 8.33   # мс, design/40:526
W4_P95_FAIL = 16.7
E8_OPEN_PASS = 1000.0   # мс
E8_OPEN_FAIL = 2000.0
E8_DRAW_PASS = 20.0     # мс
E8_DRAW_FAIL = 33.0

# Правдоподобие файлов, которые до сих пор только читались для таблиц: открытие не может
# занять меньше 5 мс (генерация и загрузка в GPU на этом устройстве), геометрия события
# длинного штриха — меньше 1 мкс. Так ловится перепутанная единица и выдуманное число.
OPEN_MIN_MS = 5.0
OPEN_MAX_MS = 10000.0
GEOMETRY_MIN_US = 1.0
GEOMETRY_MAX_US = 100000.0
BUILD_MIN_MS = 0.1
FOOTPRINT_MIN_KB = 1000.0
FOOTPRINT_MAX_KB = 4000000.0


def fail(message):
    print("R10: ПРИЁМКА НЕ ПРОЙДЕНА — " + message, file=sys.stderr)
    sys.exit(1)


def read_csv(path):
    if not os.path.exists(path):
        fail("файла нет: %s" % path)
    with open(path, encoding="utf-8-sig", newline="") as handle:
        rows = list(csv.DictReader(handle))
    if not rows:
        fail("файл пуст: %s" % path)
    return rows


def number(row, key, path):
    try:
        value = float(row[key].strip())
    except (KeyError, ValueError):
        fail("%s: колонка %r не число в строке %r" % (path, key, row))
    if math.isnan(value) or math.isinf(value):
        fail("%s: NaN/inf в колонке %r" % (path, key))
    return value


def percentile(values, p):
    """Тот же порядковый метод, что в Swift (`ScaleRunner.percentile`): ceil(n·p)-й элемент."""
    if not values:
        return float("nan")
    ordered = sorted(values)
    index = max(0, min(len(ordered) - 1, int(math.ceil(len(ordered) * p)) - 1))
    return ordered[index]


def fmt(value):
    return "%.2f" % value


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--frames", default=os.path.join("reports", "r10-frames.csv"))
    parser.add_argument("--docs", default=os.path.join("reports", "r10-docs.csv"))
    parser.add_argument("--stroke", default=os.path.join("reports", "r10-stroke.csv"))
    parser.add_argument("--csv", default=os.path.join("reports", "r10-summary.csv"))
    args = parser.parse_args()

    frames = read_csv(args.frames)
    docs = read_csv(args.docs)
    strokes = read_csv(args.stroke)
    check_docs(docs, args.docs)

    # --- Кадры: ячейки, N, стоимости -------------------------------------------------------
    # Пропущенные компоновщиком кадры (`показан` = 0) в стоимость не входят: это не наш кадр.
    # Их число печатается — но ячейка без показанных кадров так и остаётся пустой и валит приёмку.
    cells = {}
    steady = {}
    skipped = 0
    for row in frames:
        doc = row["документ"].strip()
        variant = row["вариант"].strip()
        phase = row["фаза"].strip()
        # В файле микросекунды; в сводке и вердиктах миллисекунды (пороги гейтов — в мс).
        cost = (number(row, "кодирование_мкс", args.frames)
                + number(row, "gpu_мкс", args.frames)) / 1000.0
        if cost < 0:
            fail("отрицательная стоимость кадра: %r" % row)
        if number(row, "показан", args.frames) < 1:
            skipped += 1
            continue
        key = (doc, variant, phase)
        cells.setdefault(key, []).append((number(row, "кадр", args.frames), cost))

    missing = []
    short = []
    for doc in DOCS:
        for variant in VARIANTS:
            for phase in PHASES:
                key = (doc, variant, phase)
                values = cells.get(key)
                if not values:
                    missing.append(key)
                elif len(values) < MIN_FRAMES:
                    short.append((key, len(values)))
    if missing:
        fail("пустых ячеек %d: %s" % (len(missing), ", ".join(
            "%s/%s/%s" % key for key in missing)))
    if short:
        fail("ячеек с N < %d: %d (%s)" % (MIN_FRAMES, len(short), ", ".join(
            "%s/%s/%s N=%d" % (key[0], key[1], key[2], n) for key, n in short)))

    # «Установившийся режим»: отсев первых STEADY_SKIP кадров каждой ячейки по её собственному
    # номеру кадра. Сквозной номер тут не годится: он начинается с нуля один раз за прогон.
    for key, values in cells.items():
        first = min(frame for frame, _ in values)
        steady[key] = [cost for frame, cost in values if frame >= first + STEADY_SKIP]

    sanity(frames, cells, args.frames)

    summary = []
    gate_failures = []
    print("R10: строк кадров %d, из них не показаны компоновщиком %d (в стоимость не входят)"
          % (len(frames), skipped))
    print("R10: стоимость кадра, мс (кодирование + gpu), все кадры фазы / установившийся режим")
    print("%-4s %-3s %-9s %5s %7s %7s %7s   %5s %7s %7s"
          % ("док", "вар", "фаза", "N", "p50", "p95", "p99", "Nу", "p50у", "p95у"))
    for doc in DOCS:
        for variant in VARIANTS:
            for phase in PHASES:
                key = (doc, variant, phase)
                values = [cost for _, cost in cells[key]]
                stable = steady[key]
                row = [doc, variant, phase, len(values),
                       percentile(values, 0.50), percentile(values, 0.95),
                       percentile(values, 0.99), len(stable),
                       percentile(stable, 0.50), percentile(stable, 0.95)]
                print("%-4s %-3s %-9s %5d %7s %7s %7s   %5d %7s %7s"
                      % (row[0], row[1], row[2], row[3], fmt(row[4]), fmt(row[5]),
                         fmt(row[6]), row[7], fmt(row[8]), fmt(row[9])))
                summary.append(["кадры", doc, variant, phase, len(values),
                                "%.3f" % row[4], "%.3f" % row[5], "%.3f" % row[6],
                                len(stable), "%.3f" % row[8], "%.3f" % row[9]])
            print()

    # --- W4/E5: 10k, pan/zoom, все кадры ----------------------------------------------------
    print("W4/E5: документ 10k, кадры фаз pan1to1 + zoomanim, все кадры (порог p95 %.2f мс, "
          "провал > %.1f мс)" % (W4_P95_PASS, W4_P95_FAIL))
    gate = {}
    for variant in VARIANTS:
        values = ([cost for _, cost in cells[("10k", variant, "pan1to1")]]
                  + [cost for _, cost in cells[("10k", variant, "zoomanim")]])
        p95 = percentile(values, 0.95)
        gate[variant] = p95
        verdict = "держит" if p95 <= W4_P95_PASS else (
            "провал" if p95 > W4_P95_FAIL else "между порогом и провалом")
        if p95 > W4_P95_FAIL:
            gate_failures.append("W4/E5, 10k %s: p95 %.2f мс > %.1f" % (variant, p95, W4_P95_FAIL))
        label = " (текущий код)" if variant == "A" else ""
        print("W4/E5: 10k %s%s p95=%.2f мс, p99=%.2f мс, N=%d — %s"
              % (variant, label, p95, percentile(values, 0.99), len(values), verdict))
        summary.append(["W4E5", "10k", variant, "pan+zoom", len(values),
                        "%.3f" % percentile(values, 0.50), "%.3f" % p95,
                        "%.3f" % percentile(values, 0.99), "", "", ""])

    # --- E8: открытие 1M --------------------------------------------------------------------
    opens = {}
    for row in docs:
        if row["документ"].strip() != "1m":
            continue
        value = number(row, "открытие_мс", args.docs)
        if value < 0:
            continue
        if value < OPEN_MIN_MS or value > OPEN_MAX_MS:
            fail("открытие 1M %.3f мс вне %.1f…%.0f мс в строке %r — не та единица или опечатка"
                 % (value, OPEN_MIN_MS, OPEN_MAX_MS, row))
        variant = row["вариант"].strip()
        opens[variant] = value
    absent = [variant for variant in VARIANTS if variant not in opens]
    if absent:
        fail("в %s нет строки 1M с временем открытия у вариантов: %s"
             % (args.docs, ", ".join(absent)))
    print("E8: открытие 1M (порог %.0f мс, провал > %.0f мс)" % (E8_OPEN_PASS, E8_OPEN_FAIL))
    for variant in sorted(opens):
        value = opens[variant]
        verdict = "держит" if value <= E8_OPEN_PASS else (
            "провал" if value > E8_OPEN_FAIL else "между порогом и провалом")
        if value > E8_OPEN_FAIL:
            gate_failures.append("E8, открытие 1M %s: %.1f мс > %.0f"
                                 % (variant, value, E8_OPEN_FAIL))
        print("E8: открытие 1M %s %.1f мс — %s" % (variant, value, verdict))
        summary.append(["E8-открытие", "1m", variant, "fit", "", "", "%.1f" % value, "", "", "", ""])

    # --- E8: рисование на 1M ----------------------------------------------------------------
    drawing = {}
    for row in strokes:
        path = row["путь"].strip()
        geometry = number(row, "геометрия_мкс", args.stroke)
        if geometry < GEOMETRY_MIN_US or geometry > GEOMETRY_MAX_US:
            fail("геометрия события %.3f мкс вне %.1f…%.0f мкс в строке %r — не та единица"
                 % (geometry, GEOMETRY_MIN_US, GEOMETRY_MAX_US, row))
        cost = (geometry
                + number(row, "кодирование_мкс", args.stroke)
                + number(row, "gpu_мкс", args.stroke)) / 1000.0
        if cost < 0:
            fail("отрицательная стоимость события рисования: %r" % row)
        drawing.setdefault(path, []).append(cost)
    for path in ("native", "wasm"):
        if path not in drawing:
            fail("в %s нет ячейки длинного штриха: %s" % (args.stroke, path))
        if len(drawing[path]) < MIN_FRAMES:
            fail("длинный штрих %s: событий %d < %d" % (path, len(drawing[path]), MIN_FRAMES))
    print("E8: рисование поверх 1M, мс = геометрия + кодирование + gpu (порог %.0f мс, "
          "провал > %.0f мс)" % (E8_DRAW_PASS, E8_DRAW_FAIL))
    for path in ("native", "wasm"):
        values = drawing[path]
        p95 = percentile(values, 0.95)
        verdict = "держит" if p95 <= E8_DRAW_PASS else (
            "провал" if p95 > E8_DRAW_FAIL else "между порогом и провалом")
        if p95 > E8_DRAW_FAIL:
            gate_failures.append("E8, рисование %s: p95 %.2f мс > %.0f"
                                 % (path, p95, E8_DRAW_FAIL))
        print("E8: рисование %s p95=%.2f мс, p99=%.2f мс, геометрия p95=%.2f мс, событий %d — %s"
              % (path, p95, percentile(values, 0.99),
                 geometry_p95(strokes, path, args.stroke) / 1000.0,
                 len(values), verdict))
        summary.append(["E8-рисование", "1m", path, "draw", len(values),
                        "%.3f" % percentile(values, 0.50), "%.3f" % p95,
                        "%.3f" % percentile(values, 0.99), "", "", ""])

    # --- Контроль дрейфа --------------------------------------------------------------------
    # Первый проход A/10k и повтор в конце: если нагрев дал > 15 %, числа «двух наборов» несравнимы.
    start = [cost for _, cost in cells[("10k", "A", "pan1to1")]]
    control_rows = [row for row in frames
                    if row["документ"].strip() == "10k-control"
                    and row["фаза"].strip() == "pan1to1"]
    if control_rows:
        control = [(number(row, "кодирование_мкс", args.frames)
                    + number(row, "gpu_мкс", args.frames)) / 1000.0 for row in control_rows]
        first = percentile(start, 0.95)
        last = percentile(control, 0.95)
        drift = (last - first) / first * 100.0 if first else float("nan")
        print("R10: контроль дрейфа — A/10k/pan1to1 p95 %.2f мс в начале, %.2f мс в конце "
              "(10k-control, N=%d), разница %.1f %% (порог 15 %%)"
              % (first, last, len(control), drift))
        summary.append(["дрейф", "10k", "A", "pan1to1", len(control),
                        "", "%.3f" % first, "%.3f" % last, "", "", "%.1f" % drift])
    else:
        fail("контроль дрейфа объявлен стоп-условием, а строк 10k-control/pan1to1 в %s нет"
             % args.frames)

    os.makedirs(os.path.dirname(args.csv) or ".", exist_ok=True)
    with open(args.csv, "w", encoding="utf-8", newline="") as handle:
        writer = csv.writer(handle)
        writer.writerow(["вид", "документ", "вариант", "фаза", "N", "p50_мс", "p95_мс",
                         "p99_мс", "N_установившийся", "p50у_мс", "p95у_мс"])
        writer.writerows(summary)
    print("R10: сводка записана в %s, строк %d" % (args.csv, len(summary)))
    if gate_failures:
        # Провал гейта — это тоже непройденная приёмка: иначе `make r10` зеленеет на провале
        # гейта, и от код возврата ничего не остаётся.
        fail("гейт провален: " + "; ".join(gate_failures))


def check_docs(rows, source):
    """Правдоподобие `r10-docs.csv`: до сих пор файл читался только для таблиц."""
    for row in rows:
        build = number(row, "построение_мс", source)
        if build <= BUILD_MIN_MS:
            fail("построение документа %.3f мс в строке %r: сборка не может быть мгновенной"
                 % (build, row))
        before = number(row, "footprint_до_кб", source)
        after = number(row, "footprint_после_кб", source)
        for value in (before, after):
            if value < FOOTPRINT_MIN_KB or value > FOOTPRINT_MAX_KB:
                fail("footprint %.1f КБ вне %.0f…%.0f КБ в строке %r — не та единица"
                     % (value, FOOTPRINT_MIN_KB, FOOTPRINT_MAX_KB, row))


def sanity(frames, cells, source):
    """Правдоподобие чисел — до всяких вердиктов.

    Смысл: единица измерения не должна проверяться глазами. Если колонку делят не на 1000,
    а на 1 000 000, все вердикты становятся «держит» и приёмка этого не замечает. Здесь
    проверяются три вещи, которые не могут быть верны одновременно с ошибкой единиц:
    времена положительны, медиана стоимости ячейки в разумных миллисекундах, частота кадров
    в файле — 60 Гц.
    """
    shown = [row for row in frames if number(row, "показан", source) >= 1]
    for row in shown:
        for key in ("кодирование_мкс", "gpu_мкс"):
            if number(row, key, source) <= 0:
                fail("%s <= 0 в строке %r: время кадра не может быть нулевым" % (key, row))
    for key, values in cells.items():
        median = percentile([cost for _, cost in values], 0.50)
        if median < COST_MIN_MS or median > COST_MAX_MS:
            fail("ячейка %s/%s/%s: медиана стоимости %.4f мс вне 0,05…2000 мс — единицы "
                 "не те" % (key[0], key[1], key[2], median))
    # Колонка обязательна: без неё проверка 60 Гц молча выключалась, и испорченный файл проходил
    # приёмку с кодом 0 (нашла проверка V2).
    if not shown or "интервал_мкс" not in shown[0]:
        fail("в %s нет колонки интервал_мкс — частота кадров не проверяется" % source)
    intervals = [number(row, "интервал_мкс", source) for row in shown
                 if number(row, "интервал_мкс", source) > 0]
    if not intervals:
        fail("в %s ни одного положительного интервала кадров: частота не проверяется" % source)
    if intervals:
        median = percentile(intervals, 0.50)
        low = FRAME_INTERVAL_US * (1 - FRAME_INTERVAL_TOLERANCE)
        high = FRAME_INTERVAL_US * (1 + FRAME_INTERVAL_TOLERANCE)
        if median < low or median > high:
            fail("медиана интервала кадров %.0f мкс вне %.0f…%.0f мкс: в файле не 60 Гц "
                 "или перепутаны единицы" % (median, low, high))
        print("R10: проверка правдоподобия — медиана интервала кадров %.0f мкс (60 Гц), "
              "медианы стоимостей ячеек в 0,05…2000 мс" % median)


def geometry_p95(rows, path, source):
    values = [number(row, "геометрия_мкс", source) for row in rows
              if row["путь"].strip() == path]
    return percentile(values, 0.95)


if __name__ == "__main__":
    main()
