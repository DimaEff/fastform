#!/usr/bin/env python3
"""Ошибка предсказания касаний (F3) по живой трассе R5g.

Вход — `trace.csv` из живой ячейки: строки `вид,штрих,событие,номер,время,x,y`,
вид `a` — доставленный (coalesced) сэмпл, `p` — догадка системы (`predictedTouches`).

Что считается: для каждой предсказанной точки берётся реальный путь в тот же момент
(линейная интерполяция между соседними доставленными сэмплами штриха) и расстояние до него
в точках экрана. Плюс горизонт предсказания — насколько вперёд оно смотрит относительно
последнего доставленного сэмпла своего события, мс.

Запуск: python3 -I tools/prediction_stats.py logs/r5g-live/trace.csv [--csv reports/f3-prediction.csv]
        python3 -I tools/prediction_stats.py --selftest
Код возврата 1 — данных нет или они битые: приёмка прогона не пройдена.
"""

import csv
import math
import os
import random
import sys
import tempfile

FIELDS = 7


def fail(message):
    print(f"F3: ОШИБКА: {message}")
    sys.exit(1)


def read_trace(path):
    """Возвращает два словаря: доставленные и предсказанные точки, ключ — (ячейка, штрих).

    В каждом: список (t, x, y, событие). Номер штриха и номер события сбрасываются в каждой
    живой ячейке (`strokes.count`, `stroke.delivered`), поэтому ключ только по штриху склеивал
    штрих 1 холодной ячейки со штрихом 1 горячей: горизонт считался до конца трассы и уходил
    в −30 000 мс (живой прогон R5m 2026-12-05). Ячейка растёт, когда номер штриха падает.
    """
    actual = {}
    predicted = {}
    total = 0
    cell = 0
    last_key = (0, 0)
    with open(path, encoding="utf-8", newline="") as f:
        for row in csv.reader(f):
            if not row:
                continue
            if len(row) != FIELDS:
                fail(f"строка из {len(row)} полей, ожидалось {FIELDS}: {row[:4]}")
            kind, stroke, event, _index, t, x, y = row
            if kind not in ("a", "p"):
                fail(f"неизвестный вид точки: {kind!r}")
            try:
                item = (float(t), float(x), float(y), int(event))
                stroke = int(stroke)
                event = int(event)
            except ValueError:
                fail(f"не число в строке: {row}")
            # Внутри ячейки пара (штрих, событие) только растёт; сброс счётчиков даёт пару
            # меньше прошлой — это и есть граница ячейки (время при этом растёт всегда).
            if (stroke, event) < last_key:
                cell += 1
            last_key = (stroke, event)
            (actual if kind == "a" else predicted).setdefault((cell, stroke), []).append(item)
            total += 1
    if total == 0:
        fail("трасса пуста")
    for items in actual.values():
        items.sort()
    for items in predicted.values():
        items.sort()
    return actual, predicted


def position_at(samples, t):
    """Положение реального пути в момент `t`: интерполяция между соседними сэмплами.

    Возвращает (x, y) или None, если момент вне диапазона штриха: предсказание не на что
    положить (конец штриха).
    """
    if not samples or t < samples[0][0] or t > samples[-1][0]:
        return None
    lo, hi = 0, len(samples) - 1
    while hi - lo > 1:
        mid = (lo + hi) // 2
        if samples[mid][0] <= t:
            lo = mid
        else:
            hi = mid
    t0, x0, y0, _ = samples[lo]
    t1, x1, y1, _ = samples[hi]
    if t1 - t0 <= 0:
        return (x0, y0)
    k = (t - t0) / (t1 - t0)
    return (x0 + (x1 - x0) * k, y0 + (y1 - y0) * k)


def analyse(actual, predicted):
    """Ошибки предсказания и горизонты, в точках и миллисекундах."""
    errors = []
    horizons = []
    beyond = 0
    per_event = {}
    for stroke, guesses in predicted.items():
        samples = actual.get(stroke, [])
        last_actual_by_event = {}
        for t, _x, _y, event in samples:
            last_actual_by_event[event] = max(last_actual_by_event.get(event, -1e18), t)
        for t, x, y, event in guesses:
            per_event[(stroke, event)] = per_event.get((stroke, event), 0) + 1
            base = last_actual_by_event.get(event)
            if base is not None:
                horizons.append((t - base) * 1000)
            here = position_at(samples, t)
            if here is None:
                beyond += 1
                continue
            errors.append(math.hypot(x - here[0], y - here[1]))
    return errors, horizons, beyond, per_event


def pct(sorted_values, p):
    if not sorted_values:
        return float("nan")
    index = max(0, min(len(sorted_values) - 1, int(round(len(sorted_values) * p)) - 1))
    return sorted_values[index]


def report(errors, horizons, beyond, per_event, out):
    errors.sort()
    horizons.sort()
    share = sum(1 for e in errors if e <= 1.0) / len(errors) if errors else float("nan")
    step = (sum(per_event.values()) / len(per_event)) if per_event else float("nan")
    print(f"F3: предсказанных точек {len(errors) + beyond}, положено на путь {len(errors)}, "
          f"за концом штриха {beyond}")
    print(f"F3: ошибка p50 {pct(errors, 0.50):.2f}, p95 {pct(errors, 0.95):.2f}, "
          f"max {errors[-1] if errors else float('nan'):.2f} точки; доля ≤ 1 точки {share:.1%}")
    print(f"F3: горизонт p50 {pct(horizons, 0.50):.1f}, p95 {pct(horizons, 0.95):.1f} мс; "
          f"предсказаний на событие {step:.1f}")
    if out:
        with open(out, "w", encoding="utf-8") as f:
            f.write("метрика,значение\n")
            f.write(f"предсказанных_точек,{len(errors) + beyond}\n")
            f.write(f"положено_на_путь,{len(errors)}\n")
            f.write(f"за_концом_штриха,{beyond}\n")
            f.write(f"ошибка_p50_точки,{pct(errors, 0.50):.3f}\n")
            f.write(f"ошибка_p95_точки,{pct(errors, 0.95):.3f}\n")
            f.write(f"ошибка_max_точки,{errors[-1] if errors else float('nan'):.3f}\n")
            f.write(f"доля_не_более_1_точки,{share:.4f}\n")
            f.write(f"горизонт_p50_мс,{pct(horizons, 0.50):.2f}\n")
            f.write(f"горизонт_p95_мс,{pct(horizons, 0.95):.2f}\n")
            f.write(f"предсказаний_на_событие,{step:.2f}\n")
        print(f"F3: сводка {out}")


def selftest():
    """Синтетика: точки по прямой 1000 точ/с; предсказание ровно в будущее даёт 0,
    сдвинутое на 2 точки — 2; предсказание на 16 мс вперёд должно найтись."""
    random.seed(7)
    actual = {1: [], 2: []}
    predicted = {1: [], 2: []}
    t0 = 10.0
    for k in range(0, 400, 4):                     # доставка каждые 4 мс, 250 Гц
        t = t0 + k / 1000
        actual[1].append((t, k, 0.0, k // 4))
        actual[2].append((t, k, 0.0, k // 4))
    for k in range(0, 400, 4):                     # догадка на 4 и 8 мс вперёд
        event = k // 4
        for step in (4, 8):
            t = t0 + (k + step) / 1000
            predicted[1].append((t, k + step, 0.0, event))
            predicted[2].append((t, k + step + 2, 0.0, event))
    errors, horizons, beyond, per_event = analyse(actual, predicted)
    e1 = [e for e in errors[: len(errors) // 2]]
    e2 = [e for e in errors[len(errors) // 2:]]
    ok = True
    if max(e1) > 1e-6:
        print(f"F3: самопроверка провалена: точное предсказание дало {max(e1):.4f}")
        ok = False
    if min(abs(e - 2.0) for e in e2) > 1e-6:
        print(f"F3: самопроверка провалена: сдвиг 2 точки не найден ({e2[:3]})")
        ok = False
    if not (3.0 <= pct(sorted(horizons), 0.50) <= 9.0):
        print(f"F3: самопроверка провалена: горизонт p50 {pct(sorted(horizons), 0.5):.1f} мс")
        ok = False

    # Две «ячейки» с одинаковыми номерами штриха и события — как в живой трассе R5m, где
    # счётчики сбрасываются на каждой ячейке. Склейка по одному номеру давала горизонт
    # −30 000 мс; ключ (ячейка, штрих) обязан вернуть 4–8 мс.
    lines = []
    for base in (10.0, 100.0):
        for k in range(0, 40, 4):
            event = k // 4
            lines.append(f"a,1,{event},0,{base + k / 1000:.6f},0.0,0.0")
            for step in (4, 8):
                lines.append(f"p,1,{event},0,{base + (k + step) / 1000:.6f},0.0,0.0")
    with tempfile.NamedTemporaryFile("w", suffix=".csv", delete=False,
                                     encoding="utf-8") as handle:
        handle.write("\n".join(lines) + "\n")
        two_cells = handle.name
    actual_two, predicted_two = read_trace(two_cells)
    os.unlink(two_cells)
    _errors, horizons_two, _beyond, _per = analyse(actual_two, predicted_two)
    median_two = pct(sorted(horizons_two), 0.50)
    if not (3.0 <= median_two <= 9.0):
        print(f"F3: самопроверка провалена: две ячейки с одинаковыми номерами штрихов дали "
              f"горизонт p50 {median_two:.1f} мс")
        ok = False
    if ok:
        print("F3: самопроверка пройдена: 0 → 0, сдвиг 2 точки → 2, горизонт 4–8 мс, "
              "две ячейки с одинаковыми номерами — 4–8 мс")
    return 0 if ok else 1


def main(argv):
    if "--selftest" in argv:
        sys.exit(selftest())
    path = None
    out = None
    i = 1
    while i < len(argv):
        if argv[i] == "--csv" and i + 1 < len(argv):
            out = argv[i + 1]
            i += 2
            continue
        path = argv[i]
        i += 1
    if not path:
        fail("нужен путь к trace.csv")
    actual, predicted = read_trace(path)
    if not predicted:
        fail("в трассе нет предсказанных точек (p) — prediction не записан или перо их не дало")
    report(*analyse(actual, predicted), out)


if __name__ == "__main__":
    main(sys.argv)
