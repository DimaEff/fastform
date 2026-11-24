#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""R11: приёмка прогона планировщика кадров (`runs/R11-scheduler.md`).

Читает два CSV, снятых с устройства, и **падает**, если:
  • файла нет или он пуст;
  • нет любой из трёх ячеек (`a1` схема A, `b` схема B, `a2` схема A — контроль);
  • в ячейке меньше 300 событий после прогрева (первые 100 событий выброшены в распределении,
    но не в проверках);
  • в числах NaN/inf, отрицательная задержка или задержка вне 10…120 мс (не та единица);
  • событие ячейки записано дважды;
  • A₁ и A₂ разошлись по p95 больше чем на 15 % (контроль дрейфа — условие приёмки);
  • сумма событий ячейки в журнале кадров не равна 1000 (часть событий не доехала);
  • в схеме B нашёлся цикл UI с двумя коммитами (значит, схема собрана неверно), или хоть одна
    строка ячейки записана чужой схемой;
  • пустых кадров без новой геометрии в схеме B не меньше, чем в A (пустой кадр — её предмет).

Печатает p50/p95/p99 задержки по ячейкам, Δ(B − среднее A₁/A₂), число пустых кадров и циклов
с двумя коммитами, кладёт сводку в `reports/r11-summary.csv`.

Задержка = `latency_ms` (t_presented − t0, t0 — запланированный момент выдачи события).
Абсолютное число оптимистично относительно живой руки на квантование доставки (R2: 16,4 мс);
предмет прогона — разница схем на одном и том же вводе, а не абсолютная задержка.

usage: python3 -I tools/r11_stats.py [--latency L] [--frames F] [--csv C]
"""

import argparse
import csv
import math
import os
import sys

CELLS = [("a1", "A"), ("b", "B"), ("a2", "A")]
WARMUP_EVENTS = 100
MIN_EVENTS = 300
DIVERGENCE_LIMIT = 15.0  # %, расхождение A₁ и A₂ по p95

READ_FAIL = 120.0  # мс: стоп-условие файла прогона — это обвал, а не хвост
# Правдоподобие задержки: кадр не показывается быстрее интервала дисплея (16,7 мс), а обвал
# выше стоп-порога — не задержка. Так ловится перепутанная единица: /1000 даёт 0,03–0,1 мс.
LAT_MIN = 10.0
CELL_EVENTS = 1000  # событий на ячейку объявлено в файле прогона


def fail(message):
    print("R11: ПРИЁМКА НЕ ПРОЙДЕНА — " + message, file=sys.stderr)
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
        fail("%s: %r не конечно в строке %r" % (path, key, row))
    return value


def cell_name(raw):
    """Имя ячейки `Cell.name` = `источник_путь_состояние`; путь в колонке называется `static`
    (`GeometryPath.native.rawValue`). Разбираем по состоянию, а не по префиксу: так скрипт
    не зависит от того, как называется путь."""
    raw = raw.strip()
    for name, _ in CELLS:
        if raw.startswith("replay_") and raw.endswith("_" + name):
            return name
    return None


def percentile(sorted_values, p):
    if not sorted_values:
        return float("nan")
    index = int(math.ceil(len(sorted_values) * p)) - 1
    return sorted_values[max(0, min(index, len(sorted_values) - 1))]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--latency", default="reports/r11-latency.csv")
    parser.add_argument("--frames", default="reports/r11-frames.csv")
    parser.add_argument("--csv", default="reports/r11-summary.csv")
    args = parser.parse_args()

    latency_rows = read_csv(args.latency)
    frames_rows = read_csv(args.frames)

    # --- задержка по ячейкам -------------------------------------------------------------
    latencies = {}
    lat_seen = set()
    for row in latency_rows:
        name = cell_name(row.get("cell", ""))
        if name is None:
            continue
        event = number(row, "event", args.latency)
        # Число проверяется до отсева прогрева: NaN или минус в прогревочной строке — это
        # порча файла, а не повод её молча выбросить (нашла самопроверка: она портит первую
        # строку ячейки, и такая порча проходила с кодом 0).
        value = number(row, "latency_ms", args.latency)
        if value < LAT_MIN or value > READ_FAIL:
            fail("задержка %.3f мс вне %.1f…%.0f мс в строке %r — не та единица или опечатка"
                 % (value, LAT_MIN, READ_FAIL, row))
        key = (name, int(event))
        if key in lat_seen:
            fail("событие %d ячейки %s записано дважды в %s" % (int(event), name, args.latency))
        lat_seen.add(key)
        if event <= WARMUP_EVENTS:
            continue
        latencies.setdefault(name, []).append(value)

    for name, scheme in CELLS:
        if name not in latencies:
            fail("нет ячейки %s (схема %s) в %s" % (name, scheme, args.latency))
        if len(latencies[name]) < MIN_EVENTS:
            fail("в ячейке %s только %d событий после прогрева (нужно ≥ %d)"
                 % (name, len(latencies[name]), MIN_EVENTS))

    # --- кадры по ячейкам ----------------------------------------------------------------
    frames = {}
    frames_seen = {}
    for row in frames_rows:
        name = cell_name(row.get("ячейка", ""))
        if name is None:
            continue
        scheme = row.get("схема", "").strip()
        new_verts = number(row, "новых_вершин", args.frames)
        ordinal = number(row, "коммит_в_цикле", args.frames)
        shown = number(row, "показан", args.frames)
        if "причина" not in row:
            fail("%s: нет колонки `причина` — без неё не отличить кадр по вводу от дубля "
                 "после показа" % args.frames)
        frame_no = number(row, "кадр", args.frames)
        seen = frames_seen.setdefault(name, set())
        if frame_no in seen:
            fail("кадр %d ячейки %s записан дважды в %s" % (int(frame_no), name, args.frames))
        seen.add(frame_no)
        reason = row.get("причина", "").strip()
        stats = frames.setdefault(name, {"scheme": scheme, "commits": 0, "empty": 0,
                                         "multi": 0, "shown": 0, "reasons": {},
                                         "repeat_empty": 0, "events": 0})
        # Схема проверяется по каждой строке, а не по первой: подмена одной строки —
        # та же ошибка сборки, что и подмена ячейки целиком.
        expected_scheme = dict(CELLS)[name]
        if scheme.lower() != expected_scheme.lower():
            fail("кадр %d ячейки %s записан схемой %r, ожидалась %r"
                 % (int(frame_no), name, scheme, expected_scheme))
        stats["commits"] += 1
        stats["reasons"][reason] = stats["reasons"].get(reason, 0) + 1
        consumed = number(row, "событий", args.frames)
        stats["events"] += int(consumed)
        if new_verts == 0:
            stats["empty"] += 1
            # Кадр, не забравший ни одного события и не давший новых вершин, — дубль: ни ввод,
            # ни геометрия не изменились с прошлого коммита, показывать нечего. Причина не важна:
            # в этом прогоне нет анимаций, поэтому «тик» или «запрос» такого кадра ничего не
            # оправдывает (проверка V2 показала, что условие «только показ» обходится подменой
            # причины). Кадр, забравший событие (в том числе подъём пера), сюда не попадает.
            if consumed == 0:
                stats["repeat_empty"] += 1
        # Цикл с двумя коммитами: второй (и следующий) коммит в том же цикле UI.
        if ordinal >= 2:
            stats["multi"] += 1
        if shown > 0:
            stats["shown"] += 1

    for name, scheme in CELLS:
        if name not in frames:
            fail("нет кадров ячейки %s (схема %s) в %s" % (name, scheme, args.frames))
        # В CSV схема пишется сырым значением `R11Scheme.rawValue` («a», «b»), в таблице
        # отчёта — заглавной буквой: сравниваем без учёта регистра.
        if frames[name]["events"] != CELL_EVENTS:
            fail("в ячейке %s ушло в кадры %d событий, ожидалось %d: часть событий не доехала "
                 "до журнала, и сравнение схем не парное"
                 % (name, frames[name]["events"], CELL_EVENTS))

    # --- вердикты ------------------------------------------------------------------------
    summary = []
    print("R11: задержка события (t_presented − t0), мс, после прогрева %d событий"
          % WARMUP_EVENTS)
    print("ячейка схема    N      p50      p95      p99     коммитов  пустых  циклов>1  показано")
    for name, scheme in CELLS:
        values = sorted(latencies[name])
        p50 = percentile(values, 0.50)
        p95 = percentile(values, 0.95)
        p99 = percentile(values, 0.99)
        if p95 > READ_FAIL:
            print("R11: ВНИМАНИЕ — p95 ячейки %s %.1f мс выше стоп-порога %.0f мс: это обвал, "
                  "а не хвост" % (name, p95, READ_FAIL), file=sys.stderr)
        frame_stats = frames[name]
        print("%-6s %-6s %5d %8.2f %8.2f %8.2f %9d %7d %9d %9d"
              % (name, scheme, len(values), p50, p95, p99, frame_stats["commits"],
                 frame_stats["empty"], frame_stats["multi"], frame_stats["shown"]))
        reasons = ", ".join("%s %d" % (key or "—", count)
                            for key, count in sorted(frame_stats["reasons"].items()))
        print("       причины кадров: %s; пустых повторов без события и вершин %d"
              % (reasons, frame_stats["repeat_empty"]))
        summary.append([name, scheme, len(values) and "%d" % len(values),
                        "%.3f" % p50, "%.3f" % p95, "%.3f" % p99,
                        str(frame_stats["commits"]), str(frame_stats["empty"]),
                        str(frame_stats["multi"]), str(frame_stats["shown"])])

    def mean(a, b):
        return (a + b) / 2.0

    a_p95 = mean(percentile(sorted(latencies["a1"]), 0.95), percentile(sorted(latencies["a2"]), 0.95))
    a_p99 = mean(percentile(sorted(latencies["a1"]), 0.99), percentile(sorted(latencies["a2"]), 0.99))
    b_p95 = percentile(sorted(latencies["b"]), 0.95)
    b_p99 = percentile(sorted(latencies["b"]), 0.99)
    print()
    print("R11: A₁ p95 %.2f мс, A₂ p95 %.2f мс — контроль дрейфа"
          % (percentile(sorted(latencies["a1"]), 0.95), percentile(sorted(latencies["a2"]), 0.95)))
    spread = abs(percentile(sorted(latencies["a1"]), 0.95)
                 - percentile(sorted(latencies["a2"]), 0.95))
    base = max(percentile(sorted(latencies["a1"]), 0.95), 1e-9)
    spread_pct = spread / base * 100
    if spread_pct > DIVERGENCE_LIMIT:
        fail("A₁ и A₂ разошлись на %.1f %% (> %.0f %%): контроль дрейфа — условие приёмки, "
             "и усреднять такие ячейки нельзя" % (spread_pct, DIVERGENCE_LIMIT))
    else:
        print("R11: A₁ и A₂ разошлись на %.1f %% (предел %.0f %%) — контроль пройден"
              % (spread_pct, DIVERGENCE_LIMIT))
    print("R11: схема B снимает по p95 %.2f мс (B %.2f против A %.2f), по p99 %.2f мс "
          "(B %.2f против A %.2f)"
          % (a_p95 - b_p95, b_p95, a_p95, a_p99 - b_p99, b_p99, a_p99))
    print("R11: порог W1-A этим прогоном не проверяется: ввод реплейный, t0 — запланированный "
          "момент выдачи (оптимистично на квантование доставки, R2: 16,4 мс)")

    # --- условия приёмки по кадрам -------------------------------------------------------
    b_multi = frames["b"]["multi"]
    if b_multi != 0:
        fail("в схеме B %d циклов UI с двумя и более коммитами: схема собрана неверно" % b_multi)
    b_empty = frames["b"]["empty"]
    a_empty = frames["a1"]["empty"] + frames["a2"]["empty"]
    a_commits = frames["a1"]["commits"] + frames["a2"]["commits"]
    b_commits = frames["b"]["commits"]
    if b_commits and a_commits:
        a_share = a_empty / a_commits
        b_share = b_empty / b_commits
    else:
        a_share = b_share = 0.0
    print("R11: кадров без новой геометрии: A %d из %d (%.1f %%), B %d из %d (%.1f %%)"
          % (a_empty, a_commits, a_share * 100, b_empty, b_commits, b_share * 100))
    if b_share >= a_share:
        fail("схема B выпускает пустых кадров не меньше, чем A (%.1f %% против %.1f %%) — "
             "правило «нет геометрии — нет кадра» не работает" % (b_share * 100, a_share * 100))
    print("R11: пустых кадров в B %.1f %% против %.1f %% в A, циклов с двумя коммитами в B — %d"
          % (b_share * 100, a_share * 100, b_multi))
    for name, scheme in CELLS:
        repeats = frames[name]["repeat_empty"]
        if repeats:
            fail("в ячейке %s (%s) %d кадров не несли ни события, ни новых вершин: долг кадра "
                 "не снимается после удачного коммита — это дубли, и число Δ по такой ячейке "
                 "недействительно" % (name, scheme, repeats))

    summary.append(["delta", "B-A", "", "", "%.3f" % (b_p95 - a_p95), "%.3f" % (b_p99 - a_p99),
                    "", "", "", ""])
    with open(args.csv, "w", encoding="utf-8", newline="") as handle:
        writer = csv.writer(handle)
        writer.writerow(["ячейка", "схема", "N", "p50_мс", "p95_мс", "p99_мс",
                         "коммитов", "пустых_кадров", "циклов_с_двумя_коммитами", "показано"])
        writer.writerows(summary)
    print("R11: сводка записана в %s, строк %d" % (args.csv, len(summary) + 1))


if __name__ == "__main__":
    main()
