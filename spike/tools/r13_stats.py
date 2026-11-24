#!/usr/bin/env python3
"""R13: приёмка журнала пробы PencilKit — выдаёт ли система немедленный показ.

Читает `reports/r13-probe.csv` (или файл из `--csv`) и проверяет объявленное в
`runs/R13-pencilkit-probe.md`: шапка на месте, строки есть, в ячейке A не меньше 300 кадров
штриха, `ожидается_немедленный_показ` и `фаза_низкой_задержки` — только 0 или 1, время конечно,
`штрих` = 1, номер обновления не повторяется. Печатает доли и квантили `опережение_мс`, затем
вердикт: «выдаётся», «не выдаётся» или «нужна ячейка B».

Код возврата 1 — журнал непригоден или нужная ячейка не снята; это отказ приёмки, а не вердикт.

    python3 -I tools/r13_stats.py [--csv reports/r13-probe.csv]
"""

import argparse
import csv
import math
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT = ROOT / "reports" / "r13-probe.csv"

HEADER = [
    "обновление", "ячейка", "штрих", "ожидается_немедленный_показ",
    "фаза_низкой_задержки", "modelTime", "estimatedPresentationTime", "опережение_мс",
]
TARGET = 300


def refuse(message: str) -> int:
    print(f"ОТКАЗ: {message}", file=sys.stderr)
    return 1


def percentile(values: list[float], p: float) -> float:
    ordered = sorted(values)
    index = max(0, min(len(ordered) - 1, math.ceil(len(ordered) * p) - 1))
    return ordered[index]


def read(path: Path):
    if not path.exists():
        return None, refuse(f"нет файла {path} — сначала make r13")
    rows = []
    header = None
    with open(path, newline="", encoding="utf-8") as handle:
        for row in csv.reader(handle):
            if not row or row[0].startswith("#"):
                continue
            if header is None:
                header = row
                continue
            rows.append(row)
    if header != HEADER:
        return None, refuse(f"шапка не та: {header}")
    if not rows:
        return None, refuse("строк нет: ни один кадр штриха не записан")
    return rows, 0


def parse(rows):
    seen = set()
    cells = {"A": [], "B": []}
    for number, row in enumerate(rows, start=2):
        if len(row) != len(HEADER):
            return None, refuse(f"строка {number}: столбцов {len(row)}, ожидалось {len(HEADER)}")
        try:
            update = int(row[0])
            cell = row[1]
            stroke = int(row[2])
            expected = int(row[3])
            lowlat = int(row[4])
            model = float(row[5])
            present = float(row[6])
            lead = float(row[7])
        except ValueError as error:
            return None, refuse(f"строка {number}: не разбирается ({error})")
        if update in seen:
            return None, refuse(f"строка {number}: обновление {update} повторено")
        seen.add(update)
        if cell not in cells:
            return None, refuse(f"строка {number}: ячейка «{cell}» не A и не B")
        if stroke != 1:
            return None, refuse(f"строка {number}: кадр вне штриха (штрих = {stroke})")
        for name, value in (("ожидается_немедленный_показ", expected),
                            ("фаза_низкой_задержки", lowlat)):
            if value not in (0, 1):
                return None, refuse(f"строка {number}: {name} = {value}, ожидалось 0 или 1")
        for name, value in (("modelTime", model), ("estimatedPresentationTime", present),
                            ("опережение_мс", lead)):
            if not math.isfinite(value):
                return None, refuse(f"строка {number}: {name} не конечно ({row})")
        cells[cell].append({"expected": expected, "lowlat": lowlat, "lead": lead,
                            "model": model, "present": present})
    return cells, 0


def describe(label: str, rows: list[dict]) -> int:
    ones = sum(row["expected"] for row in rows)
    leads = [row["lead"] for row in rows]
    print(f"ячейка {label}: кадров штриха {len(rows)}, "
          f"с ожиданием немедленного показа {ones} "
          f"({100.0 * ones / len(rows):.1f} %), "
          f"кадров в фазе низкой задержки "
          f"{sum(row['lowlat'] for row in rows)}")
    print(f"  опережение, мс: p5 {percentile(leads, 0.05):.3f}, "
          f"медиана {percentile(leads, 0.50):.3f}, p95 {percentile(leads, 0.95):.3f}")
    return ones


def main() -> int:
    parser = argparse.ArgumentParser(description="Приёмка журнала R13")
    parser.add_argument("--csv", default=str(DEFAULT), help="журнал пробы")
    args = parser.parse_args()

    rows, code = read(Path(args.csv))
    if rows is None:
        return code
    cells, code = parse(rows)
    if cells is None:
        return code

    if len(cells["A"]) < TARGET:
        return refuse(f"в ячейке A {len(cells['A'])} кадров штриха, нужно не меньше {TARGET}")
    if cells["B"] and len(cells["B"]) < TARGET:
        return refuse(f"в ячейке B {len(cells['B'])} кадров штриха, нужно не меньше {TARGET}")

    a_ones = describe("A", cells["A"])
    b_ones = describe("B", cells["B"]) if cells["B"] else None

    print()
    if a_ones > 0:
        print(f"вердикт: выдаётся — пассивная ячейка получила немедленный показ "
              f"в {a_ones} кадрах из {len(cells['A'])}")
    elif b_ones is None:
        return refuse("вердикт: нужна ячейка B — в пассивной ячейке A ноль кадров с немедленным "
                      "показом, а заявки на него не было; без B «не просит» и «отказывает» "
                      "неразличимы")
    elif b_ones > 0:
        print(f"вердикт: выдаётся — но только по заявке: в A ноль кадров, в B "
              f"{b_ones} из {len(cells['B'])}")
    else:
        print(f"вердикт: не выдаётся — ни в пассивной ячейке A, ни в ячейке B с заявкой "
              f"немедленного показа нет (0 из {len(cells['A'])} и 0 из {len(cells['B'])}); "
              f"на этом железе и версии системы режима нет")
    return 0


if __name__ == "__main__":
    sys.exit(main())
