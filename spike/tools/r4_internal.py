#!/usr/bin/env python3
"""R4: наша сторона в режиме сравнения — по журналу приложения, без камеры и человека.

Кадр нашей полосы печатает в журнал пару «время последнего сэмпла → presentedTime»
(`R4: presented … Δ=…`). Это механическая задержка нашего пути в той же сборке и той же
схеме кадра, что и полосы сравнения, — единственное число, которое в R4 можно получить,
не снимая видео. PencilKit такого числа не отдаёт вовсе, поэтому разницу путей этот
инструмент не считает: он отвечает только на вопрос «не стал ли наш путь медленнее».

usage: python3 -I tools/r4_internal.py <session.log> [--csv reports/r4-internal.csv]
"""
import re
import sys

COLUMNS = ["kind", "strokes", "frames", "p50", "p95", "p99", "max", "note"]

# `R4: presented кадр 12 штрих 3 сэмплов 60 t_content=… t_presented=… Δ=33.68`
LINE = re.compile(r"R4: presented кадр (\d+) штрих (\d+) сэмплов (\d+) "
                  r"t_content=([\d.]+) t_presented=([\d.]+) Δ=(-?[\d.]+)")
NO_TIME = re.compile(r"R4: presented кадр \d+ штрих \d+ — времени нет")

# Больше секунды — это не задержка, а кадр без времени показа (`presentedTime = 0`,
# первый кадр после старта): Δ получается порядка −8·10⁷ мс.
BROKEN_MS = 1000.0


def quantile(values, percent):
    if not values:
        return 0.0
    index = min(len(values) - 1, int(percent / 100 * len(values)))
    return values[index]


def main(argv):
    if not argv or argv[0].startswith("-"):
        print("R4: нужен журнал: tools/r4_internal.py <session.log> [--csv …]", file=sys.stderr)
        return 2
    log_path = argv[0]
    csv_path = None
    if "--csv" in argv:
        csv_path = argv[argv.index("--csv") + 1]

    frames = []
    no_time = 0
    broken = 0
    with open(log_path, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            if NO_TIME.search(line):
                no_time += 1
                continue
            match = LINE.search(line)
            if not match:
                continue
            delta = float(match.group(6))
            if not -100.0 < delta < BROKEN_MS:
                broken += 1
                continue
            frames.append((int(match.group(2)), delta))

    if not frames:
        print(f"R4: в {log_path} нет строк «R4: presented» — журнал не от этой сборки",
              file=sys.stderr)
        return 1

    values = sorted(delta for _, delta in frames)
    per_stroke = {}
    for stroke, delta in frames:
        per_stroke.setdefault(stroke, []).append(delta)
    medians = sorted(sorted(v)[len(v) // 2] for v in per_stroke.values())

    rows = [
        {"kind": "frame", "strokes": len(per_stroke), "frames": len(values),
         "p50": f"{quantile(values, 50):.2f}", "p95": f"{quantile(values, 95):.2f}",
         "p99": f"{quantile(values, 99):.2f}", "max": f"{values[-1]:.2f}",
         "note": f"кадров без времени {no_time}, отброшено {broken}"},
        {"kind": "stroke", "strokes": len(medians), "frames": len(values),
         "p50": f"{quantile(medians, 50):.2f}", "p95": f"{quantile(medians, 95):.2f}",
         "p99": f"{quantile(medians, 99):.2f}", "max": f"{medians[-1]:.2f}",
         "note": "медианы штрихов, каждому штриху один голос"},
    ]
    for row in rows:
        print(f"R4: {row['kind']}: штрихов {row['strokes']}, кадров {row['frames']}, "
              f"p50 {row['p50']} / p95 {row['p95']} / p99 {row['p99']} / max {row['max']} мс "
              f"({row['note']})", file=sys.stderr)

    if csv_path:
        with open(csv_path, "w", encoding="utf-8") as handle:
            handle.write(",".join(COLUMNS) + "\n")
            for row in rows:
                handle.write(",".join(str(row.get(key, "")) for key in COLUMNS) + "\n")
        print(f"R4: записано {csv_path}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
