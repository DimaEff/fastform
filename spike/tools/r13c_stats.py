#!/usr/bin/env python3
"""R13c: приёмка журнала звена сцены, где заявка отделена от перечитывания.

Читает `reports/r13c-probe.csv` (или `--csv`) и проверяет объявленное в
`runs/R13c-scene-link-request.md`:

- шапка из 11 колонок, не меньше 300 кадров штриха в A и 300 в B (если B снята);
- служебная строка `# звено: UIUpdateLink(windowScene:)` ровно одна и до данных;
- строка `# заявка: установлено true, перечитано K` ровно одна, на границе ячеек, и K совпадает
  с колонкой `перечитано` всех строк B (иначе служебная строка может лгать при верных колонках);
- ячейки идут одним блоком A, затем одним блоком B: строка A после первой B — перемешанные
  блоки, и счётчики «по ячейкам» тогда считают не то, что записано в файле;
- при нулевых флагах немедленного показа медиана опережения не меньше половины шага кадров:
  согласованно обнулённое опережение иначе проходит, потому что внутренняя сходимость держится;
- `наша_заявка` = 0 во всех строках A и = 1 во всех строках B;
- `перечитано` = 0 во всех строках A; в B — либо 1 во всех, либо 0 во всех, но не смесь;
- если в B перечитывание = 0, обязателен отрицательный контроль `reports/r13c-check.csv`
  (журнал `-r13c-check-request`): не меньше 20 строк, `наша_заявка` = 1 и `перечитано` = 0 во
  всех — он показывает, что геттер на этом iPadOS не отдаёт установленное значение; контроль
  сам обязан быть привязан: строка звена сцены до данных, номера подряд с 1, `modelTime` растёт
  (иначе вместо него можно подложить любой непустой журнал);
- три флаговые колонки — только 0/1, `штрих` = 1, времена конечны, опережение сходится с
  временами и лежит в −100…100 мс, номера идут подряд с 1, `modelTime` растёт;
- числа журнала сходятся со сводкой самого устройства в `logs/r13c/session.log`: строки
  `R13c: ячейка A|B набрана, N кадров, expected=1: K`, `R13c: ячейка B — заявка на немедленный
  показ включена, перечитано: K` и `R13c: самопроверка оснастки, обновлений N, … перечитана = 1: K`
  (число обновлений и нулевое перечитывание контроля). Это второй свидетель: без него одна
  правка колонки `ожидается_после_коммита` переворачивала вердикт (нашла проверка V2).

Код возврата 1 — отказ приёмки, а не вердикт.

`--describe` печатает таблицы 1–4 отчёта без условий приёмки: кадры по ячейкам, квантили
опережения, промежутки `modelTime`, строки контрольного журнала.

    python3 -I tools/r13c_stats.py [--csv reports/r13c-probe.csv] [--check reports/r13c-check.csv]
                                   [--session logs/r13c/session.log] [--describe]
"""

import argparse
import csv
import math
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT = ROOT / "reports" / "r13c-probe.csv"
DEFAULT_CHECK = ROOT / "reports" / "r13c-check.csv"
DEFAULT_SESSION = ROOT / "logs" / "r13c" / "session.log"

HEADER = [
    "обновление", "ячейка", "штрих", "ожидается_до_коммита", "ожидается_после_коммита",
    "фаза_низкой_задержки", "наша_заявка", "перечитано",
    "modelTime", "estimatedPresentationTime", "опережение_мс",
]
TARGET = 300
SCENE_LINE = "# звено: UIUpdateLink(windowScene:)"
REQUEST_LINE = re.compile(r"^# заявка: установлено true, перечитано (\d+)$")
SUMMARY = re.compile(r"^R13c: ячейка ([AB]) набрана, (\d+) кадров, expected=1: (\d+)$")
REQUEST_STATE = re.compile(
    r"^R13c: ячейка B — заявка на немедленный показ включена, перечитано: (\d+)$")
CONTROL_SUMMARY = re.compile(
    r"^R13c: самопроверка оснастки, обновлений (\d+), expected=1: \d+, "
    r"заявка перечитана = 1: (\d+)$")


def refuse(message: str) -> int:
    print(f"ОТКАЗ: {message}", file=sys.stderr)
    return 1


def percentile(values: list[float], p: float) -> float:
    ordered = sorted(values)
    index = max(0, min(len(ordered) - 1, math.ceil(len(ordered) * p) - 1))
    return ordered[index]


def read(path: Path):
    if not path.exists():
        return None, None, refuse(f"нет файла {path}")
    rows = []
    comments = []
    header = None
    with open(path, newline="", encoding="utf-8") as handle:
        for row in csv.reader(handle):
            if not row:
                continue
            if row[0].startswith("#"):
                # Служебная строка может содержать запятую: склеиваем поля назад, иначе
                # `# заявка: установлено true, перечитано 0` режется на два и не находится.
                comments.append((len(rows), ",".join(row)))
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
            our = int(row[6])
            read_back = int(row[7])
            model = float(row[8])
            present = float(row[9])
            lead = float(row[10])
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
                            ("наша_заявка", our),
                            ("перечитано", read_back)):
            if value not in (0, 1):
                return None, refuse(f"строка {number}: {name} = {value}, ожидалось 0 или 1")
        for name, value in (("modelTime", model), ("estimatedPresentationTime", present),
                            ("опережение_мс", lead)):
            if not math.isfinite(value):
                return None, refuse(f"строка {number}: {name} не конечно ({row})")
        computed = (present - model) * 1000
        if abs(lead - computed) > 0.01:
            return None, refuse(f"строка {number}: опережение {lead} мс не равно "
                                f"(estimatedPresentationTime − modelTime) × 1000 = "
                                f"{computed:.3f} мс")
        if not (-100.0 <= lead <= 100.0):
            return None, refuse(f"строка {number}: опережение {lead} мс вне −100…100 мс — "
                                f"время испорчено")
        cells[cell].append({"before": before, "after": after, "lowlat": lowlat,
                            "our": our, "read": read_back, "lead": lead,
                            "update": update, "model": model})
    return cells, 0


def check_blocks(rows) -> int:
    """Ячейки обязаны идти одним блоком A, затем одним блоком B.

    Счётчики `cells` разбирают строки по метке, поэтому перемешанные блоки дают верные числа при
    неверном файле: 300 строк A и 300 B, но вперемешку (нашла проверка V2).
    """
    seen_b = False
    for number, row in enumerate(rows, start=2):
        cell = row[1]
        if cell == "B":
            seen_b = True
        elif seen_b:
            return refuse(f"строка {number}: ячейка A после ячейки B — блоки ячеек перемешаны, "
                          f"порядок прогона не подтверждён")
    return 0


def check_control(path: Path):
    """Отрицательный контроль: заявка выставлена без человека, геттер обязан не отдать её.

    Возвращает (число строк, код): число строк нужно, чтобы сверить контроль со сводкой самого
    устройства — без этого журнал контроля можно подменить другим непустым журналом (нашла
    проверка V2).
    """
    rows, comments, code = read(path)
    if rows is None:
        return None, code
    cells, code = parse(rows)
    if cells is None:
        return None, code
    # Как и у живого журнала: звено, которым снят контроль, — часть утверждения.
    scene_lines = [position for position, line in comments if line == SCENE_LINE]
    if not scene_lines:
        return None, refuse(f"в контрольном журнале нет строки «{SCENE_LINE}» — он не "
                            f"подтверждает, что снят на звене сцены")
    if scene_lines != [0]:
        return None, refuse(f"в контрольном журнале строка звена стоит не до данных "
                            f"(позиции {scene_lines})")
    if cells["B"]:
        return None, refuse(f"в контрольном журнале {path} есть ячейка B — это не самопроверка "
                            f"заявки")
    control = cells["A"]
    if len(control) < 20:
        return None, refuse(f"в контрольном журнале {len(control)} строк, нужно не меньше 20")
    numbers = [row["update"] for row in control]
    if numbers != list(range(1, len(control) + 1)):
        return None, refuse("в контрольном журнале номера обновлений не идут подряд с 1: "
                            "строки потеряны или переставлены")
    models = [row["model"] for row in control]
    if any(later <= earlier for earlier, later in zip(models, models[1:])):
        return None, refuse("в контрольном журнале modelTime не растёт от строки к строке: "
                            "строки переставлены или время испорчено")
    passive = [index for index, row in enumerate(control, start=1) if row["our"] != 1]
    if passive:
        return None, refuse(f"в контрольном журнале заявка программы не стоит в 1 в "
                            f"{len(passive)} строках (первая — {passive[0]}-я)")
    seen = [index for index, row in enumerate(control, start=1) if row["read"] != 0]
    if seen:
        return None, refuse(f"в контрольном журнале геттер отдал 1 в {len(seen)} строках "
                            f"(первая — {seen[0]}-я): значит перечитывание работает, и нулевая "
                            f"колонка живого журнала требует другого объяснения")
    print(f"контроль геттера: {len(control)} строк, заявка программы = 1 во всех, "
          f"перечитывание = 0 во всех")
    return len(control), 0


def check_session(path: Path, cells: dict, control_count) -> int:
    """Сводка устройства: числа журнала обязаны совпасть с тем, что приложение сказало само.
    Без этого одна правка `ожидается_после_коммита` переворачивала вердикт при коде 0."""
    if not path.exists():
        return refuse(f"нет сводки сессии {path}: журнал без второго свидетеля не принимается")
    summaries: dict[str, list[tuple[int, int]]] = {}
    states: list[int] = []
    controls: list[tuple[int, int]] = []
    with open(path, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            line = line.rstrip("\r\n")
            match = SUMMARY.match(line)
            if match:
                summaries.setdefault(match.group(1), []).append(
                    (int(match.group(2)), int(match.group(3))))
                continue
            match = REQUEST_STATE.match(line)
            if match:
                states.append(int(match.group(1)))
                continue
            match = CONTROL_SUMMARY.match(line)
            if match:
                controls.append((int(match.group(1)), int(match.group(2))))
    for label in ("A", "B"):
        rows = cells[label]
        if not rows:
            continue
        found = summaries.get(label, [])
        if len(found) != 1:
            return refuse(f"в сводке сессии {path} строк «ячейка {label} набрана» {len(found)}, "
                          f"нужна ровно одна")
        count, ones = found[0]
        frames = len(rows)
        in_journal = sum(row["before"] + row["after"] for row in rows)
        if (count, ones) != (frames, in_journal):
            return refuse(f"сводка сессии и журнал расходятся по ячейке {label}: устройство "
                          f"сказало кадров {count}, expected=1 {ones}; в журнале кадров {frames}, "
                          f"ожидается 1 в {in_journal} строках")
        print(f"сводка сессии по ячейке {label} сходится с журналом: кадров {count}, "
              f"expected=1 {ones}")
    if cells["B"]:
        if len(states) != 1:
            return refuse(f"в сводке сессии {path} строк «ячейка B — заявка … перечитано» "
                          f"{len(states)}, нужна ровно одна")
        read_b = cells["B"][0]["read"]
        if states[0] != read_b:
            return refuse(f"сводка сессии говорит «перечитано: {states[0]}», а журнал — "
                          f"{read_b} во всех строках B: одно из двух испорчено")
        print(f"сводка сессии по перечитыванию в B сходится с журналом: {states[0]}")
    if control_count is not None:
        if len(controls) != 1:
            return refuse(f"в сводке сессии {path} строк «самопроверка оснастки» {len(controls)}, "
                          f"нужна ровно одна: контроль геттера не подтверждён устройством")
        updates, reread = controls[0]
        if (updates, reread) != (control_count, 0):
            return refuse(f"сводка сессии и контрольный журнал расходятся: устройство сказало "
                          f"обновлений {updates}, перечитывание = 1 в {reread}; в журнале "
                          f"{control_count} строк и 0 перечитываний")
        print(f"сводка сессии по контролю геттера сходится с журналом: обновлений {updates}, "
              f"перечитывание {reread}")
    return 0


def describe(label: str, rows: list[dict]) -> dict:
    total = len(rows)
    before_ones = sum(row["before"] for row in rows)
    after_ones = sum(row["after"] for row in rows)
    split = sum(1 for row in rows if row["before"] != row["after"])
    leads = [row["lead"] for row in rows]
    print(f"ячейка {label}: кадров штриха {total}; ожидается до коммита {before_ones} "
          f"({100.0 * before_ones / total:.1f} %), после коммита {after_ones} "
          f"({100.0 * after_ones / total:.1f} %), фазы разошлись в {split} строках; "
          f"наша заявка = 1 в {sum(row['our'] for row in rows)} строках; "
          f"перечитано = 1 в {sum(row['read'] for row in rows)} строках; "
          f"кадров в фазе низкой задержки {sum(row['lowlat'] for row in rows)}")
    print(f"  опережение, мс: p5 {percentile(leads, 0.05):.3f}, "
          f"медиана {percentile(leads, 0.50):.3f}, p95 {percentile(leads, 0.95):.3f}")
    return {"ones": before_ones + after_ones, "before": before_ones, "after": after_ones,
            "split": split}


def describe_journal(cells: dict, check_path: Path) -> None:
    """Таблицы 1–4 отчёта из журналов — без условий приёмки (те живут выше)."""
    print("ячейка | кадров | expected=1 до | после | фазы разошлись | наша заявка = 1 | "
          "перечитано = 1 | низкая задержка = 1")
    for label in ("A", "B"):
        rows = cells[label]
        if not rows:
            continue
        print("%-6s | %6d | %13d | %5d | %14d | %16d | %14d | %18d"
              % (label, len(rows), sum(row["before"] for row in rows),
                 sum(row["after"] for row in rows),
                 sum(1 for row in rows if row["before"] != row["after"]),
                 sum(row["our"] for row in rows), sum(row["read"] for row in rows),
                 sum(row["lowlat"] for row in rows)))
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
    rows, _, code = read(check_path)
    if rows is None or code != 0:
        print()
        print("контроль геттера: журнал %s не прочитан" % check_path)
        return
    control, code = parse(rows)
    if control is None or code != 0:
        print()
        print("контроль геттера: журнал %s не разобран" % check_path)
        return
    print()
    print("контроль геттера: строк %d, наша заявка = 1 в %d, перечитано = 1 в %d"
          % (len(control["A"]) + len(control["B"]),
             sum(row["our"] for row in control["A"] + control["B"]),
             sum(row["read"] for row in control["A"] + control["B"])))


def main() -> int:
    parser = argparse.ArgumentParser(description="Приёмка журнала R13c")
    parser.add_argument("--csv", default=str(DEFAULT), help="журнал пробы")
    parser.add_argument("--check", default=str(DEFAULT_CHECK),
                        help="журнал отрицательного контроля геттера")
    parser.add_argument("--session", default=str(DEFAULT_SESSION),
                        help="журнал сессии устройства со сводками «ячейка набрана»")
    parser.add_argument("--describe", action="store_true",
                        help="напечатать таблицы 1–4 отчёта без условий приёмки")
    args = parser.parse_args()

    rows, comments, code = read(Path(args.csv))
    if rows is None:
        return code
    cells, code = parse(rows)
    if cells is None:
        return code

    if args.describe:
        describe_journal(cells, Path(args.check))
        return 0

    if len(cells["A"]) < TARGET:
        return refuse(f"в ячейке A {len(cells['A'])} кадров штриха, нужно не меньше {TARGET}")
    if cells["B"] and len(cells["B"]) < TARGET:
        return refuse(f"в ячейке B {len(cells['B'])} кадров штриха, нужно не меньше {TARGET}")

    scene_lines = [position for position, line in comments if line == SCENE_LINE]
    if not scene_lines:
        return refuse(f"нет строки «{SCENE_LINE}» — журнал не подтверждает звено сцены")
    if scene_lines != [0]:
        return refuse(f"строка звена сцены стоит не до данных (позиции {scene_lines})")

    code = check_blocks(rows)
    if code != 0:
        return code

    requests = [(position, match.group(1)) for position, line in comments
                for match in [REQUEST_LINE.match(line)] if match]
    if cells["B"] and not requests:
        return refuse("нет строки «# заявка: установлено true, перечитано K» между ячейками: "
                      "порядок заявки не подтверждён")
    if cells["B"] and [position for position, _ in requests] != [len(cells["A"])]:
        return refuse(f"строка заявки стоит не между ячейками A и B (позиции "
                      f"{[position for position, _ in requests]}, кадров A {len(cells['A'])})")
    # Значение строки разбирается и сверяется с колонкой: «перечитано 1» или «перечитано 0
    # (подделка)» иначе проходят, потому что проверялась только позиция (нашла проверка V2).
    if cells["B"]:
        stated = int(requests[0][1])
        if stated != cells["B"][0]["read"]:
            return refuse(f"служебная строка говорит «перечитано {stated}», а колонка "
                          f"«перечитано» — {cells['B'][0]['read']} во всех строках B: одно из "
                          f"двух испорчено")

    # Заявка программы: 0 в A, 1 в B. Это наше состояние, а не ответ системы.
    early = [index for index, row in enumerate(cells["A"], start=1) if row["our"] != 0]
    if early:
        return refuse(f"в пассивной ячейке A заявка программы = 1 в {len(early)} строках "
                      f"(первая — {early[0]}-я)")
    if cells["B"]:
        missing = [index for index, row in enumerate(cells["B"], start=1) if row["our"] != 1]
        if missing:
            return refuse(f"в ячейке B заявка программы не = 1 в {len(missing)} строках "
                          f"(первая — {missing[0]}-я)")

    # Перечитывание: 0 в A; в B — однородно. Смесь означает, что геттер менялся посреди ячейки,
    # и тогда он не свидетель ни в одну сторону.
    read_a = [index for index, row in enumerate(cells["A"], start=1) if row["read"] != 0]
    if read_a:
        return refuse(f"в пассивной ячейке A перечитывание = 1 в {len(read_a)} строках "
                      f"(первая — {read_a[0]}-я)")
    control_count = None
    if cells["B"]:
        read_b = [row["read"] for row in cells["B"]]
        if any(value != read_b[0] for value in read_b):
            return refuse("в ячейке B перечитывание смешано из 0 и 1: геттер менялся посреди "
                          "ячейки — ни подтверждения, ни отказа")
        control_count = None
        if read_b[0] == 0:
            control_count, code = check_control(Path(args.check))
            if code != 0:
                return code
        else:
            print("перечитывание подтверждает заявку: в B геттер отдал 1 во всех строках")

    code = check_session(Path(args.session), cells, control_count)
    if code != 0:
        return code

    numbers = [int(row[0]) for row in rows]
    if numbers != list(range(1, len(rows) + 1)):
        return refuse("номера обновлений не идут подряд с 1: строки потеряны или переставлены")
    times = [float(row[8]) for row in rows]
    if any(later <= earlier for earlier, later in zip(times, times[1:])):
        return refuse("modelTime не растёт от строки к строке: строки переставлены или время "
                      "испорчено")

    # Опережение при нулевых флагах не может быть нулевым: система не обещала показ в тот же
    # момент, и кадр обязан отстоять от modelTime хотя бы на половину шага. Иначе согласованное
    # обнуление estimatedPresentationTime и опережения проходит с кодом 0 (нашла проверка V2).
    all_rows = cells["A"] + cells["B"]
    if not any(row["before"] or row["after"] for row in all_rows):
        step = percentile([(later - earlier) * 1000.0 for earlier, later
                           in zip([row["model"] for row in all_rows][:-1],
                                  [row["model"] for row in all_rows][1:])], 0.50)
        median_lead = percentile([row["lead"] for row in all_rows], 0.50)
        if median_lead < 0.5 * step:
            return refuse(f"при нулевых флагах немедленного показа медиана опережения "
                          f"{median_lead:.3f} мс меньше половины шага кадров ({0.5 * step:.3f} мс): "
                          f"время показа согласованно подделано")

    a = describe("A", cells["A"])
    b = describe("B", cells["B"]) if cells["B"] else None

    print()
    if a["ones"] > 0:
        print(f"вердикт: выдаётся — пассивная ячейка на звене сцены получила немедленный показ "
              f"в {a['ones']} кадрах из {len(cells['A'])} (до коммита {a['before']}, "
              f"после {a['after']})")
    elif b is None:
        return refuse("вердикт: нужна ячейка B — в пассивной ячейке A ноль кадров с немедленным "
                      "показом, а заявки на него не было")
    elif b["ones"] > 0:
        print(f"вердикт: выдаётся — но только по заявке: в A ноль кадров, в B {b['ones']} "
              f"из {len(cells['B'])} (до коммита {b['before']}, после {b['after']})")
    else:
        print(f"вердикт: не выдаётся — на звене сцены ни пассивная ячейка A, ни ячейка B "
              f"с выставленной заявкой не получили немедленного показа "
              f"(0 из {len(cells['A'])} и 0 из {len(cells['B'])}); система не отметила "
              f"немедленный показ ни в одном кадре штриха")
    return 0


if __name__ == "__main__":
    sys.exit(main())
