#!/usr/bin/env python3
"""R13b: приёмка журнала пробы на звене сцены — выдаёт ли система немедленный показ.

Читает `reports/r13b-probe.csv` (или файл из `--csv`) и проверяет объявленное в
`runs/R13b-scene-link.md`:

- шапка из 10 колонок, в ячейке A не меньше 300 кадров штриха, в B (если она снята) — тоже;
- служебная строка `# звено: UIUpdateLink(windowScene:)` ровно одна и до первой строки данных:
  без неё журнал не доказывает, каким звеном он снят;
- строка `# ячейка B: wantsImmediatePresentation = true` ровно на границе ячеек A и B;
- три флаговые колонки — только 0 или 1, `штрих` = 1, времена конечны, `опережение_мс` сходится
  с `(estimatedPresentationTime − modelTime) × 1000` и лежит в −100…100 мс;
- `заявка_на_немедленный_показ` = 0 во всех строках A и = 1 во всех строках B: это перечитанное
  значение свойства, а не наше намерение;
- номера обновлений идут подряд с 1, `modelTime` растёт от строки к строке.

Печатает доли флага до и после коммита, число строк, где фазы разошлись, и квантили
`опережение_мс`, затем вердикт.

Код возврата 1 — журнал непригоден или нужная ячейка не снята; это отказ приёмки, а не вердикт.

`--describe` печатает таблицы 1–3 отчёта (кадры по ячейкам, квантили опережения, промежутки
`modelTime`) без условий приёмки: на живом журнале R13b приёмка отказывает, а числа отчёта
должны воспроизводиться из закоммиченного CSV (нашла проверка V2).

    python3 -I tools/r13b_stats.py [--csv reports/r13b-probe.csv] [--describe]
"""

import argparse
import csv
import math
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT = ROOT / "reports" / "r13b-probe.csv"

HEADER = [
    "обновление", "ячейка", "штрих", "ожидается_до_коммита", "ожидается_после_коммита",
    "фаза_низкой_задержки", "заявка_на_немедленный_показ",
    "modelTime", "estimatedPresentationTime", "опережение_мс",
]
TARGET = 300
SCENE_LINE = "# звено: UIUpdateLink(windowScene:)"
REQUEST_LINE = "ячейка B: wantsImmediatePresentation = true"


def refuse(message: str) -> int:
    print(f"ОТКАЗ: {message}", file=sys.stderr)
    return 1


def percentile(values: list[float], p: float) -> float:
    ordered = sorted(values)
    index = max(0, min(len(ordered) - 1, math.ceil(len(ordered) * p) - 1))
    return ordered[index]


def read(path: Path):
    if not path.exists():
        return None, None, refuse(f"нет файла {path} — сначала make r13b")
    rows = []
    comments = []
    header = None
    with open(path, newline="", encoding="utf-8") as handle:
        for row in csv.reader(handle):
            if not row:
                continue
            if row[0].startswith("#"):
                # Позиция служебной строки в потоке данных важна: заявка на немедленный показ
                # делается между ячейками A и B, а строка звена — до всякого счёта.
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
            before = int(row[3])
            after = int(row[4])
            lowlat = int(row[5])
            request = int(row[6])
            model = float(row[7])
            present = float(row[8])
            lead = float(row[9])
        except ValueError as error:
            return None, refuse(f"строка {number}: не разбирается ({error})")
        if update in seen:
            return None, refuse(f"строка {number}: обновление {update} повторено")
        seen.add(update)
        if cell not in cells:
            return None, refuse(f"строка {number}: ячейка «{cell}» не A и не B")
        if stroke != 1:
            return None, refuse(f"строка {number}: кадр вне штриха (штрих = {stroke})")
        for name, value in (("ожидается_до_коммита", before),
                            ("ожидается_после_коммита", after),
                            ("фаза_низкой_задержки", lowlat),
                            ("заявка_на_немедленный_показ", request)):
            if value not in (0, 1):
                return None, refuse(f"строка {number}: {name} = {value}, ожидалось 0 или 1")
        for name, value in (("modelTime", model), ("estimatedPresentationTime", present),
                            ("опережение_мс", lead)):
            if not math.isfinite(value):
                return None, refuse(f"строка {number}: {name} не конечно ({row})")
        # Колонка опережения сверяется с двумя временами: обнулённая колонка или
        # `estimatedPresentationTime = modelTime` иначе проходят с кодом 0.
        computed = (present - model) * 1000
        if abs(lead - computed) > 0.01:
            return None, refuse(f"строка {number}: опережение {lead} мс не равно "
                                f"(estimatedPresentationTime − modelTime) × 1000 = "
                                f"{computed:.3f} мс")
        # Правдоподобие: кадр не отстоит от «сейчас» на минуты. Ноль и минус допустимы — так
        # выглядел бы немедленный показ, ради которого проба и поставлена.
        if not (-100.0 <= lead <= 100.0):
            return None, refuse(f"строка {number}: опережение {lead} мс вне −100…100 мс — "
                                f"время испорчено")
        cells[cell].append({"before": before, "after": after, "lowlat": lowlat,
                            "request": request, "lead": lead, "model": model})
    return cells, 0


def describe(label: str, rows: list[dict]) -> dict:
    total = len(rows)
    before_ones = sum(row["before"] for row in rows)
    after_ones = sum(row["after"] for row in rows)
    split = sum(1 for row in rows if row["before"] != row["after"])
    requests = sum(row["request"] for row in rows)
    leads = [row["lead"] for row in rows]
    print(f"ячейка {label}: кадров штриха {total}; ожидается до коммита {before_ones} "
          f"({100.0 * before_ones / total:.1f} %), после коммита {after_ones} "
          f"({100.0 * after_ones / total:.1f} %), фазы разошлись в {split} строках; "
          f"кадров в фазе низкой задержки {sum(row['lowlat'] for row in rows)}; "
          f"перечитанная заявка = 1 в {requests} строках")
    print(f"  опережение, мс: p5 {percentile(leads, 0.05):.3f}, "
          f"медиана {percentile(leads, 0.50):.3f}, p95 {percentile(leads, 0.95):.3f}")
    return {"ones": before_ones + after_ones, "before": before_ones, "after": after_ones,
            "split": split}


def describe_journal(cells: dict) -> None:
    """Таблицы 1–3 отчёта из журнала — без условий приёмки (те живут выше).

    Считает то же, что печатает приёмка, плюс разбивку промежутков `modelTime`: без этого
    таблица 3 отчёта не воспроизводилась из закоммиченного CSV (нашла проверка V2).
    """
    print("ячейка | кадров | expected=1 до | после | фазы разошлись | низкая задержка = 1 | "
          "заявка = 1")
    for label in ("A", "B"):
        rows = cells[label]
        if not rows:
            continue
        print("%-6s | %6d | %13d | %5d | %14d | %18d | %9d"
              % (label, len(rows), sum(row["before"] for row in rows),
                 sum(row["after"] for row in rows),
                 sum(1 for row in rows if row["before"] != row["after"]),
                 sum(row["lowlat"] for row in rows), sum(row["request"] for row in rows)))
    print()
    print("опережение, мс: ячейка | p5 | медиана | p95 | min | max")
    for label in ("A", "B"):
        rows = cells[label]
        if not rows:
            continue
        leads = [row["lead"] for row in rows]
        print("%-6s | %.3f | %.3f | %.3f | %.3f | %.3f"
              % (label, percentile(leads, 0.05), percentile(leads, 0.50),
                 percentile(leads, 0.95), min(leads), max(leads)))
    print()
    print("промежутки modelTime: внутри ячеек всего / короче 100 мс / разбивка короче 100 мс / "
          "паузы больше 100 мс")
    for label in ("A", "B"):
        rows = cells[label]
        if not rows:
            continue
        times = [row["model"] for row in rows]
        gaps = [(later - earlier) * 1000.0 for earlier, later in zip(times, times[1:])]
        short = [gap for gap in gaps if gap <= 100.0]
        long = [gap for gap in gaps if gap > 100.0]
        counts = {}
        for gap in short:
            key = "%.3f" % gap
            counts[key] = counts.get(key, 0) + 1
        print("  %s: %d / %d / %s / %s"
              % (label, len(gaps), len(short),
                 ", ".join("%s × %d" % (key, counts[key]) for key in sorted(counts)),
                 ", ".join("%.3f" % gap for gap in long) or "нет"))
        print("    длительность (последний − первый modelTime): %.6f с"
              % (times[-1] - times[0]))
    if cells["A"] and cells["B"]:
        gap = (cells["B"][0]["model"] - cells["A"][-1]["model"]) * 1000.0
        print("  между ячейками: %.3f мс" % gap)


def main() -> int:
    parser = argparse.ArgumentParser(description="Приёмка журнала R13b")
    parser.add_argument("--csv", default=str(DEFAULT), help="журнал пробы")
    parser.add_argument("--describe", action="store_true",
                        help="напечатать таблицы 1–3 отчёта без условий приёмки")
    args = parser.parse_args()

    rows, comments, code = read(Path(args.csv))
    if rows is None:
        return code
    cells, code = parse(rows)
    if cells is None:
        return code

    if args.describe:
        describe_journal(cells)
        return 0

    if len(cells["A"]) < TARGET:
        return refuse(f"в ячейке A {len(cells['A'])} кадров штриха, нужно не меньше {TARGET}")
    if cells["B"] and len(cells["B"]) < TARGET:
        return refuse(f"в ячейке B {len(cells['B'])} кадров штриха, нужно не меньше {TARGET}")

    # Звено, которым снят журнал, — часть результата: ответ видового звена выдать за ответ сцены
    # нельзя (ровно этого не хватало в R13). Строка обязана стоять до первой строки данных.
    scene_lines = [position for position, line in comments if line == SCENE_LINE]
    if not scene_lines:
        return refuse(f"нет строки «{SCENE_LINE}» — журнал не подтверждает, что снят на звене "
                      f"сцены; в файле служебные строки: "
                      f"{[line for _, line in comments]}")
    if scene_lines != [0]:
        return refuse(f"строка звена сцены стоит не до данных (позиции {scene_lines})")

    # Перечитанная заявка — свидетельство, что свойство действительно включалось (и что оно
    # читается обратно), а не только служебная строка.
    a_requests = sum(row["request"] for row in cells["A"])
    if a_requests:
        return refuse(f"в пассивной ячейке A заявка перечитана как 1 в {a_requests} строках — "
                      f"ячейка A перестала быть пассивной")
    if cells["B"]:
        requests = [position for position, line in comments if REQUEST_LINE in line]
        if not requests:
            return refuse(f"в журнале есть ячейка B, но нет строки «# {REQUEST_LINE}» — заявка "
                          f"на немедленный показ не подтверждена")
        if requests != [len(cells["A"])]:
            return refuse("строка заявки стоит не между ячейками A и B (позиция %s, кадров A %d): "
                          "порядок включения заявки не подтверждён"
                          % (requests, len(cells["A"])))
        passive = [index for index, row in enumerate(cells["B"], start=1)
                   if row["request"] != 1]
        if passive:
            return refuse(f"в ячейке B заявка перечитана не как 1 в {len(passive)} строках "
                          f"(первая — {passive[0]}-я): свойство не применилось или читается не "
                          f"от того звена")

    # Номера обновлений идут подряд с 1, а `modelTime` растёт: журнал пишется по порядку, и
    # разрыв в нумерации или убывание времени — потерянные/переставленные строки.
    numbers = [int(row[0]) for row in rows]
    if numbers != list(range(1, len(rows) + 1)):
        return refuse("номера обновлений не идут подряд с 1: строки потеряны или переставлены")
    times = [float(row[7]) for row in rows]
    if any(later <= earlier for earlier, later in zip(times, times[1:])):
        return refuse("modelTime не растёт от строки к строке: строки переставлены или время "
                      "испорчено")

    a = describe("A", cells["A"])
    b = describe("B", cells["B"]) if cells["B"] else None

    print()
    if a["ones"] > 0:
        print(f"вердикт: выдаётся — пассивная ячейка на звене сцены получила немедленный показ "
              f"в {a['ones']} кадрах из {len(cells['A'])} (до коммита {a['before']}, "
              f"после {a['after']})")
    elif b is None:
        return refuse("вердикт: нужна ячейка B — в пассивной ячейке A ноль кадров с немедленным "
                      "показом, а заявки на него не было; без B «не просит» и «отказывает» "
                      "неразличимы")
    elif b["ones"] > 0:
        print(f"вердикт: выдаётся — но только по заявке: в A ноль кадров, в B {b['ones']} "
              f"из {len(cells['B'])} (до коммита {b['before']}, после {b['after']})")
    else:
        print(f"вердикт: не выдаётся — на звене сцены ни пассивная ячейка A, ни ячейка B "
              f"с перечитанной заявкой не получили немедленного показа "
              f"(0 из {len(cells['A'])} и 0 из {len(cells['B'])}); система не отметила "
              f"немедленный показ ни в одном кадре штриха")
    return 0


if __name__ == "__main__":
    sys.exit(main())
