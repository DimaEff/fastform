#!/usr/bin/env python3
"""R13: приёмка журнала пробы PencilKit — выдаёт ли система немедленный показ.

Читает `reports/r13-probe.csv` (или файл из `--csv`) и проверяет объявленное в
`runs/R13-pencilkit-probe.md`: шапка на месте, строки есть, в ячейке A не меньше 300 кадров
штриха, `ожидается_немедленный_показ` и `фаза_низкой_задержки` — только 0 или 1, время конечно,
`штрих` = 1, номер обновления не повторяется, `опережение_мс` сходится с
`(estimatedPresentationTime − modelTime) × 1000` и лежит в −100…100 мс, номера обновлений идут
подряд с 1, `modelTime` растёт от строки к строке, а если есть ячейка B — есть и служебная
строка `# ячейка B: wantsImmediatePresentation = true`, стоящая ровно между ячейками A и B:
без неё и без её места нечем подтвердить, что заявка на немедленный показ действительно
включалась после пассивной ячейки. Печатает доли и квантили `опережение_мс`, затем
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
        return None, None, refuse(f"нет файла {path} — сначала make r13")
    rows = []
    comments = []
    header = None
    with open(path, newline="", encoding="utf-8") as handle:
        for row in csv.reader(handle):
            if not row:
                continue
            if row[0].startswith("#"):
                # Позиция служебной строки в потоке данных важна: заявка на немедленный показ
                # делается между ячейками A и B, и строка обязана стоять там же.
                comments.append((len(rows), row[0]))
                continue
            if header is None:
                header = row
                continue
            rows.append(row)
    if header != HEADER:
        return None, None, refuse(f"шапка не та: {header}")
    if not rows:
        return None, None, refuse("строк нет: ни один кадр штриха не записан")
    return rows, comments, 0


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
        # Колонка опережения сверяется с двумя временами: без этого обнулённая колонка или
        # `estimatedPresentationTime = modelTime` проходили приёмку с кодом 0 (нашла проверка V2).
        computed = (present - model) * 1000
        if abs(lead - computed) > 0.01:
            return None, refuse(f"строка {number}: опережение {lead} мс не равно "
                                f"(estimatedPresentationTime − modelTime) × 1000 = "
                                f"{computed:.3f} мс")
        # Правдоподобие: кадр не отстоит от «сейчас» на минуты. Ноль и минус допустимы — так
        # выглядел бы немедленный показ, ради которого проба и поставлена; отсекаем только
        # испорченные времена.
        if not (-100.0 <= lead <= 100.0):
            return None, refuse(f"строка {number}: опережение {lead} мс вне −100…100 мс — "
                                f"время испорчено")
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

    rows, comments, code = read(Path(args.csv))
    if rows is None:
        return code
    cells, code = parse(rows)
    if cells is None:
        return code

    if len(cells["A"]) < TARGET:
        return refuse(f"в ячейке A {len(cells['A'])} кадров штриха, нужно не меньше {TARGET}")
    if cells["B"] and len(cells["B"]) < TARGET:
        return refuse(f"в ячейке B {len(cells['B'])} кадров штриха, нужно не меньше {TARGET}")
    # Колонка `ожидается_немедленный_показ` — ответ системы, а не наша заявка. Без служебной
    # строки нечем подтвердить, что заявка вообще включалась, и «отказ системы» неотличим от
    # «ячейку B сняли пассивно»: вердикт по B без неё недействителен.
    request_lines = [position for position, line in comments
                     if "wantsImmediatePresentation = true" in line]
    if cells["B"] and not request_lines:
        return refuse("в журнале есть ячейка B, но нет строки "
                      "«# ячейка B: wantsImmediatePresentation = true» — заявка на немедленный "
                      "показ не подтверждена")
    # Строка заявки обязана стоять ровно на границе ячеек: после всех кадров A и до первого
    # кадра B. Она пишется в той же ветке, что включает свойство; перенесённая в начало файла,
    # она была бы надписью, а не свидетельством порядка (нашла проверка V2).
    if cells["B"] and request_lines != [len(cells["A"])]:
        return refuse("строка заявки стоит не между ячейками A и B (позиция %s, кадров A %d): "
                      "порядок включения заявки не подтверждён"
                      % (request_lines, len(cells["A"])))
    # Номера обновлений идут подряд с 1, а `modelTime` растёт: журнал пишется по порядку, и
    # разрыв в нумерации или убывание времени — потерянные/переставленные строки. Без этих
    # проверок перестановка строк и пропуск номера проходили с кодом 0 (нашла проверка V2).
    numbers = [int(row[0]) for row in rows]
    if numbers != list(range(1, len(rows) + 1)):
        return refuse("номера обновлений не идут подряд с 1: строки потеряны или переставлены")
    times = [float(row[5]) for row in rows]
    if any(later <= earlier for earlier, later in zip(times, times[1:])):
        return refuse("modelTime не растёт от строки к строке: строки переставлены или время "
                      "испорчено")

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
              f"система не отметила немедленный показ ни в одном кадре штриха")
    return 0


if __name__ == "__main__":
    sys.exit(main())
