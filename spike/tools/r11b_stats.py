#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""R11b: приёмка разложения R11 на две правки (`runs/R11b-single-fixes.md`).

Читает два CSV, снятых с устройства, и **падает**, если:
  • файла нет или он пуст;
  • нет любой из пяти ячеек (`a1`, `b1`, `b2`, `b`, `a2`);
  • в ячейке меньше 300 событий после прогрева (первые 100 выброшены из распределения);
  • в числах NaN/inf, отрицательная задержка или задержка вне 10…120 мс (не та единица);
  • `latency_ms` не равно `(t_presented_us − t0_us) / 1000` — метрика перестала быть той,
    что объявлена, и числа колонки ни о чём не говорят (нашла проверка V2);
  • строк журнала задержек в ячейке не столько, сколько событий в её кадрах — журнал срезан,
    и квантили посчитаны по выжившим (нашла проверка V2);
  • набор событий ячейки не ровно 1…1000 или число строк в кадре не равно `событий` этого кадра
    в журнале кадров — журнал заменён, а не срезан (нашла повторная проверка V2: подмена ста
    самых медленных строк проходила при равенстве общего числа);
  • `показано` в ячейке не равно числу коммитов — журнал кадров противоречит журналу задержек;
  • в A₁ или A₂ нет ни одного цикла с двумя коммитами — дефект не воспроизведён;
  • событие ячейки записано дважды;
  • строка ячейки в журнале кадров записана не той схемой (`a`, `b1`, `b2`, `a`);
  • A₁ и A₂ разошлись по p95 больше чем на 15 % (контроль дрейфа);
  • сумма событий ячейки в журнале кадров не 1000, или в кадре ноль событий — фантомный кадр
    увеличивает коммиты и `показано`, а строк задержки не приносит;
  • в ячейке есть кадры-дубли (0 событий и 0 новых вершин) — по R11 это делает числа
    недействительными;
  • доля пустых кадров в b1 больше 25 % доли A — правка «нет геометрии — нет кадра» не работает;
  • в b2 есть хоть один цикл с двумя коммитами — правка «один коммит на цикл» не работает;
  • доля пустых кадров в b2 меньше 50 % доли A — в b2 попал фильтр геометрии из b1, и разложение
    меряет не то, что объявлено;
  • в ячейке b (обе правки вместе, контроль сходимости) есть цикл с двумя коммитами или доля
    пустых кадров не меньше, чем у A — тогда схема собрана неверно и сверять с ней нечего.

Печатает p50/p95/p99 по ячейкам, Δ каждой правки против среднего A₁/A₂, пустые кадры и циклы
с двумя коммитами, кладёт сводку в `reports/r11b-summary.csv`.

`циклов>1` в b1 = 0 — не провал, а находка: печатается, разложение читается с оговоркой
(см. файл прогона).

usage: python3 -I tools/r11b_stats.py [--latency L] [--frames F] [--csv C]
"""

import argparse
import csv
import math
import os
import sys

# (ячейка, схема в журнале кадров, подпись)
CELLS = [("a1", "a", "A"), ("b1", "b1", "B1"), ("b2", "b2", "B2"),
         ("b", "b", "B"), ("a2", "a", "A")]
WARMUP_EVENTS = 100
MIN_EVENTS = 300
DIVERGENCE_LIMIT = 15.0  # %, расхождение A₁ и A₂ по p95

READ_FAIL = 120.0  # мс: стоп-порог R11, выше — обвал, а не хвост
LAT_MIN = 10.0     # мс: кадр не показывается быстрее интервала дисплея
CELL_EVENTS = 1000

# Доли пустых кадров относительно доли A — условия «правка исполнена».
B1_EMPTY_MAX = 0.25
B2_EMPTY_MIN = 0.50


def fail(message):
    print("R11b: ПРИЁМКА НЕ ПРОЙДЕНА — " + message, file=sys.stderr)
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
    """`Cell.name` = `источник_путь_состояние`; состояние — имя ячейки из файла прогона."""
    raw = raw.strip()
    for name, _, _ in CELLS:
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
    parser.add_argument("--latency", default="reports/r11b-latency.csv")
    parser.add_argument("--frames", default="reports/r11b-frames.csv")
    parser.add_argument("--csv", default="reports/r11b-summary.csv")
    args = parser.parse_args()

    latency_rows = read_csv(args.latency)
    frames_rows = read_csv(args.frames)

    # --- задержка по ячейкам -------------------------------------------------------------
    latencies = {}
    lat_total = {}
    lat_seen = set()
    lat_frames = {}
    lat_events = {}
    for row in latency_rows:
        name = cell_name(row.get("cell", ""))
        if name is None:
            continue
        event = number(row, "event", args.latency)
        value = number(row, "latency_ms", args.latency)
        if value < LAT_MIN or value > READ_FAIL:
            fail("задержка %.3f мс вне %.1f…%.0f мс в строке %r — не та единица или опечатка"
                 % (value, LAT_MIN, READ_FAIL, row))
        # Метрика объявлена как t_presented − t0. Если колонка с ней не сходится, все квантили
        # выше считают неизвестно что (нашла проверка V2: сдвиг t0 на 10 мс проходил).
        t0 = number(row, "t0_us", args.latency)
        presented = number(row, "t_presented_us", args.latency)
        computed = (presented - t0) / 1000.0
        if abs(value - computed) > 0.01:
            fail("строка события %d ячейки %s: задержка %.3f мс не равна "
                 "(t_presented_us − t0_us) / 1000 = %.3f мс — метрика не та, что объявлена"
                 % (int(event), name, value, computed))
        key = (name, int(event))
        if key in lat_seen:
            fail("событие %d ячейки %s записано дважды в %s" % (int(event), name, args.latency))
        lat_seen.add(key)
        lat_total[name] = lat_total.get(name, 0) + 1
        frame_index = int(number(row, "frame", args.latency))
        lat_frames.setdefault(name, {}).setdefault(frame_index, 0)
        lat_frames[name][frame_index] += 1
        lat_events.setdefault(name, []).append(int(event))
        if event <= WARMUP_EVENTS:
            continue
        latencies.setdefault(name, []).append(value)

    for name, scheme, _ in CELLS:
        if name not in latencies:
            fail("нет ячейки %s (схема %s) в %s" % (name, scheme, args.latency))
        if len(latencies[name]) < MIN_EVENTS:
            fail("в ячейке %s только %d событий после прогрева (нужно ≥ %d)"
                 % (name, len(latencies[name]), MIN_EVENTS))

    # --- кадры по ячейкам ----------------------------------------------------------------
    frames = {}
    frames_seen = {}
    expected = dict((name, scheme) for name, scheme, _ in CELLS)
    for row in frames_rows:
        name = cell_name(row.get("ячейка", ""))
        if name is None:
            continue
        scheme = row.get("схема", "").strip()
        if "причина" not in row:
            fail("%s: нет колонки `причина`" % args.frames)
        frame_no = number(row, "кадр", args.frames)
        new_verts = number(row, "новых_вершин", args.frames)
        ordinal = number(row, "коммит_в_цикле", args.frames)
        consumed = number(row, "событий", args.frames)
        shown = number(row, "показан", args.frames)
        # Кадр без событий — фантом: он увеличивает число коммитов и `показано`, не принося
        # ни одной строки задержки, и пофреймовая сверка его не видит (0 строк = 0 событий).
        # В живых журналах R11 и R11b таких кадров нет ни одного (нашла повторная проверка V2).
        if int(consumed) < 1:
            fail("кадр %d ячейки %s записан с событий = %d: кадр без событий увеличивает "
                 "число коммитов, не имея ни одной строки задержки"
                 % (int(frame_no), name, int(consumed)))
        seen = frames_seen.setdefault(name, set())
        if frame_no in seen:
            fail("кадр %d ячейки %s записан дважды в %s" % (int(frame_no), name, args.frames))
        seen.add(frame_no)
        # Схема — по каждой строке: подмена одной строки та же ошибка сборки, что и подмена ячейки.
        if scheme.lower() != expected[name].lower():
            fail("кадр %d ячейки %s записан схемой %r, ожидалась %r"
                 % (int(frame_no), name, scheme, expected[name]))
        reason = row.get("причина", "").strip()
        stats = frames.setdefault(name, {"commits": 0, "empty": 0, "multi": 0, "shown": 0,
                                         "reasons": {}, "repeat_empty": 0, "events": 0,
                                         "events_by_frame": {}})
        stats["commits"] += 1
        stats["reasons"][reason] = stats["reasons"].get(reason, 0) + 1
        stats["events"] += int(consumed)
        stats["events_by_frame"][int(frame_no)] = int(consumed)
        if new_verts == 0:
            stats["empty"] += 1
            if consumed == 0:
                stats["repeat_empty"] += 1
        if ordinal >= 2:
            stats["multi"] += 1
        if shown > 0:
            stats["shown"] += 1

    for name, scheme, _ in CELLS:
        if name not in frames:
            fail("нет кадров ячейки %s (схема %s) в %s" % (name, scheme, args.frames))
        if frames[name]["events"] != CELL_EVENTS:
            fail("в ячейке %s ушло в кадры %d событий, ожидалось %d: часть событий не доехала, "
                 "сравнение не парное" % (name, frames[name]["events"], CELL_EVENTS))
        # Полнота журнала задержек: срез самых медленных строк менял p99 при N ≥ 300, и приёмка
        # этого не видела (нашла проверка V2). Сверка с кадрами дешёвая и не зависит от порогов.
        if lat_total.get(name, 0) != frames[name]["events"]:
            fail("в ячейке %s строк журнала задержек %d, а событий в кадрах %d: журнал срезан или "
                 "дописан, квантили посчитаны не по всем событиям"
                 % (name, lat_total.get(name, 0), frames[name]["events"]))
        # Равенства общего числа мало: подмена ста медленных строк сотней новых проходит его.
        # Набор событий и построчная сверка с кадрами закрывают замену, сдвиг номера кадра
        # и фантомные кадры (нашла повторная проверка V2).
        events = sorted(lat_events.get(name, []))
        if events != list(range(1, CELL_EVENTS + 1)):
            fail("в ячейке %s набор событий журнала задержек не 1…%d (строк %d, первые %s): "
                 "журнал заменён, а не просто срезан"
                 % (name, CELL_EVENTS, len(events), events[:5]))
        for frame_no, count in sorted(frames[name]["events_by_frame"].items()):
            in_lat = lat_frames.get(name, {}).get(frame_no - 1, 0)
            if in_lat != count:
                fail("кадр %d ячейки %s: в журнале кадров событий %d, в журнале задержек "
                     "%d строк с frame %d — строки не принадлежат своим кадрам"
                     % (frame_no, name, count, in_lat, frame_no - 1))
        unknown = set(lat_frames.get(name, {})) - {frame_no - 1
                                                   for frame_no in frames[name]["events_by_frame"]}
        if unknown:
            fail("в ячейке %s есть строки задержки с frame %s, которых нет в журнале кадров: "
                 "журналы разошлись" % (name, sorted(unknown)[:5]))
        # Показанный кадр — условие того, что у его событий есть строка задержки.
        if frames[name]["shown"] != frames[name]["commits"]:
            fail("в ячейке %s показано %d кадров из %d: журнал кадров говорит о потере, "
                 "а журнал задержек — о полном наборе событий"
                 % (name, frames[name]["shown"], frames[name]["commits"]))
        if frames[name]["repeat_empty"]:
            fail("в ячейке %s %d кадров не несли ни события, ни новых вершин: это дубли, "
                 "числа ячейки недействительны (ловушка R11)"
                 % (name, frames[name]["repeat_empty"]))

    # --- вердикты ------------------------------------------------------------------------
    summary = []
    print("R11b: задержка события (t_presented − t0), мс, после прогрева %d событий"
          % WARMUP_EVENTS)
    print("ячейка схема  N      p50      p95      p99   коммитов  пустых  циклов>1  показано")
    for name, scheme, _ in CELLS:
        values = sorted(latencies[name])
        p50, p95, p99 = percentile(values, 0.50), percentile(values, 0.95), percentile(values, 0.99)
        if p95 > READ_FAIL:
            print("R11b: ВНИМАНИЕ — p95 ячейки %s %.1f мс выше стоп-порога %.0f мс: это обвал, "
                  "а не хвост" % (name, p95, READ_FAIL), file=sys.stderr)
        fs = frames[name]
        print("%-6s %-5s %4d %8.2f %8.2f %8.2f %9d %7d %9d %9d"
              % (name, scheme, len(values), p50, p95, p99, fs["commits"], fs["empty"],
                 fs["multi"], fs["shown"]))
        reasons = ", ".join("%s %d" % (key or "—", count)
                            for key, count in sorted(fs["reasons"].items()))
        print("       причины кадров: %s" % reasons)
        summary.append([name, scheme, str(len(values)), "%.3f" % p50, "%.3f" % p95,
                        "%.3f" % p99, str(fs["commits"]), str(fs["empty"]),
                        str(fs["multi"]), str(fs["shown"])])

    def mean(a, b):
        return (a + b) / 2.0

    def p(key, q):
        return percentile(sorted(latencies[key]), q)

    a_p50 = mean(p("a1", 0.50), p("a2", 0.50))
    a_p95 = mean(p("a1", 0.95), p("a2", 0.95))
    a_p99 = mean(p("a1", 0.99), p("a2", 0.99))
    b1_p50, b1_p95, b1_p99 = p("b1", 0.50), p("b1", 0.95), p("b1", 0.99)
    b2_p50, b2_p95, b2_p99 = p("b2", 0.50), p("b2", 0.95), p("b2", 0.99)
    b_p50, b_p95, b_p99 = p("b", 0.50), p("b", 0.95), p("b", 0.99)
    print()
    print("R11b: A₁ p95 %.2f мс, A₂ p95 %.2f мс — контроль дрейфа"
          % (p("a1", 0.95), p("a2", 0.95)))
    spread = abs(p("a1", 0.95) - p("a2", 0.95))
    spread_pct = spread / max(p("a1", 0.95), 1e-9) * 100
    if spread_pct > DIVERGENCE_LIMIT:
        fail("A₁ и A₂ разошлись на %.1f %% (> %.0f %%): контроль дрейфа — условие приёмки, "
             "усреднять такие ячейки нельзя" % (spread_pct, DIVERGENCE_LIMIT))
    print("R11b: A₁ и A₂ разошлись на %.1f %% (предел %.0f %%) — контроль пройден"
          % (spread_pct, DIVERGENCE_LIMIT))
    print("R11b: b1 снимает по p95 %.2f мс (b1 %.2f против A %.2f), по p99 %.2f мс (b1 %.2f)"
          % (a_p95 - b1_p95, b1_p95, a_p95, a_p99 - b1_p99, b1_p99))
    print("R11b: b2 снимает по p95 %.2f мс (b2 %.2f против A %.2f), по p99 %.2f мс (b2 %.2f)"
          % (a_p95 - b2_p95, b2_p95, a_p95, a_p99 - b2_p99, b2_p99))
    print("R11b: b (обе правки) снимает по p95 %.2f мс (b %.2f против A %.2f), по p99 %.2f мс "
          "(b %.2f)" % (a_p95 - b_p95, b_p95, a_p95, a_p99 - b_p99, b_p99))
    print("R11b: сумма правок по p95 %.2f мс, по p99 %.2f мс; b минус b1: по p95 %.2f мс, "
          "по p99 %.2f мс (пересечение правок)"
          % ((a_p95 - b1_p95) + (a_p95 - b2_p95), (a_p99 - b1_p99) + (a_p99 - b2_p99),
             b1_p95 - b_p95, b1_p99 - b_p99))

    # --- условия приёмки по правкам ------------------------------------------------------
    a_empty = frames["a1"]["empty"] + frames["a2"]["empty"]
    a_commits = frames["a1"]["commits"] + frames["a2"]["commits"]
    if a_commits == 0:
        fail("в ячейках A нет ни одного кадра — доля пустых кадров не считается")
    share_a = a_empty / a_commits
    share_b1 = frames["b1"]["empty"] / frames["b1"]["commits"]
    share_b2 = frames["b2"]["empty"] / frames["b2"]["commits"]
    share_b = frames["b"]["empty"] / frames["b"]["commits"]
    print("R11b: доля пустых кадров: A %.1f %%, b1 %.1f %%, b2 %.1f %%, b %.1f %%"
          % (share_a * 100, share_b1 * 100, share_b2 * 100, share_b * 100))
    print("R11b: циклы с ≥ 2 коммитами: b1 %d (находка о вводе), b2 %d (обязано быть 0), b %d"
          % (frames["b1"]["multi"], frames["b2"]["multi"], frames["b"]["multi"]))
    if share_a <= 0:
        fail("в A нет пустых кадров: ввод не воспроизводит дефект P1, разложение мерить не на чем")
    for name in ("a1", "a2"):
        if frames[name]["multi"] == 0:
            fail("в ячейке %s нет ни одного цикла с двумя коммитами: второй дефект не "
                 "воспроизведён, разложение мерять не на чем" % name)
    if share_b1 > B1_EMPTY_MAX * share_a:
        fail("в b1 пустых кадров %.1f %% при %.1f %% в A (предел %.0f %% от доли A): правка "
             "«нет геометрии — нет кадра» не работает"
             % (share_b1 * 100, share_a * 100, B1_EMPTY_MAX * 100))
    if frames["b2"]["multi"] != 0:
        fail("в b2 %d циклов UI с двумя и более коммитами: правка «один коммит на цикл» "
             "не работает" % frames["b2"]["multi"])
    if share_b2 < B2_EMPTY_MIN * share_a:
        fail("в b2 пустых кадров %.1f %% при %.1f %% в A (нижний предел %.0f %% от доли A): "
             "в b2 попал фильтр геометрии из b1 — разложение меряет не то, что объявлено"
             % (share_b2 * 100, share_a * 100, B2_EMPTY_MIN * 100))
    # Контроль сходимости: ячейка b — те же две правки вместе, что в R11.
    if frames["b"]["multi"] != 0:
        fail("в b %d циклов UI с двумя и более коммитами: схема B собрана неверно, сверять "
             "разложение не с чем" % frames["b"]["multi"])
    if share_b >= share_a:
        fail("в b пустых кадров %.1f %% при %.1f %% в A: правило «нет геометрии — нет кадра» "
             "в схеме B не работает" % (share_b * 100, share_a * 100))
    print("R11b: обе правки исполнены по отдельности и вместе — разложение действительно")

    summary.append(["delta_b1", "b1-A", "", "%.3f" % (b1_p50 - a_p50),
                    "%.3f" % (b1_p95 - a_p95), "%.3f" % (b1_p99 - a_p99), "",
                    str(frames["b1"]["empty"]), str(frames["b1"]["multi"]), ""])
    summary.append(["delta_b2", "b2-A", "", "%.3f" % (b2_p50 - a_p50),
                    "%.3f" % (b2_p95 - a_p95), "%.3f" % (b2_p99 - a_p99), "",
                    str(frames["b2"]["empty"]), str(frames["b2"]["multi"]), ""])
    summary.append(["delta_b", "b-A", "", "%.3f" % (b_p50 - a_p50),
                    "%.3f" % (b_p95 - a_p95), "%.3f" % (b_p99 - a_p99), "",
                    str(frames["b"]["empty"]), str(frames["b"]["multi"]), ""])
    with open(args.csv, "w", encoding="utf-8", newline="") as handle:
        writer = csv.writer(handle)
        writer.writerow(["ячейка", "схема", "N", "p50_мс", "p95_мс", "p99_мс",
                         "коммитов", "пустых_кадров", "циклов_с_двумя_коммитами", "показано"])
        writer.writerows(summary)
    print("R11b: сводка записана в %s, строк %d" % (args.csv, len(summary) + 1))
    print("R11b: порог W1-A этим прогоном не проверяется (D3); ввод реплейный, t0 — "
          "запланированный момент выдачи (R2: квантование доставки 16,4 мс)")


if __name__ == "__main__":
    main()
