#!/usr/bin/env python3
"""R13b: самопроверка приёмки — приёмка обязана падать на испорченном журнале.

Берёт настоящий `reports/r13b-probe.csv`, если он проходит приёмку; иначе — синтетический
образец того же формата. По одному разу портит копию и требует код 1 с сообщением «ОТКАЗ»;
нетронутая копия обязана проходить.

    python3 -I tools/r13b_selftest.py
"""

import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REAL = ROOT / "reports" / "r13b-probe.csv"
STATS = ROOT / "tools" / "r13b_stats.py"

HEADER = ("обновление,ячейка,штрих,ожидается_до_коммита,ожидается_после_коммита,"
          "фаза_низкой_задержки,заявка_на_немедленный_показ,"
          "modelTime,estimatedPresentationTime,опережение_мс")
SCENE = "# звено: UIUpdateLink(windowScene:)"
REQUEST = "# ячейка B: wantsImmediatePresentation = true"


def fixture() -> list[str]:
    """Годный журнал: A и B по 300 кадров, в A каждый десятый кадр с немедленным показом,
    в B — каждый седьмой после коммита; заявка перечитана: 0 в A, 1 в B."""
    lines = [HEADER]
    number = 0
    for cell in ("A", "B"):
        for i in range(300):
            number += 1
            before = 1 if cell == "A" and i % 10 == 0 else 0
            after = 1 if cell == "B" and i % 7 == 0 else 0
            lowlat = 1 if i % 3 == 0 else 0
            request = 0 if cell == "A" else 1
            model = 1000.0 + number * 0.0167
            present = model + 0.0167
            lines.append(f"{number},{cell},1,{before},{after},{lowlat},{request},"
                         f"{model:.6f},{present:.6f},{(present - model) * 1000:.3f}")
    return lines


def run_stats(path: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-I", str(STATS), "--csv", str(path)],
        capture_output=True, text=True,
    )


def run_describe(path: Path) -> subprocess.CompletedProcess:
    """`--describe` — описание журнала, а не приёмка: обязан работать и на журнале, который
    приёмку не проходит (на живом R13b он и не проходит)."""
    return subprocess.run(
        [sys.executable, "-I", str(STATS), "--csv", str(path), "--describe"],
        capture_output=True, text=True,
    )


def rows_of(lines: list[str]) -> list[list[str]]:
    # Служебные строки `# …` и пустые — не данные: приёмка их пропускает, значит и порчи
    # строятся только по строкам кадров.
    return [line.split(",") for line in lines
            if line.strip() and not line.startswith("#")]


def render(rows: list[list[str]], scene=True, evidence=True) -> str:
    """Собирает файл обратно и подкладывает служебные строки, которых требует приёмка.
    `scene=False` — строки звена нет; `scene="late"` — она стоит после первого кадра.
    `evidence=False` — строки заявки нет; `evidence="top"` — она в начале файла."""
    lines = [",".join(row) for row in rows]
    if evidence and any(len(row) > 1 and row[1] == "B" for row in rows[1:]) \
            and not any(line.startswith("#") for line in lines):
        if evidence == "top":
            insert_at = 1
        else:
            insert_at = next(index for index, row in enumerate(rows)
                             if len(row) > 1 and row[1] == "B")
        lines.insert(insert_at, REQUEST)
    if scene is True:
        lines.insert(1, SCENE)
    elif scene == "late":
        lines.insert(2, SCENE)
    return "\n".join(lines) + "\n"


def corruptions(lines: list[str]):
    rows = rows_of(lines)

    def replace(index: int, column: int, value: str):
        result = [list(row) for row in rows]
        result[index][column] = value
        return result

    def map_rows(change):
        result = [list(row) for row in rows]
        for row in result[1:]:
            change(row)
        return result

    def short_a() -> list[list[str]]:
        a = [row for row in rows[1:] if row[1] == "A"][:200]
        rest = [row for row in rows[1:] if row[1] != "A"]
        return [rows[0]] + a + rest

    def drop_b() -> list[list[str]]:
        return [row for row in rows if row[0] == "обновление" or row[1] != "B"]

    def zero_a() -> list[list[str]]:
        result = [list(row) for row in drop_b()]
        for row in result[1:]:
            row[3] = "0"
            row[4] = "0"
        return result

    def swap_times():
        # Оба времени переезжают вместе: опережение остаётся согласованным, и порча ловит
        # именно проверку монотонности `modelTime`, а не сходимость колонки.
        result = [list(row) for row in rows]
        for column in (7, 8):
            result[1][column], result[2][column] = result[2][column], result[1][column]
        return result

    return [
        ("NaN в modelTime", lambda: replace(5, 7, "nan")),
        ("до коммита = 2", lambda: replace(5, 3, "2")),
        ("после коммита = 2", lambda: replace(5, 4, "2")),
        ("кадр вне штриха", lambda: replace(5, 2, "0")),
        ("номер обновления повторён", lambda: replace(6, 0, rows[5][0])),
        ("в ячейке A 200 кадров", short_a),
        ("шапка не та", lambda: [["кадр", "ячейка"] + rows[0][2:]] + rows[1:]),
        ("строк нет", lambda: [rows[0]]),
        ("бесконечность в опережении", lambda: replace(5, 9, "inf")),
        ("в A ноль единиц и нет B", lambda: zero_a()),
        # Заявка перечитывается из свойства: если она не 0 в пассивной ячейке или не 1 в B,
        # журнал больше не доказывает, что заявка применялась.
        ("заявка в A = 1", lambda: replace(5, 6, "1")),
        ("заявка в B = 0", lambda: replace(305, 6, "0")),
        # Ячейка B без строки заявки и строка заявки в начале файла.
        ("B без строки заявки", lambda: [list(row) for row in rows], True, False),
        ("строка заявки в начале файла", lambda: [list(row) for row in rows], True, "top"),
        # Строка звена сцены: без неё журнал не доказывает, каким звеном снят.
        ("нет строки звена", lambda: [list(row) for row in rows], False),
        ("строка звена после первого кадра", lambda: [list(row) for row in rows], "late"),
        # Ниже — дыры, найденные проверкой V2 на R13: все они раньше давали код 0.
        ("опережение обнулено", lambda: map_rows(lambda row: row.__setitem__(9, "0.000"))),
        ("показ равен modelTime", lambda: map_rows(lambda row: row.__setitem__(8, row[7]))),
        ("время пошло назад", lambda: swap_times()),
        ("номер обновления пропущен", lambda: replace(300, 0, "999")),
    ]


def main() -> int:
    if REAL.exists() and run_stats(REAL).returncode == 0:
        source, note = REAL.read_text(encoding="utf-8").splitlines(), "настоящий журнал"
    else:
        source, note = fixture(), "синтетический образец (настоящий журнал не проходит приёмку)"
    print(f"источник порч: {note}")

    failures = 0
    checks = 0
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "r13b.csv"

        path.write_text(render(rows_of(source)), encoding="utf-8")
        result = run_stats(path)
        checks += 1
        if result.returncode != 0:
            failures += 1
            print(f"ПРОВАЛ: нетронутая копия отвергнута: {result.stderr.strip()}",
                  file=sys.stderr)

        result = run_describe(path)
        checks += 1
        if result.returncode != 0 or "промежутки modelTime" not in result.stdout:
            failures += 1
            print(f"ПРОВАЛ: --describe не описал журнал: код {result.returncode}, "
                  f"{result.stderr.strip()}", file=sys.stderr)

        for name, build, *rest in corruptions(source):
            scene = rest[0] if len(rest) > 0 else True
            evidence = rest[1] if len(rest) > 1 else True
            path.write_text(render(build(), scene, evidence), encoding="utf-8")
            result = run_stats(path)
            checks += 1
            if result.returncode != 1:
                failures += 1
                print(f"ПРОВАЛ: порча «{name}» дала код {result.returncode}, ожидался 1",
                      file=sys.stderr)
            elif "ОТКАЗ" not in result.stderr:
                failures += 1
                print(f"ПРОВАЛ: порча «{name}» отвергнута без сообщения ОТКАЗ", file=sys.stderr)

    print(f"проверок {checks}, провалов {failures}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
