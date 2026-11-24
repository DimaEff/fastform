#!/usr/bin/env python3
"""R13: самопроверка приёмки — приёмка обязана падать на испорченном журнале.

Берёт настоящий `reports/r13-probe.csv`, если он проходит приёмку; иначе — синтетический
образец того же формата (настоящий мог законно не пройти, например когда нужная ячейка B не
снята, и тогда порчи проверялись бы на непригодном входе). По одному разу портит копию и
требует код 1 с сообщением «ОТКАЗ»; нетронутая копия обязана проходить.

    python3 -I tools/r13_selftest.py
"""

import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REAL = ROOT / "reports" / "r13-probe.csv"
STATS = ROOT / "tools" / "r13_stats.py"

HEADER = ("обновление,ячейка,штрих,ожидается_немедленный_показ,фаза_низкой_задержки,"
          "modelTime,estimatedPresentationTime,опережение_мс")


def fixture() -> list[str]:
    """Годный журнал: A и B по 300 кадров, в A каждый десятый кадр с немедленным показом."""
    lines = [HEADER]
    number = 0
    for cell in ("A", "B"):
        for i in range(300):
            number += 1
            expected = 1 if cell == "A" and i % 10 == 0 else 0
            lowlat = 1 if i % 3 == 0 else 0
            model = 1000.0 + number * 0.0167
            present = model + 0.0167
            lines.append(f"{number},{cell},1,{expected},{lowlat},"
                         f"{model:.6f},{present:.6f},{(present - model) * 1000:.3f}")
    return lines


def run_stats(path: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-I", str(STATS), "--csv", str(path)],
        capture_output=True, text=True,
    )


def rows_of(lines: list[str]) -> list[list[str]]:
    return [line.split(",") for line in lines]


def corruptions(lines: list[str]):
    rows = rows_of(lines)

    def replace(index: int, column: int, value: str):
        result = [list(row) for row in rows]
        result[index][column] = value
        return result

    def short_a() -> list[list[str]]:
        a = [row for row in rows[1:] if row[1] == "A"][:200]
        rest = [row for row in rows[1:] if row[1] != "A"]
        return [rows[0]] + a + rest

    def drop_b() -> list[list[str]]:
        return [row for row in rows if row[0] == "обновление" or row[1] != "B"]

    def zero_expected() -> list[list[str]]:
        result = [list(row) for row in drop_b()]
        for row in result[1:]:
            row[3] = "0"
        return result

    return [
        ("NaN в modelTime", lambda: replace(5, 5, "nan")),
        ("ожидается = 2", lambda: replace(5, 3, "2")),
        ("кадр вне штриха", lambda: replace(5, 2, "0")),
        ("номер обновления повторён", lambda: replace(6, 0, rows[5][0])),
        ("в ячейке A 200 кадров", short_a),
        ("шапка не та", lambda: [["кадр", "ячейка"] + rows[0][2:]] + rows[1:]),
        ("строк нет", lambda: [rows[0]]),
        ("бесконечность в опережении", lambda: replace(5, 7, "inf")),
        ("в A ноль единиц и нет B", lambda: zero_expected()),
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
        path = Path(tmp) / "r13.csv"

        path.write_text("\n".join(source) + "\n", encoding="utf-8")
        result = run_stats(path)
        checks += 1
        if result.returncode != 0:
            failures += 1
            print(f"ПРОВАЛ: нетронутая копия отвергнута: {result.stderr.strip()}",
                  file=sys.stderr)

        for name, build in corruptions(source):
            path.write_text("\n".join(",".join(row) for row in build()) + "\n",
                            encoding="utf-8")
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
