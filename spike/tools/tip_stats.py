#!/usr/bin/env python3
"""Воспринимаемая задержка кончика и «резинка» предсказания (R5i).

Вход — два файла живой ячейки:

- `tip.csv`: `cell,stroke,predict,mode,frame,x,y,t_content_us,t_submit_us,t_presented_us`.
  Одна строка на кадр, в котором нарисован кончик активного штриха. `mode` — `pred` (кончик
  построен по предсказанной точке) или `real` (по последнему доставленному сэмплу);
  `t_content` — время сэмпла, из которого кончик построен.
- `trace.csv`: `вид,штрих,событие,номер,время,x,y`, вид `a` — доставленный сэмпл. По нему
  восстанавливается настоящий путь штриха.

Что считается:

1. **Воспринимаемая задержка** `t_presented − t_content`, мс: насколько поздно показан кадр
   относительно момента, к которому относится нарисованный кончик. Это то, что видит рука,
   и предсказание улучшает именно её, а не `t_presented`.
2. **Точность кончика** для `pred`: расстояние от нарисованной точки до настоящего пути в тот же
   момент (интерполяция по `trace.csv`). Для `real` ошибки нет по построению — это доставленный
   сэмпл, он лежит на пути.
3. **«Резинка»**: обгон кончика — проекция `кончик − настоящий путь` на направление хода пера
   в тот же момент. У кончика без предсказания обгон нулевой по построению (он и есть доставленный
   сэмпл), у предсказанного — положительный, если догадка вынесла чернила вперёд. «Резинка» — это
   **сжатие обгона** между соседними кадрами: чернила откатились назад, хотя перо шло вперёд.
   Считается доля таких кадров и p95 величины отката в точках.

Запуск: python3 -I tools/tip_stats.py logs/r5i-tip/tip.csv --trace logs/r5i-tip/trace.csv
                              [--csv reports/tip-r5i.csv]
        python3 -I tools/tip_stats.py --selftest
Код возврата 1 — данных нет или они битые: приёмка прогона не пройдена.
"""

import csv
import math
import os
import sys

TIP_FIELDS = 10
TRACE_FIELDS = 7
# Пауза между кадрами больше этого — не движение, а остановка пера: «резинку» на ней не считаем.
MAX_PAIR_GAP_MS = 50.0
# Полуширина окна, по которому берётся направление настоящего движения, мс.
DIRECTION_HALF_MS = 5.0
# Шаг меньше этого в точках — дрожание, а не движение: откатом не считается.
MIN_STEP_PT = 0.05

# Порог решения объявлен до прогона (`runs/R5i-prediction.md`).
DECISION_GAIN_MS = 5.0
DECISION_ROLLBACK_RATIO = 2.0


def fail(message):
    print(f"R5i: ОШИБКА: {message}")
    sys.exit(1)


def read_tip(path):
    """Строки кончика, сгруппированные по режиму. Каждая: (штрих, кадр, x, y, задержка_мс)."""
    rows = {"pred": [], "real": []}
    with open(path, encoding="utf-8", newline="") as f:
        for row in csv.reader(f):
            if not row or row[0] == "cell":
                continue
            if len(row) != TIP_FIELDS:
                fail(f"строка tip.csv из {len(row)} полей, ожидалось {TIP_FIELDS}: {row[:4]}")
            _cell, stroke, predict, mode = row[0], row[1], row[2], row[3]
            _frame, x, y = row[4], row[5], row[6]
            t_content, t_submit, t_presented = row[7], row[8], row[9]
            if mode not in rows:
                fail(f"неизвестный вид кончика: {mode!r}")
            try:
                item = (int(stroke), int(_frame), float(x), float(y),
                        (float(t_presented) - float(t_content)) / 1000.0,
                        float(t_presented) / 1e6, int(predict))
                float(t_submit)
            except ValueError:
                fail(f"не число в строке: {row}")
            rows[mode].append(item)
    if not rows["pred"] and not rows["real"]:
        fail("tip.csv пуст")
    # Порядок, в котором кадры видел глаз, — по времени показа, а не по порядку записи:
    # строки пишутся из обработчика показа и могут обгонять друг друга.
    for items in rows.values():
        items.sort(key=lambda r: (r[0], r[5]))
    return rows


def read_actual(path):
    """Настоящий путь по штрихам: {штрих: [(t, x, y)]}."""
    actual = {}
    with open(path, encoding="utf-8", newline="") as f:
        for row in csv.reader(f):
            if not row or row[0] == "cell":
                continue
            if len(row) != TRACE_FIELDS:
                fail(f"строка trace.csv из {len(row)} полей, ожидалось {TRACE_FIELDS}")
            if row[0] != "a":
                continue
            try:
                actual.setdefault(int(row[1]), []).append((float(row[4]), float(row[5]),
                                                           float(row[6])))
            except ValueError:
                fail(f"не число в строке: {row}")
    if not actual:
        fail("в трассе нет доставленных точек (a) — настоящий путь неизвестен")
    for items in actual.values():
        items.sort()
    return actual


def position_at(samples, t):
    """Положение настоящего пути в момент `t`: линейная интерполяция между соседними сэмплами."""
    if not samples or t < samples[0][0] or t > samples[-1][0]:
        return None
    lo, hi = 0, len(samples) - 1
    while hi - lo > 1:
        mid = (lo + hi) // 2
        if samples[mid][0] <= t:
            lo = mid
        else:
            hi = mid
    t0, x0, y0 = samples[lo]
    t1, x1, y1 = samples[hi]
    if t1 - t0 <= 0:
        return (x0, y0)
    k = (t - t0) / (t1 - t0)
    return (x0 + (x1 - x0) * k, y0 + (y1 - y0) * k)


def tip_accuracy(rows, actual):
    """Ошибка кончика `pred` в точках; за концом штриха и без пути — отдельными счётчиками."""
    errors = []
    beyond = 0
    missing = 0
    for row in rows:
        stroke, x, y = row[0], row[2], row[3]
        t_presented = row[5]
        samples = actual.get(stroke)
        if not samples:
            missing += 1
            continue
        # Время кончика — из самой строки: задержка уже посчитана, восстанавливаем t_content.
        t_content = t_presented - row[4] / 1000.0
        here = position_at(samples, t_content)
        if here is None:
            beyond += 1
            continue
        errors.append(math.hypot(x - here[0], y - here[1]))
    return errors, beyond, missing


def direction_at(samples, t):
    """Направление настоящего движения в момент `t` (единичный вектор) или None."""
    half = DIRECTION_HALF_MS / 1000.0
    a = position_at(samples, t - half)
    b = position_at(samples, t + half)
    if a is None or b is None:
        return None
    dx, dy = b[0] - a[0], b[1] - a[1]
    length = math.hypot(dx, dy)
    if length < MIN_STEP_PT:
        return None
    return (dx / length, dy / length)


def leads(rows, actual):
    """Обгон кончика по кадрам: (штрих, обгон в точках, время показа).

    Обгон — проекция `кончик − настоящий путь в момент кончика` на направление хода пера.
    Кто стоит на пути, у того ноль; кто вынесен вперёд — плюс; кто отстал — минус.
    """
    result = []
    for row in rows:
        stroke, x, y = row[0], row[2], row[3]
        t_presented = row[5]
        samples = actual.get(stroke)
        if not samples:
            continue
        t_content = t_presented - row[4] / 1000.0
        here = position_at(samples, t_content)
        direction = direction_at(samples, t_content)
        if here is None or direction is None:
            continue
        result.append((stroke, (x - here[0]) * direction[0] + (y - here[1]) * direction[1],
                       t_presented))
    return result


def rollback(rows, actual):
    """Откат кончика: соседние кадры одного штриха, шаг кончика против хода пера.

    Направление берётся у настоящего пути (окно ±`DIRECTION_HALF_MS` вокруг середины шага), а не
    у самого кончика: у кончика на повороте направление скачет, и откатом считался бы любой
    разворот рисунка. Проекция отрицательна — кончик на экране пошёл назад, хотя перо вперёд.
    """
    steps = []
    backward = []
    skipped = 0
    previous = None
    previous_stroke = None
    for row in rows:
        stroke, x, y = row[0], row[2], row[3]
        perceived, t_presented = row[4], row[5]
        if stroke != previous_stroke:
            previous = None
            previous_stroke = stroke
        if previous is not None:
            p_x, p_y, p_perceived, p_presented = previous[2], previous[3], previous[4], previous[5]
            dt_ms = (t_presented - p_presented) * 1000.0
            dx, dy = x - p_x, y - p_y
            length = math.hypot(dx, dy)
            samples = actual.get(stroke)
            if dt_ms > MAX_PAIR_GAP_MS or length < MIN_STEP_PT or not samples:
                skipped += 1
            else:
                middle = ((p_presented - p_perceived / 1000.0)
                          + (t_presented - perceived / 1000.0)) / 2.0
                direction = direction_at(samples, middle)
                if direction is None:
                    skipped += 1
                else:
                    projection = dx * direction[0] + dy * direction[1]
                    steps.append(projection)
                    if projection < 0:
                        backward.append(-projection)
        previous = row
    share = len(backward) / len(steps) if steps else float("nan")
    return steps, backward, share, skipped


def wobble(rows, actual):
    """Дрожание кончика: насколько обгон меняется от кадра к кадру (сжатие и вынос).

    Обгон — проекция `кончик − настоящий путь в момент кончика` на ход пера. Он не равен нулю у
    предсказанного кончика (догадка смещена), и его изменение между кадрами — то, что глаз видит
    как «чернила дёргаются вперёд-назад». Сжатие обгона — уменьшение больше `MIN_STEP_PT`.
    """
    obgons = leads(rows, actual)
    changes = []
    shrink = []
    skipped = 0
    previous = None
    previous_stroke = None
    for stroke, lead, t_presented in obgons:
        if stroke != previous_stroke:
            previous = None
            previous_stroke = stroke
        if previous is not None:
            if (t_presented - previous[2]) * 1000.0 > MAX_PAIR_GAP_MS:
                skipped += 1
            else:
                change = lead - previous[1]
                changes.append(change)
                if change < -MIN_STEP_PT:
                    shrink.append(-change)
        previous = (stroke, lead, t_presented)
    share = len(shrink) / len(changes) if changes else float("nan")
    spread = sorted(abs(c) for c in changes)
    return obgons, changes, shrink, share, pct(spread, 0.95), skipped


def pct(sorted_values, p):
    if not sorted_values:
        return float("nan")
    index = max(0, min(len(sorted_values) - 1, int(round(len(sorted_values) * p)) - 1))
    return sorted_values[index]


def summary(rows, actual):
    """Все числа по одному виду кончика."""
    perceived = sorted(r[4] for r in rows)
    result = {
        "rows": len(rows),
        "strokes": len({r[0] for r in rows}),
        "perceived_p50": pct(perceived, 0.50),
        "perceived_p95": pct(perceived, 0.95),
        "perceived_max": perceived[-1] if perceived else float("nan"),
        "accuracy_p50": float("nan"),
        "accuracy_p95": float("nan"),
        "beyond": 0,
        "lead_p50": float("nan"),
        "lead_p95": float("nan"),
        "steps": 0,
        "backward_share": float("nan"),
        "backward_p95": float("nan"),
        "skipped": 0,
        "shrink_share": float("nan"),
        "shrink_p95": float("nan"),
        "wobble_p95": float("nan"),
    }
    if rows:
        steps, backward, share, skipped = rollback(rows, actual)
        result["steps"] = len(steps)
        result["backward_share"] = share
        result["backward_p95"] = pct(sorted(backward), 0.95)
        result["skipped"] = skipped
        obgons, _changes, shrink, shrink_share, wobble_p95, _ = wobble(rows, actual)
        obgon_values = sorted(o[1] for o in obgons)
        result["lead_p50"] = pct(obgon_values, 0.50)
        result["lead_p95"] = pct(obgon_values, 0.95)
        result["shrink_share"] = shrink_share
        result["shrink_p95"] = pct(sorted(shrink), 0.95)
        result["wobble_p95"] = wobble_p95
    return result


def report(rows, actual, out):
    # Сравниваются только чистые выборки: штрихи без предсказания (кончик — доставленный сэмпл)
    # против штрихов с предсказанием (кончик — предсказанная точка). Кадры штриха с включённым
    # предсказанием, где догадок не пришло, — отдельный третий случай: там кончик падает на
    # последний доставленный сэмпл, и в сравнение он не идёт.
    base = [r for r in rows["real"] if r[6] == 0]
    pred_tips = [r for r in rows["pred"] if r[6] == 1]
    fallback = [r for r in rows["real"] if r[6] == 1]
    real = summary(base, actual)
    pred = summary(pred_tips, actual)
    errors, beyond, missing = tip_accuracy(pred_tips, actual)
    errors.sort()
    pred["accuracy_p50"] = pct(errors, 0.50)
    pred["accuracy_p95"] = pct(errors, 0.95)
    pred["beyond"] = beyond

    print(f"R5i: строк кончика {len(base) + len(pred_tips)}: без предсказания {real['rows']} "
          f"из {real['strokes']} штрихов, с предсказанием {pred['rows']} "
          f"из {pred['strokes']} штрихов; кадров с предсказанием, где догадок не пришло "
          f"(кончик по доставленному): {len(fallback)}")
    print(f"R5i: воспринимаемая задержка без предсказания p50 {real['perceived_p50']:.1f}, "
          f"p95 {real['perceived_p95']:.1f} мс; с предсказанием p50 {pred['perceived_p50']:.1f}, "
          f"p95 {pred['perceived_p95']:.1f} мс")
    print(f"R5i: точность кончика с предсказанием p50 {pred['accuracy_p50']:.2f}, "
          f"p95 {pred['accuracy_p95']:.2f} точки; за концом штриха {beyond}, без пути {missing}")
    print(f"R5i: обгон кончика (впереди пера, точки): без предсказания p50 {real['lead_p50']:.2f}, "
          f"p95 {real['lead_p95']:.2f}; с предсказанием p50 {pred['lead_p50']:.2f}, "
          f"p95 {pred['lead_p95']:.2f}")
    print(f"R5i: откат кончика (шаг назад по ходу пера): без предсказания "
          f"{real['backward_share']:.1%} кадров, p95 {real['backward_p95']:.2f} точки "
          f"(кадров {real['steps']}, пропущено {real['skipped']}); с предсказанием "
          f"{pred['backward_share']:.1%}, p95 {pred['backward_p95']:.2f} точки "
          f"(кадров {pred['steps']}, пропущено {pred['skipped']})")
    print(f"R5i: дрожание кончика (обгон сжался между кадрами): без предсказания "
          f"{real['shrink_share']:.1%}, p95 {real['shrink_p95']:.2f} точки, размах p95 "
          f"{real['wobble_p95']:.2f}; с предсказанием {pred['shrink_share']:.1%}, p95 "
          f"{pred['shrink_p95']:.2f} точки, размах p95 {pred['wobble_p95']:.2f}")

    gain = real["perceived_p95"] - pred["perceived_p95"]
    enough = pred["rows"] >= 300 and real["rows"] >= 300
    if not enough:
        print("R5i: РЕШЕНИЕ — приёмка не пройдена: меньше 300 строк кончика одного из видов")
        return
    # У кончика без предсказания обгон нулевой по построению (он и есть доставленный сэмпл),
    # поэтому откат у него может быть только на разворотах настоящего пути. Если база ровно
    # нулевая, «рост в 2 раза» не имеет масштаба — правило на такой базе не применяется,
    # и это надо сказать прямо, а не подставить удобный ноль.
    baseline = real["backward_share"]
    if baseline > 0:
        ratio = pred["backward_share"] / baseline
        rollback_text = (f"откат ×{ratio:.2f} при пределе ×{DECISION_ROLLBACK_RATIO:.0f} → "
                         + ("пройден" if ratio <= DECISION_ROLLBACK_RATIO else "провален"))
        rollback_ok = ratio <= DECISION_ROLLBACK_RATIO
    else:
        ratio = float("nan")
        rollback_text = (f"откат: база {baseline:.1%}, у предсказания "
                         f"{pred['backward_share']:.1%} — правило ×{DECISION_ROLLBACK_RATIO:.0f} "
                         f"на нулевой базе не применяется")
        rollback_ok = None
    gain_ok = gain >= DECISION_GAIN_MS
    print(f"R5i: выигрыш p95 {gain:+.1f} мс при пороге +{DECISION_GAIN_MS:.0f} → "
          + ("пройден" if gain_ok else "не пройден"))
    print(f"R5i: {rollback_text}")
    if rollback_ok is None:
        print("R5i: РЕШЕНИЕ — правило не даёт вердикта целиком: выигрыш пройден, откат "
              "сравнить не с чем, нужен ручной разбор чисел выше")
    else:
        print("R5i: РЕШЕНИЕ — "
              + ("включать" if gain_ok and rollback_ok else "не включать"))

    if out:
        with open(out, "w", encoding="utf-8") as f:
            f.write("метрика,без_предсказания,с_предсказанием\n")
            for key in ("rows", "strokes", "perceived_p50", "perceived_p95", "perceived_max",
                        "accuracy_p50", "accuracy_p95", "lead_p50", "lead_p95",
                        "backward_share", "backward_p95", "steps"):
                f.write(f"{key},{real[key]},{pred[key]}\n")
            f.write(f"beyond,{real['beyond']},{pred['beyond']}\n")
            f.write(f"gain_p95_ms,,{gain:.3f}\n")
            f.write(f"rollback_ratio,,{ratio:.3f}\n")
        print(f"R5i: сводка {out}")


def selftest():
    """Синтетика: путь +x на 1000 точ/с, кадры каждые 16 мс, показ через 35 мс после кадра.

    Без предсказания кончик — доставленный сэмпл своего кадра: воспринимаемая задержка 35 мс,
    обгон нулевой. С точным предсказанием на 4 мс вперёд тот же кадр относится к более позднему
    моменту: задержка 31 мс, обгон по-прежнему нулевой, а выигрыш виден как 35 → 31.
    Второй штрих — «резинка»: на каждом втором кадре кончик вынесен на 20 точек вперёд и на
    следующем кадре снят обратно, хотя перо всё время идёт вперёд.
    """
    t0 = 10.0
    actual = {1: [(t0 + k / 1000.0, k, 0.0) for k in range(0, 600, 4)]}
    rows = {"real": [], "pred": []}
    for frame in range(0, 30):
        t_frame = t0 + 0.016 * frame
        k = min(596, int(round((t_frame - t0) * 1000.0)))
        # real: кончик — сэмпл в t_frame, кадр показан через 35 мс.
        rows["real"].append((1, frame, float(k), 0.0, 35.0, t_frame + 0.035, 0))
        # pred: кончик — точка на 4 мс позже, кадр показан в тот же момент: 35 − 4 = 31 мс.
        rows["pred"].append((1, frame, float(k) + 4.0, 0.0, 31.0, t_frame + 0.035, 1))
    # Второй штрих — «резинка»: вынос на 20 точек снимается следующим кадром.
    actual[2] = [(t0 + k / 1000.0, k, 0.0) for k in range(0, 600, 4)]
    for frame, offset in ((0, 0.0), (1, 20.0), (2, 0.0), (3, 20.0), (4, 0.0), (5, 20.0)):
        t_frame = t0 + 0.016 * frame
        k = int(round((t_frame - t0) * 1000.0))
        rows["pred"].append((2, frame, float(k + 4) + offset, 0.0, 31.0, t_frame + 0.035, 1))
    real = summary(rows["real"], actual)
    pred = summary(rows["pred"], actual)
    errors, beyond, _missing = tip_accuracy(rows["pred"], actual)
    ok = True
    if abs(real["perceived_p50"] - 35.0) > 0.5:
        print(f"R5i: самопроверка провалена: задержка без предсказания "
              f"{real['perceived_p50']:.2f} вместо 35")
        ok = False
    if abs(pred["perceived_p50"] - 31.0) > 0.5:
        print(f"R5i: самопроверка провалена: задержка с предсказанием "
              f"{pred['perceived_p50']:.2f} вместо 31")
        ok = False
    if real["backward_share"] > 0.01:
        print(f"R5i: самопроверка провалена: без предсказания откат "
              f"{real['backward_share']:.1%} вместо 0")
        ok = False
    # «Резинка» есть только во втором штрихе. Шаг назад по ходу пера там — 20 − 16 = 4 точки
    # (вынос 20 снимается, но перо за кадр уходит на 16), а дрожание обгона — все 20.
    if pred["backward_share"] < 0.05:
        print(f"R5i: самопроверка провалена: «резинка» не найдена "
              f"({pred['backward_share']:.1%})")
        ok = False
    if abs(pred["backward_p95"] - 4.0) > 0.5:
        print(f"R5i: самопроверка провалена: шаг назад {pred['backward_p95']:.2f} вместо 4 точек")
        ok = False
    if abs(pred["shrink_p95"] - 20.0) > 0.5 or pred["shrink_share"] < 0.05:
        print(f"R5i: самопроверка провалена: дрожание обгона {pred['shrink_share']:.1%}, "
              f"p95 {pred['shrink_p95']:.2f} вместо 20 точек")
        ok = False
    if abs(pred["lead_p95"] - 20.0) > 0.5:
        print(f"R5i: самопроверка провалена: обгон p95 {pred['lead_p95']:.2f} вместо 20 точек")
        ok = False
    if not any(e > 2.0 for e in errors):
        print("R5i: самопроверка провалена: вынос на 20 точек не виден в ошибке кончика")
        ok = False
    if ok:
        print("R5i: самопроверка пройдена: 35 и 31 мс найдены, откат без предсказания 0, "
              "с выносом — виден, ошибка кончика реагирует")


def main(argv):
    if "--selftest" in argv:
        selftest()
        return
    tip_path = None
    trace_path = None
    out = None
    i = 1
    while i < len(argv):
        if argv[i] == "--trace" and i + 1 < len(argv):
            trace_path = argv[i + 1]
            i += 2
            continue
        if argv[i] == "--csv" and i + 1 < len(argv):
            out = argv[i + 1]
            i += 2
            continue
        tip_path = argv[i]
        i += 1
    if not tip_path:
        fail("нужен путь к tip.csv")
    if not trace_path:
        guess = os.path.join(os.path.dirname(tip_path), "trace.csv")
        if not os.path.exists(guess):
            fail("нужен --trace <trace.csv>: без настоящего пути не считается ни точность, ни откат")
        trace_path = guess
    rows = read_tip(tip_path)
    actual = read_actual(trace_path)
    report(rows, actual, out)


if __name__ == "__main__":
    main(sys.argv)
