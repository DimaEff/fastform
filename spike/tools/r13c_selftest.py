#!/usr/bin/env python3
"""R13c: самопроверка приёмки — приёмка обязана падать на испорченном журнале.

Берёт настоящий `reports/r13c-probe.csv`, если он проходит приёмку; иначе — синтетический
образец того же формата. Каждой порче подкладывается отрицательный контроль геттера
(`r13c-check.csv`), кроме порчи «нет контроля»: без него приёмка обязана отказать.

Сводка сессии устройства строится из тех же строк, что и журнал, — иначе сверка отказала бы
любую порчу не по её правилу. Две порчи проверяют саму сверку: подделанный «после коммита» при
честной сводке и отсутствующая сводка.

    python3 -I tools/r13c_selftest.py
"""

import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REAL = ROOT / "reports" / "r13c-probe.csv"
STATS = ROOT / "tools" / "r13c_stats.py"

HEADER = ("обновление,ячейка,штрих,ожидается_до_коммита,ожидается_после_коммита,"
          "фаза_низкой_задержки,наша_заявка,перечитано,"
          "modelTime,estimatedPresentationTime,опережение_мс")
SCENE = "# звено: UIUpdateLink(windowScene:)"
REQUEST = "# заявка: установлено true, перечитано 0"


def row(number, cell, before=0, after=0, lowlat=0, our=0, read_back=0, model=None):
    model = 1000.0 + number * 0.0167 if model is None else model
    present = model + 0.0167
    return (f"{number},{cell},1,{before},{after},{lowlat},{our},{read_back},"
            f"{model:.6f},{present:.6f},{(present - model) * 1000:.3f}")


def fixture() -> list[str]:
    """Годный журнал: A пассивная, B с заявкой программы, перечитывание = 0 в обеих ячейках.
    Каждый десятый кадр A — с немедленным показом, чтобы нетронутая копия давала вердикт."""
    lines = [HEADER]
    number = 0
    for i in range(300):
        number += 1
        lines.append(row(number, "A", before=1 if i % 10 == 0 else 0))
    for i in range(300):
        number += 1
        lines.append(row(number, "B", our=1))
    return lines


def control_fixture(scene=True, count=30) -> list[str]:
    lines = [HEADER]
    if scene:
        lines.append(SCENE)
    for number in range(1, count + 1):
        lines.append(row(number, "A", our=1))
    return lines


def run_stats(path: Path, check: Path, session: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-I", str(STATS), "--csv", str(path), "--check", str(check),
         "--session", str(session)],
        capture_output=True, text=True,
    )


def run_describe(path: Path, check: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-I", str(STATS), "--csv", str(path), "--check", str(check),
         "--describe"],
        capture_output=True, text=True,
    )


def rows_of(lines: list[str]) -> list[list[str]]:
    return [line.split(",") for line in lines
            if line.strip() and not line.startswith("#")]


CONTROL_UPDATES = 30


def session_of(rows: list[list[str]], control_updates=CONTROL_UPDATES) -> str:
    """Сводка, которую устройство пишет само: числа берутся из тех же строк журнала.

    Строка контроля геттера входит в сводку: приёмка сверяет по ней число обновлений и нулевое
    перечитывание контрольного журнала (нашла проверка V2: без привязки контроль можно
    подменить другим непустым журналом).
    """
    lines = []
    for cell in ("A", "B"):
        part = [row for row in rows[1:] if len(row) > 1 and row[1] == cell]
        if not part:
            continue
        if cell == "B":
            lines.append("R13c: ячейка B — заявка на немедленный показ включена, "
                         f"перечитано: {int(part[0][7])}")
        ones = sum(int(row[3]) + int(row[4]) for row in part)
        lines.append(f"R13c: ячейка {cell} набрана, {len(part)} кадров, expected=1: {ones}")
    if control_updates is not None:
        lines.append(f"R13c: самопроверка оснастки, обновлений {control_updates}, "
                     f"expected=1: 0, заявка перечитана = 1: 0")
    return "\n".join(lines) + "\n"


def render(rows: list[list[str]], scene=True, evidence=True) -> str:
    lines = [",".join(row) for row in rows]
    if evidence and any(len(row) > 1 and row[1] == "B" for row in rows[1:]) \
            and not any(line.startswith("#") for line in lines):
        if evidence == "top":
            insert_at = 1
        elif evidence == "mid":
            # Граница блоков, когда B идёт первым: служебная строка остаётся на позиции,
            # равной числу строк A, и проверка порядка заявки её пропускает.
            insert_at = len(rows) - 300
        else:
            insert_at = next(index for index, row in enumerate(rows)
                             if len(row) > 1 and row[1] == "B")
        line = REQUEST.replace("перечитано 0", "перечитано 1") if evidence == "lie" else REQUEST
        lines.insert(insert_at, line)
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

    def mixed_read() -> list[list[str]]:
        # Половина строк B с перечитыванием 1, половина с 0: геттер «менялся посреди ячейки».
        result = [list(row) for row in rows]
        for row in result[301:]:
            if int(row[0]) % 2 == 0:
                row[7] = "1"
        return result

    def swapped_blocks() -> list[list[str]]:
        # Блоки переставлены (B первым), номера и времена пересобраны по порядку — все счётчики
        # «по ячейкам» остаются верными, и без проверки непрерывности журнал проходит.
        b = [list(row) for row in rows[1:] if row[1] == "B"]
        a = [list(row) for row in rows[1:] if row[1] == "A"]
        result = [rows[0]] + b + a
        for number, row in enumerate(result[1:], start=1):
            row[0] = str(number)
            model = 1000.0 + number * 0.0167
            row[8] = f"{model:.6f}"
            row[9] = f"{model + 0.0167:.6f}"
            row[10] = "16.700"
        return result

    def zero_lead_consistent() -> list[list[str]]:
        # Опережение и estimatedPresentationTime обнулены согласованно: внутренняя сходимость
        # держится, и прежняя проверка этого не видела.
        result = [list(row) for row in rows]
        for row in result[1:]:
            row[9] = row[8]
            row[10] = "0.000"
        return result

    def swap_times():
        result = [list(row) for row in rows]
        for column in (8, 9):
            result[1][column], result[2][column] = result[2][column], result[1][column]
        return result

    return [
        ("NaN в modelTime", lambda: replace(5, 8, "nan")),
        ("до коммита = 2", lambda: replace(5, 3, "2")),
        ("после коммита = 2", lambda: replace(5, 4, "2")),
        ("кадр вне штриха", lambda: replace(5, 2, "0")),
        ("номер обновления повторён", lambda: replace(6, 0, rows[5][0])),
        ("в ячейке A 200 кадров", short_a),
        ("шапка не та", lambda: [["кадр", "ячейка"] + rows[0][2:]] + rows[1:]),
        ("строк нет", lambda: [rows[0]]),
        ("бесконечность в опережении", lambda: replace(5, 10, "inf")),
        ("в A ноль единиц и нет B", lambda: zero_a()),
        # Заявка программы и перечитывание — отдельные колонки, их смешение ловится по одной.
        ("наша заявка в A = 1", lambda: replace(5, 6, "1")),
        ("наша заявка в B = 0", lambda: replace(305, 6, "0")),
        ("перечитывание в A = 1", lambda: replace(5, 7, "1")),
        ("перечитывание в B смешано", mixed_read),
        # Строка заявки и строка звена.
        ("B без строки заявки", lambda: [list(row) for row in rows], True, False),
        ("строка заявки в начале файла", lambda: [list(row) for row in rows], True, "top"),
        ("нет строки звена", lambda: [list(row) for row in rows], False),
        ("строка звена после первого кадра", lambda: [list(row) for row in rows], "late"),
        # Дыры, найденные проверкой V2 на R13.
        ("опережение обнулено", lambda: map_rows(lambda row: row.__setitem__(10, "0.000"))),
        ("показ равен modelTime", lambda: map_rows(lambda row: row.__setitem__(9, row[8]))),
        ("время пошло назад", lambda: swap_times()),
        ("номер обновления пропущен", lambda: replace(300, 0, "999")),
        # Отрицательный контроль обязателен, когда геттер не подтверждает заявку.
        ("нет контроля геттера", lambda: [list(row) for row in rows], True, True, "missing"),
        # Сверка со сводкой устройства (нашла проверка V2: без неё одна правка переворачивала
        # вердикт при коде 0).
        ("подделан один «после коммита» в B", lambda: replace(305, 4, "1"),
         True, True, True, "source"),
        ("нет сводки сессии", lambda: [list(row) for row in rows], True, True, True, "missing"),
        # Дыры приёмки, найденные повторной проверкой V2: порядок блоков, ложь служебной строки,
        # согласованное обнуление опережения.
        ("блоки A и B переставлены", lambda: swapped_blocks(), True, "mid"),
        ("служебная строка перечитывания лжёт", lambda: [list(row) for row in rows],
         True, "lie"),
        ("опережение обнулено согласованно", zero_lead_consistent),
        # Привязка контроля: звено, порядок и сверка числа обновлений со сводкой устройства.
        ("контроль без строки звена", lambda: [list(row) for row in rows], True, True,
         "no-scene"),
        ("сводка контроля не сходится с журналом", lambda: [list(row) for row in rows],
         True, True, True, "control-wrong"),
    ]


def main() -> int:
    check_real = ROOT / "reports" / "r13c-check.csv"
    session_real = ROOT / "logs" / "r13c" / "session.log"
    if (REAL.exists() and check_real.exists() and session_real.exists()
            and run_stats(REAL, check_real, session_real).returncode == 0):
        source, note = REAL.read_text(encoding="utf-8").splitlines(), "настоящий журнал"
    else:
        source, note = fixture(), "синтетический образец (настоящий журнал не проходит приёмку)"
    print(f"источник порч: {note}")

    failures = 0
    checks = 0
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "r13c.csv"
        check_path = Path(tmp) / "r13c-check.csv"
        session_path = Path(tmp) / "session.log"
        check_path.write_text("\n".join(control_fixture()) + "\n", encoding="utf-8")

        path.write_text(render(rows_of(source)), encoding="utf-8")
        session_path.write_text(session_of(rows_of(source)), encoding="utf-8")
        result = run_stats(path, check_path, session_path)
        checks += 1
        if result.returncode != 0:
            failures += 1
            print(f"ПРОВАЛ: нетронутая копия отвергнута: {result.stderr.strip()}",
                  file=sys.stderr)

        result = run_describe(path, check_path)
        checks += 1
        if result.returncode != 0 or "промежутки modelTime" not in result.stdout:
            failures += 1
            print(f"ПРОВАЛ: --describe не описал журнал: код {result.returncode}, "
                  f"{result.stderr.strip()}", file=sys.stderr)

        for name, build, *rest in corruptions(source):
            scene = rest[0] if len(rest) > 0 else True
            evidence = rest[1] if len(rest) > 1 else True
            control = rest[2] if len(rest) > 2 else True
            session = rest[3] if len(rest) > 3 else True
            corrupted = build()
            path.write_text(render(corrupted, scene, evidence), encoding="utf-8")
            if session == "source":
                session_path.write_text(session_of(rows_of(source)), encoding="utf-8")
            elif session == "missing":
                session_path.unlink(missing_ok=True)
            elif session == "control-wrong":
                session_path.write_text(session_of(corrupted, control_updates=76),
                                        encoding="utf-8")
            else:
                session_path.write_text(session_of(corrupted), encoding="utf-8")
            if control == "missing":
                target = Path(tmp) / "нет-контроля.csv"
            elif control == "no-scene":
                target = Path(tmp) / "контроль-без-звена.csv"
                target.write_text("\n".join(control_fixture(scene=False)) + "\n",
                                  encoding="utf-8")
            else:
                target = check_path
            result = run_stats(path, target, session_path)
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
