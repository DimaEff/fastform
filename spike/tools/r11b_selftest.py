#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""R11b: самопроверка приёмки — приёмка обязана падать на испорченном входе.

Данных R11b до прогона нет, поэтому фикстура строится здесь же: четыре ячейки по 1 000 событий
и журнал кадров с заданными долями пустых кадров и циклов с двумя коммитами. Фикстура обязана
проходить; затем по одному разу портится и приёмка обязана падать с кодом 1 и сообщением
«ПРИЁМКА НЕ ПРОЙДЕНА».

Порчи: NaN, отрицательная задержка, N < 300, нет ячейки, второй коммит в b2, пустые кадры в b1
не сняты, в b2 пустые кадры тоже сняты (чужой фильтр), схема подменена, кадров нет, повтор номера
кадра, дубль без события и вершин, нет колонки `причина`, единицы /1000, событие дважды, дрейф A₂,
событие не доехало до кадров, в A нет пустых кадров (дефект не воспроизведён), фантомный кадр
без событий.

    python3 -I tools/r11b_selftest.py
"""

import csv
import io
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
STATS = ROOT / "tools" / "r11b_stats.py"

LATENCY_HEADER = ["cell", "path", "source", "state", "event", "stroke", "samples", "latency_ms",
                  "t0_us", "t_proc_us", "t_frame_us", "t_drawable_us", "t_submit_us",
                  "t_presented_us", "cpu_ms", "gpu_ms", "frame"]
FRAMES_HEADER = ["ячейка", "схема", "кадр", "вершин", "новых_вершин", "событий",
                 "коммит_в_цикле", "причина", "показан"]

# (ячейка, схема, пустых кадров из 900, циклов с двумя коммитами, сдвиг задержки вниз)
CELLS = [("a1", "a", 135, 26, 0.0), ("b1", "b1", 10, 20, 4.0),
         ("b2", "b2", 135, 0, 1.0), ("b", "b", 1, 0, 4.5), ("a2", "a", 135, 26, 0.0)]
FRAMES_PER_CELL = 900
EVENTS_PER_CELL = 1000


def latency_value(index, shift):
    """Равномерно 30…50 мс минус сдвиг: хвост виден, значения в объявленном диапазоне."""
    return 30.0 + ((index * 37) % 100) / 100.0 * 20.0 - shift


def build():
    latency = [list(LATENCY_HEADER)]
    frames = [list(FRAMES_HEADER)]
    for cell, scheme, empty, multi, shift in CELLS:
        name = "replay_static_" + cell
        for event in range(1, EVENTS_PER_CELL + 1):
            # Времена и задержка согласованы: приёмка проверяет, что latency_ms = t_presented − t0.
            value = latency_value(event, shift)
            t0 = 1_000_000 + event * 16_700
            presented = t0 + int(round(value * 1000))
            # `frame` — frameIndex с нуля, `кадр` — с единицы: событие e ≤ 800 лежит в кадре e,
            # дальше по два события на кадр (кадры 801–900). Так же сверяет приёмка.
            if event <= FRAMES_PER_CELL - 100:
                frame_index = event - 1
            else:
                frame_index = FRAMES_PER_CELL - 100 + (event - (FRAMES_PER_CELL - 100 + 1)) // 2
            latency.append([name, "static", "replay", cell, str(event), str(event // 8 + 1), "4",
                            "%.3f" % value, str(t0), "0", "0", "0", "0", str(presented),
                            "1.000", "0.100", str(frame_index)])
        # 800 кадров по одному событию и 100 по два — ровно 1 000 на ячейку.
        for frame in range(1, FRAMES_PER_CELL + 1):
            events = "2" if frame > FRAMES_PER_CELL - 100 else "1"
            new_verts = "0" if frame <= empty else "3"
            ordinal = "2" if frame > FRAMES_PER_CELL - multi else "1"
            reason = "геометрия" if scheme == "b1" else "событие"
            frames.append([name, scheme, str(frame), new_verts, new_verts, events, ordinal,
                           reason, "1"])
    return latency, frames


def dump(rows):
    buffer = io.StringIO()
    csv.writer(buffer, lineterminator="\n").writerows(rows)
    return buffer.getvalue()


def column(rows, name):
    return rows[0].index(name)


def with_cell(rows, cell, change):
    result = [list(row) for row in rows]
    for row in result[1:]:
        if row[0].endswith("_" + cell):
            change(row)
            return result
    raise SystemExit("порча не нашла ячейку " + cell)


def drop_cell(rows, cell):
    return [row for row in rows if row[0] == rows[0][0] or not row[0].endswith("_" + cell)]


def make_corruptions(latency, frames):
    lat_event = column(latency, "event")
    lat_value = column(latency, "latency_ms")
    fr_new = column(frames, "новых_вершин")
    fr_events = column(frames, "событий")
    fr_ordinal = column(frames, "коммит_в_цикле")
    fr_scheme = column(frames, "схема")
    fr_reason = column(frames, "причина")

    def nan(l, f):
        return with_cell(l, "a1", lambda row: row.__setitem__(lat_value, "nan")), f

    def negative(l, f):
        return with_cell(l, "a2", lambda row: row.__setitem__(lat_value, "-1.0")), f

    def few_events(l, f):
        return [l[0]] + [row for row in l[1:] if int(row[lat_event]) <= 300], f

    def no_b2(l, f):
        return drop_cell(l, "b2"), drop_cell(f, "b2")

    def no_a2(l, f):
        return drop_cell(l, "a2"), drop_cell(f, "a2")

    def b2_second_commit(l, f):
        return l, with_cell(f, "b2", lambda row: row.__setitem__(fr_ordinal, "2"))

    def b1_not_fixed(l, f):
        # Доля считается по всей ячейке, поэтому портится вся: одна строка предел 25 % не пробивает.
        result = [list(row) for row in f]
        for row in result[1:]:
            if row[0].endswith("_b1"):
                row[fr_new] = "0"
        return l, result

    def b2_stole_filter(l, f):
        result = [list(row) for row in f]
        for row in result[1:]:
            if row[0].endswith("_b2"):
                row[fr_new] = "3"
        return l, result

    def b_second_commit(l, f):
        return l, with_cell(f, "b", lambda row: row.__setitem__(fr_ordinal, "2"))

    def b_no_filter(l, f):
        result = [list(row) for row in f]
        for row in result[1:]:
            if row[0].endswith("_b"):
                row[fr_new] = "0"
        return l, result

    def no_b(l, f):
        return drop_cell(l, "b"), drop_cell(f, "b")

    def b1_wrong_scheme(l, f):
        return l, with_cell(f, "b1", lambda row: row.__setitem__(fr_scheme, "b"))

    def no_frames(l, f):
        return l, [f[0]]

    def duplicate_frame(l, f):
        return l, [list(row) for row in f] + [list(f[1])]

    def repeat_empty(l, f):
        return l, with_cell(f, "a1", lambda row: (row.__setitem__(fr_new, "0"),
                                                  row.__setitem__(fr_events, "0")))

    def no_reason_column(l, f):
        return l, [row[:fr_reason] + row[fr_reason + 1:] for row in f]

    def wrong_units(l, f):
        result = [list(row) for row in l]
        for row in result[1:]:
            row[lat_value] = "%.6f" % (float(row[lat_value]) / 1000.0)
        return result, f

    def duplicate_event(l, f):
        index = next(i for i, row in enumerate(l)
                     if row[0].endswith("_b2") and int(row[lat_event]) > 200)
        return [list(row) for row in l] + [list(l[index])], f

    def drift(l, f):
        result = [list(row) for row in l]
        for row in result[1:]:
            if row[0].endswith("_a2"):
                row[lat_value] = "%.3f" % (float(row[lat_value]) * 1.5)
        return result, f

    def lost_event(l, f):
        return l, with_cell(f, "b1", lambda row: row.__setitem__(fr_events, "0"))

    def a_without_empty(l, f):
        result = [list(row) for row in f]
        for row in result[1:]:
            if row[0].endswith("_a1") or row[0].endswith("_a2"):
                row[fr_new] = "3"
        return l, result

    def trisected_journal(l, f):
        # Срез 100 самых медленных строк a1: N после прогрева 800 ≥ 300, пороги пройдены,
        # а p99 считается по выжившим (нашла проверка V2).
        a1 = [row for row in l[1:] if row[0].endswith("_a1")]
        keep = set(id(row) for row in a1[:-100])
        return [l[0]] + [row for row in l[1:] if not row[0].endswith("_a1") or id(row) in keep], f

    def replaced_journal(l, f):
        # Подмена, а не срез: общее число строк то же, но сто самых медленных строк a1 заменены
        # сотней новых событий 1001–1100 (повторная проверка V2: приёмка видела только общее число).
        a1 = [row for row in l[1:] if row[0].endswith("_a1")]
        keep = set(id(row) for row in a1[:-100])
        rest = [row for row in l[1:] if not row[0].endswith("_a1") or id(row) in keep]
        fake = []
        for event in range(EVENTS_PER_CELL + 1, EVENTS_PER_CELL + 101):
            t0 = 1_000_000 + event * 16_700
            presented = t0 + 41_500
            fake.append(["replay_static_a1", "static", "replay", "a1", str(event), "1", "4",
                         "41.500", str(t0), "0", "0", "0", "0", str(presented),
                         "1.000", "0.100", str(FRAMES_PER_CELL - 1)])
        head = [l[0]]
        return head + rest[:len([row for row in l[1:] if row[0].endswith("_a1")]) - 100] \
            + fake + rest[len([row for row in l[1:] if row[0].endswith("_a1")]) - 100:], f

    def a1_no_second_commit(l, f):
        result = [list(row) for row in f]
        for row in result[1:]:
            if row[0].endswith("_a1"):
                row[fr_ordinal] = "1"
        return l, result

    def phantom_frame(l, f):
        # Кадр без событий: коммитов и `показано` на 1 больше, строк задержки у него нет,
        # пофреймовая сверка видит 0 = 0 (нашла повторная проверка V2).
        extra = ["replay_static_a1", "a", "901", "5", "5", "0", "1", "показ", "1"]
        return l, [list(row) for row in f] + [extra]

    def a1_not_shown(l, f):
        result = [list(row) for row in f]
        for row in result[1:]:
            if row[0].endswith("_a1"):
                row[-1] = "0"
        return l, result

    def broken_metric(l, f):
        return with_cell(l, "b1", lambda row: row.__setitem__(lat_value, "%.3f"
                                                               % (float(row[lat_value]) + 5.0))), f

    return [
        ("NaN в задержке", nan),
        ("отрицательная задержка", negative),
        ("200 событий после прогрева", few_events),
        ("нет ячейки b2", no_b2),
        ("нет ячейки a2 (контроль дрейфа)", no_a2),
        ("b2: второй коммит в цикле", b2_second_commit),
        ("b1: пустые кадры не сняты", b1_not_fixed),
        ("b2: пустые кадры тоже сняты", b2_stole_filter),
        ("b: второй коммит в цикле", b_second_commit),
        ("b: пустые кадры не сняты", b_no_filter),
        ("нет ячейки b", no_b),
        ("b1 записана схемой b", b1_wrong_scheme),
        ("кадров нет", no_frames),
        ("номер кадра повторён", duplicate_frame),
        ("дубль без события и вершин", repeat_empty),
        ("нет колонки причина", no_reason_column),
        ("единицы задержки /1000", wrong_units),
        ("событие записано дважды", duplicate_event),
        ("дрейф A₂ на 50 %", drift),
        ("событие не доехало до кадров", lost_event),
        ("в A нет пустых кадров", a_without_empty),
        ("журнал задержек срезан: 100 строк a1 выброшено", trisected_journal),
        ("latency_ms не равен t_presented − t0", broken_metric),
        ("журнал заменён: 100 медленных строк a1 подменены", replaced_journal),
        ("в A₁ нет второго коммита", a1_no_second_commit),
        ("фантомный кадр без событий", phantom_frame),
        ("кадры A₁ не показаны", a1_not_shown),
    ]


def run_stats(latency, frames, summary):
    return subprocess.run(
        [sys.executable, "-I", str(STATS),
         "--latency", str(latency), "--frames", str(frames), "--csv", str(summary)],
        capture_output=True, text=True,
    )


def main():
    latency, frames = build()
    failures = 0
    checks = 0
    with tempfile.TemporaryDirectory() as tmp:
        tmp_dir = Path(tmp)
        path_l = tmp_dir / "latency.csv"
        path_f = tmp_dir / "frames.csv"
        path_s = tmp_dir / "summary.csv"

        path_l.write_text(dump(latency), encoding="utf-8")
        path_f.write_text(dump(frames), encoding="utf-8")
        result = run_stats(path_l, path_f, path_s)
        checks += 1
        if result.returncode != 0:
            failures += 1
            print("ПРОВАЛ: нетронутая фикстура отвергнута: " + result.stderr.strip(),
                  file=sys.stderr)

        for name, corruption in make_corruptions(latency, frames):
            corrupt_l, corrupt_f = corruption(latency, frames)
            path_l.write_text(dump(corrupt_l), encoding="utf-8")
            path_f.write_text(dump(corrupt_f), encoding="utf-8")
            result = run_stats(path_l, path_f, path_s)
            checks += 1
            if result.returncode != 1:
                failures += 1
                print("ПРОВАЛ: порча «%s» дала код %d, ожидался 1" % (name, result.returncode),
                      file=sys.stderr)
            elif "НЕ ПРОЙДЕНА" not in result.stderr:
                failures += 1
                print("ПРОВАЛ: порча «%s» отвергнута без сообщения приёмки" % name,
                      file=sys.stderr)

    print("проверок %d, провалов %d" % (checks, failures))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
