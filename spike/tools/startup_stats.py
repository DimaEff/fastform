#!/usr/bin/env python3
"""R7: приёмка старта и памяти (`runs/R7-startup.md`).

Читает CSV, которые приложение пишет на устройстве, и падает, если прогон неполный:
меньше 10 строк старта, пустое поле, первый кадр ≤ 0, первый штрих раньше первого кадра,
нет строки памяти на 10 000 штрихов, нет строки или записанного отказа на 50 000,
wasm-инстанс больше лимита.

Печатает сводку и пишет `reports/r7-summary.csv`: каждое число отчёта — строка этого файла.
"""

import argparse
import csv
import os
import sys

STARTUP_HEADER = ["запуск", "pre_main_мс", "viewDidLoad_мс", "wasm_мс",
                  "первый_кадр_мс", "активно_мс", "первый_штрих_мс", "footprint_кб"]
MEMORY_HEADER = ["запуск", "штрихов", "сэмплов_на_штрих", "построение_мс",
                 "footprint_до_кб", "footprint_после_кб", "рост_кб", "байт_на_штрих"]
WASM_HEADER = ["величина", "значение", "единица", "комментарий"]

MIN_COLD_RUNS = 10
WASM_LIMIT_KB = 65536.0
MEMORY_TARGETS = (10000, 50000)


def fail(message):
    print(f"R7: приёмка НЕ пройдена: {message}", file=sys.stderr)
    sys.exit(1)


def percentile(values, p):
    ordered = sorted(values)
    index = max(0, min(len(ordered) - 1, int(round(len(ordered) * p)) - 1))
    return ordered[index]


def read_csv(path, header, name):
    if not os.path.exists(path):
        fail(f"нет файла {name}: {path}")
    with open(path, newline="", encoding="utf-8") as handle:
        reader = csv.reader(handle)
        rows = list(reader)
    if not rows:
        fail(f"{name}: файл пуст")
    if rows[0] != header:
        fail(f"{name}: заголовок не тот: {rows[0]}")
    return [dict(zip(header, row)) for row in rows[1:] if row]


def number(row, key, name):
    raw = row.get(key, "").strip()
    if not raw:
        fail(f"{name}: пустое поле {key} в строке {row}")
    try:
        return float(raw)
    except ValueError:
        fail(f"{name}: {key} не число: {raw!r}")


def load_startup(path):
    rows = read_csv(path, STARTUP_HEADER, "старт")
    if len(rows) < MIN_COLD_RUNS:
        fail(f"старт: {len(rows)} строк при нужных {MIN_COLD_RUNS}")
    launches = set()
    for row in rows:
        for key in STARTUP_HEADER:
            number(row, key, "старт")
        first_frame = number(row, "первый_кадр_мс", "старт")
        active = number(row, "активно_мс", "старт")
        first_stroke = number(row, "первый_штрих_мс", "старт")
        if first_frame <= 0:
            fail(f"старт: первый кадр не показан ({first_frame}) в строке {row}")
        if active <= 0:
            fail(f"старт: приложение не стало активным ({active}) в строке {row}")
        if first_stroke < active:
            fail(f"старт: штрих показан до активации ({first_stroke} < {active}) — "
                 "такой кадр компоновщик обязан пропустить, число недостоверно")
        if first_stroke < first_frame:
            fail(f"старт: штрих раньше кадра ({first_stroke} < {first_frame})")
        launches.add(int(number(row, "запуск", "старт")))
    if len(launches) != len(rows):
        fail(f"старт: номера запусков повторяются: {sorted(launches)}")
    return rows


def load_memory(path, failure_path):
    rows = read_csv(path, MEMORY_HEADER, "память")
    by_target = {}
    for row in rows:
        for key in MEMORY_HEADER:
            number(row, key, "память")
        by_target[int(number(row, "штрихов", "память"))] = row
    for target in MEMORY_TARGETS:
        if target in by_target:
            continue
        if target == MEMORY_TARGETS[-1] and os.path.exists(failure_path) \
                and os.path.getsize(failure_path) > 0:
            print(f"R7: {target} штрихов — записанный отказ, см. {failure_path}")
            continue
        fail(f"память: нет строки на {target} штрихов и нет записанного отказа")
    return by_target


def load_wasm(path):
    rows = read_csv(path, WASM_HEADER, "wasm-инстанс")
    values = {}
    for row in rows:
        try:
            values[row["величина"]] = float(row["значение"])
        except ValueError:
            continue
    for key in ("размер_модуля", "страниц_памяти", "линейная_память"):
        if key not in values:
            fail(f"wasm-инстанс: нет строки {key}")
    if values["размер_модуля"] <= 0:
        fail("wasm-инстанс: размер модуля ≤ 0")
    if values["линейная_память"] > WASM_LIMIT_KB:
        fail(f"wasm-инстанс: {values['линейная_память']} КиБ больше лимита {WASM_LIMIT_KB}")
    return values


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--startup", default="logs/r7-startup/r7-startup.csv")
    parser.add_argument("--memory", default="logs/r7-memory/r7-memory.csv")
    parser.add_argument("--failure", default="logs/r7-memory/failure.txt")
    parser.add_argument("--wasm", default="reports/r7-wasm-instance.csv")
    parser.add_argument("--out-startup", default="reports/r7-startup.csv")
    parser.add_argument("--out-memory", default="reports/r7-memory.csv")
    parser.add_argument("--summary", default="reports/r7-summary.csv")
    args = parser.parse_args()

    startup = load_startup(args.startup)
    memory = load_memory(args.memory, args.failure)
    wasm = load_wasm(args.wasm)

    cold = [float(row["первый_кадр_мс"]) for row in startup]
    stroke = [float(row["первый_штрих_мс"]) for row in startup]
    active = [float(row["активно_мс"]) for row in startup]
    pre_main = [float(row["pre_main_мс"]) for row in startup]
    view_did_load = [float(row["viewDidLoad_мс"]) for row in startup]
    wasm_ms = [float(row["wasm_мс"]) for row in startup]
    footprint = [float(row["footprint_кб"]) for row in startup]

    summary = []

    def add(metric, value, unit, n, comment=""):
        summary.append((metric, f"{value:.1f}", unit, str(n), comment))

    n = len(startup)
    add("холодный старт p50", percentile(cold, 0.5), "мс", n, "процесс → первый кадр")
    add("холодный старт p95", percentile(cold, 0.95), "мс", n, "")
    add("холодный старт min", min(cold), "мс", n, "")
    add("холодный старт max", max(cold), "мс", n, "")
    add("первый штрих p50", percentile(stroke, 0.5), "мс", n, "процесс → кадр со штрихом")
    add("первый штрих p95", percentile(stroke, 0.95), "мс", n, "")
    add("первый штрих min", min(stroke), "мс", n, "")
    add("первый штрих max", max(stroke), "мс", n, "")
    add("активация p50", percentile(active, 0.5), "мс", n,
        "до активации кадры компоновщик пропускает")
    add("активация p95", percentile(active, 0.95), "мс", n, "")
    add("активация min", min(active), "мс", n, "")
    add("активация max", max(active), "мс", n, "")
    add("штрих сверх активации p50",
        percentile([s - a for s, a in zip(stroke, active)], 0.5), "мс", n,
        "первый штрих минус активация: наша доля после старта системы")
    add("pre-main p50", percentile(pre_main, 0.5), "мс", n, "процесс → didFinishLaunching")
    add("pre-main p95", percentile(pre_main, 0.95), "мс", n, "")
    add("viewDidLoad p50", percentile(view_did_load, 0.5), "мс", n, "")
    add("viewDidLoad p95", percentile(view_did_load, 0.95), "мс", n, "")
    add("wasm p50", percentile(wasm_ms, 0.5), "мс", n, "загрузка модуля и самопроверка")
    add("wasm p95", percentile(wasm_ms, 0.95), "мс", n, "")
    add("footprint после штриха p50", percentile(footprint, 0.5), "КиБ", n, "")

    for target in MEMORY_TARGETS:
        row = memory.get(target)
        if row is None:
            add(f"память {target} штрихов", 0, "штрих", 0, "отказ, см. failure.txt")
            continue
        add(f"память {target} до", float(row["footprint_до_кб"]), "КиБ", target, "")
        add(f"память {target} после", float(row["footprint_после_кб"]), "КиБ", target, "")
        add(f"память {target} рост", float(row["рост_кб"]), "КиБ", target, "")
        add(f"память {target} на штрих", float(row["байт_на_штрих"]), "байт", target, "")
        add(f"память {target} построение", float(row["построение_мс"]), "мс", target, "")

    add("wasm размер модуля", wasm["размер_модуля"], "байт", 1, "")
    add("wasm страниц", wasm["страниц_памяти"], "страница", 1, "64 КиБ на страницу")
    add("wasm линейная память", wasm["линейная_память"], "КиБ", 1, "лимит 65536")
    add("wasm лимит", WASM_LIMIT_KB, "КиБ", 1, "design/40 W8")

    for out, src in ((args.out_startup, args.startup), (args.out_memory, args.memory)):
        # Копия «вход → выход» с теми же путями обнуляла вход: open(out, "w") срезал файл
        # раньше, чем из него читали (найдено в R9 на reports/r7-*.csv). Сначала читаем, потом
        # пишем, и не пишем вовсе, если это один и тот же файл.
        with open(src, encoding="utf-8") as source:
            text = source.read()
        if os.path.abspath(out) == os.path.abspath(src):
            continue
        os.makedirs(os.path.dirname(out) or ".", exist_ok=True)
        with open(out, "w", encoding="utf-8") as target:
            target.write(text)
    os.makedirs(os.path.dirname(args.summary) or ".", exist_ok=True)
    with open(args.summary, "w", newline="", encoding="utf-8") as handle:
        writer = csv.writer(handle)
        writer.writerow(["метрика", "значение", "единица", "N", "комментарий"])
        writer.writerows(summary)

    print(f"R7: старт — {n} запусков, холодный старт p50 "
          f"{percentile(cold, 0.5):.1f} / p95 {percentile(cold, 0.95):.1f} мс, "
          f"первый штрих p50 {percentile(stroke, 0.5):.1f} / p95 {percentile(stroke, 0.95):.1f} мс")
    for target in MEMORY_TARGETS:
        row = memory.get(target)
        if row is None:
            print(f"R7: память {target} штрихов — отказ")
        else:
            print(f"R7: память {target} штрихов — footprint "
                  f"{float(row['footprint_до_кб']) / 1024:.0f} → "
                  f"{float(row['footprint_после_кб']) / 1024:.0f} МБ, "
                  f"{float(row['байт_на_штрих']):.0f} байт на штрих")
    print(f"R7: wasm-инстанс — модуль {wasm['размер_модуля']:.0f} байт, "
          f"память {wasm['линейная_память']:.0f} КиБ при лимите {WASM_LIMIT_KB:.0f}")
    print(f"R7: сводка {args.summary}")
    print("R7: приёмка пройдена")


if __name__ == "__main__":
    main()
