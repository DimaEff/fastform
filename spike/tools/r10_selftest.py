#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""R10: самопроверка приёмки — приёмка обязана падать на испорченном входе.

Приёмка, которая проходит всегда, ничего не проверяет. Этот скрипт берёт настоящие CSV прогона,
портит их одиннадцатью способами и требует, чтобы `r10_stats.py` на каждой порче вернул код 1,
а на нетронутой копии — 0. Всё делается во временном каталоге: настоящие файлы не меняются.

Порчи:
  1. единицы: `кодирование_мкс` и `gpu_мкс` поделены на 1000 (мкс прочитаны как мс);
  2. открытие 1M: у вариантов B/C/D время открытия заменено на -1;
  3. контроль дрейфа: строки `10k-control` удалены;
  4. пустая ячейка: удалены все кадры `50k/D/zoomanim`;
  5. NaN: одно время кадра заменено на `nan`;
  6. мало кадров: в `1k/A/fit` оставлено 10 показанных кадров (порог — 30);
  7. нет колонки `интервал_мкс`: проверка 60 Гц обязана отказать, а не промолчать;
  8. память в 10 раз: `footprint_до_кб` и `footprint_после_кб` умножены на 10;
  9. геометрия события /1000: `r10-stroke.csv` был нечитаемым для проверки;
 10. открытие 1M за 1,0 мс: правдоподобие открытия;
 11. провал гейта при целых числах: 10k/A стоит в 5 раз дороже — приёмка обязана вернуть 1.

usage: python3 -I tools/r10_selftest.py [--frames F] [--docs D] [--stroke S]
"""

import argparse
import csv
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
STATS = os.path.join(HERE, "r10_stats.py")


def load(path):
    with open(path, encoding="utf-8-sig", newline="") as handle:
        reader = csv.DictReader(handle)
        return reader.fieldnames, list(reader)


def save(path, fields, rows):
    with open(path, "w", encoding="utf-8", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=fields)
        writer.writeheader()
        writer.writerows(rows)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--frames", default=os.path.join("reports", "r10-frames.csv"))
    parser.add_argument("--docs", default=os.path.join("reports", "r10-docs.csv"))
    parser.add_argument("--stroke", default=os.path.join("reports", "r10-stroke.csv"))
    args = parser.parse_args()

    frames_fields, frames = load(args.frames)
    docs_fields, docs = load(args.docs)
    stroke_fields, strokes = load(args.stroke)

    work = tempfile.mkdtemp(prefix="r10selftest-")
    cases = []

    def case(name, frames_rows, docs_rows, expect_fail, stroke_rows=None):
        directory = os.path.join(work, name)
        os.makedirs(directory)
        fpath = os.path.join(directory, "frames.csv")
        dpath = os.path.join(directory, "docs.csv")
        spath = os.path.join(directory, "stroke.csv")
        save(fpath, frames_fields, frames_rows)
        save(dpath, docs_fields, docs_rows)
        save(spath, stroke_fields, strokes if stroke_rows is None else stroke_rows)
        # Все три файла лежат в одном каталоге: пути передаются дальше явно.
        return (name, fpath, dpath, spath, expect_fail)

    cases.append(case("эталон", frames, docs, False))

    scaled = [dict(row) for row in frames]
    for row in scaled:
        row["кодирование_мкс"] = "%.3f" % (float(row["кодирование_мкс"]) / 1000.0)
        row["gpu_мкс"] = "%.3f" % (float(row["gpu_мкс"]) / 1000.0)
    cases.append(case("единицы-в-1000-раз", scaled, docs, True))

    no_open = [dict(row) for row in docs]
    for row in no_open:
        if row["документ"] == "1m" and row["вариант"] in ("B", "C", "D"):
            row["открытие_мс"] = "-1.0"
    cases.append(case("открытие-без-BCD", frames, no_open, True))

    no_control = [row for row in frames if row["документ"] != "10k-control"]
    cases.append(case("нет-контроля", no_control, docs, True))

    no_cell = [row for row in frames
               if not (row["документ"] == "50k" and row["вариант"] == "D"
                       and row["фаза"] == "zoomanim")]
    cases.append(case("пустая-ячейка", no_cell, docs, True))

    with_nan = [dict(row) for row in frames]
    for row in with_nan:
        # Номер кадра сквозной по прогону, поэтому берём первую подходящую строку, а не номер.
        if row["документ"] == "10k" and row["вариант"] == "A" and row["показан"] == "1":
            row["gpu_мкс"] = "nan"
            break
    cases.append(case("nan", with_nan, docs, True))

    few = []
    kept = 0
    for row in frames:
        if row["документ"] == "1k" and row["вариант"] == "A" and row["фаза"] == "fit":
            kept += 1
            if kept > 10:
                continue
        few.append(row)
    cases.append(case("мало-кадров", few, docs, True))

    # Колонка `интервал_мкс` без неё проверка 60 Гц молча выключалась и приёмка давала код 0
    # на испорченном файле (нашла проверка V2). Здесь колонка удалена целиком.
    without_interval = [{key: value for key, value in row.items() if key != "интервал_мкс"}
                        for row in frames]
    cases.append(case("нет-колонки-интервала", without_interval, docs, True))

    # Ниже — порчи в файлах, которые до сих пор только читались для таблиц (нашла проверка V2).
    heavy = [dict(row) for row in docs]
    for row in heavy:
        for key in ("footprint_до_кб", "footprint_после_кб"):
            row[key] = "%.1f" % (float(row[key]) * 10.0)
    cases.append(case("память-в-10-раз", frames, heavy, True))

    scaled_geometry = [dict(row) for row in strokes]
    for row in scaled_geometry:
        row["геометрия_мкс"] = "%.4f" % (float(row["геометрия_мкс"]) / 1000.0)
    cases.append(case("геометрия-в-1000-раз-меньше", frames, docs, True, scaled_geometry))

    instant_open = [dict(row) for row in docs]
    for row in instant_open:
        if row["документ"] == "1m" and row["вариант"] == "A":
            row["открытие_мс"] = "1.0"
    cases.append(case("открытие-1-мс", frames, instant_open, True))

    slow = [dict(row) for row in frames]
    for row in slow:
        if row["документ"] == "10k" and row["вариант"] == "A":
            row["кодирование_мкс"] = "%.3f" % (float(row["кодирование_мкс"]) * 5.0)
    cases.append(case("гейт-провален", slow, docs, True))

    failures = 0
    try:
        for name, fpath, dpath, spath, expect_fail in cases:
            code = subprocess.run(
                [sys.executable, "-I", STATS, "--frames", fpath, "--docs", dpath,
                 "--stroke", spath, "--csv", os.path.join(work, name + ".csv")],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode
            ok = (code != 0) if expect_fail else (code == 0)
            print("R10 самопроверка: %-20s ожидался код %s, получен %d — %s"
                  % (name, "1" if expect_fail else "0", code, "верно" if ok else "НЕВЕРНО"))
            if not ok:
                failures += 1
        print("R10 самопроверка: провалов %d из %d" % (failures, len(cases)))
        return 1 if failures else 0
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
