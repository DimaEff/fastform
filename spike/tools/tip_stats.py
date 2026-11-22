#!/usr/bin/env python3
"""Кончик штриха: задержка, промах, отставание и «резинка» (R5i, R5j).

Вход — два файла живой ячейки:

- `tip.csv`: `cell,stroke,predict,mode,frame,x,y,t_content_us,t_submit_us,t_presented_us`.
  Одна строка на кадр, в котором нарисован кончик активного штриха. `predict` — вид кончика:
  0 — по доставленному сэмплу (`mode=real`), 1 — по системной догадке (`mode=sys`),
  2 — по своему предсказанию (`mode=own`). `t_content` — время сэмпла, из которого построен
  кончик (у своего предсказания — момент, в который целились).
- `trace.csv`: `вид,штрих,событие,номер,время,x,y`, вид `a` — доставленный сэмпл. По нему
  восстанавливается настоящий путь штриха.

Что считается:

1. **Воспринимаемая задержка** `t_presented − t_content`, мс (R5i): насколько поздно показан кадр
   относительно момента, к которому относится нарисованный кончик. Сравнивает виды кончика между
   собой, но у своего предсказания она нулевая по построению: кончик относится к тому моменту,
   в который он целился.
2. **Промах в момент показа** (R5j, главное число): расстояние от нарисованного кончика до
   настоящего пути в `t_presented`, точки. Отвечает на вопрос «чернила там, где перо?» — а не
   «к какому моменту они относятся».
3. **Отставание в момент показа** (R5j): проекция `настоящий путь − кончик` на направление хода
   пера в `t_presented`, переведённая в мс по скорости пера. Ноль — чернила под пером, плюс —
   чернила позади.
4. **Точность догадки** (R5i): расстояние кончика до пути в `t_content` — то, насколько догадка
   угадала свой собственный момент.
5. **«Резинка»**: обгон кончика — проекция `кончик − путь` на ход пера в `t_content`; сжатие
   обгона между кадрами — чернила откатились назад, хотя перо шло вперёд. Плюс прямой шаг назад
   по ходу пера между соседними кадрами (направление — у настоящего пути, окно ±5 мс вокруг
   середины моментов кончика).

Режимы: по умолчанию — три вида кончика и правило R5j. `--r5i` — прежний разбор двух видов
и правило R5i (числа отчёта R5i воспроизводятся из его CSV именно так).

Запуск: python3 -I tools/tip_stats.py logs/r5j-tip/tip.csv --trace logs/r5j-tip/trace.csv
                              [--csv reports/tip-r5j.csv]
                              [--per-stroke reports/tip-r5j-per-stroke.csv]
        python3 -I tools/tip_stats.py logs/r5i-tip/tip.csv --r5i [--csv …]
        python3 -I tools/tip_stats.py --selftest
Код возврата 1 — данных нет или они битые: приёмка прогона не пройдена.
"""

import csv
import math
import os
import sys

TIP_FIELDS = 10
TRACE_FIELDS = 7
KINDS = {0: "real", 1: "sys", 2: "own"}
# Пауза между кадрами больше этого — не движение, а остановка пера: «резинку» на ней не считаем.
MAX_PAIR_GAP_MS = 50.0
# Полуширина окна, по которому берётся направление настоящего движения, мс.
DIRECTION_HALF_MS = 5.0
# Шаг меньше этого в точках — дрожание, а не движение: откатом не считается.
MIN_STEP_PT = 0.05
# Медленнее этого перо не «идёт», а стоит: переводить проекцию в мс по такой скорости нельзя.
MIN_SPEED_PT_S = 50.0
# Граница среза по скорости для разбора (R5j): быстрое письмо и медленное — разные режимы.
SPLIT_SPEED_PT_S = 1500.0

# Правило R5i (объявлено в runs/R5i-prediction.md).
DECISION_GAIN_MS = 5.0
DECISION_ROLLBACK_RATIO = 2.0

# Правило R5j (объявлено в runs/R5j-prediction-horizon.md).
DECISION_LAG_P95_MS = 8.0
DECISION_MISS_P95_PT = 5.0
DECISION_MISS_P50_PT = 2.0
DECISION_BACKWARD_SHARE = 0.02
DECISION_BACKWARD_P95_PT = 1.0
DECISION_MISS_RATIO = 0.5
MIN_ROWS = 300
MIN_STROKES = 10


def fail(message):
    print(f"R5j: ОШИБКА: {message}")
    sys.exit(1)


def read_tip(path, cycle3=False):
    """Строки кончика по видам. Элемент: (штрих, кадр, x, y, задержка_мс, t_presented_с, вид).

    Строка идёт в свой вид, только если вид кончика и `predict` согласованы. Остальное —
    `fallback`: штрих с предсказанием, но кадр прошёл по доставленному сэмплу (система не дала
    догадок, у своего предсказания не было горизонта). Смешивать их с чистыми видами нельзя.

    `cycle3` — проверка, что вид строки совпадает с тем, что предписал режим `real → sys → own`
    по кругу (штрих 1 — real, 2 — sys, 3 — own): строка с чужим видом уходит в `fallback`,
    а её число возвращается отдельно. Это ловит прибор, который потерял вид штриха.
    """
    rows = {"real": [], "sys": [], "own": [], "fallback": []}
    mismatched = 0
    with open(path, encoding="utf-8", newline="") as f:
        for row in csv.reader(f):
            if not row or row[0] == "cell":
                continue
            if len(row) != TIP_FIELDS:
                fail(f"строка tip.csv из {len(row)} полей, ожидалось {TIP_FIELDS}: {row[:4]}")
            stroke, frame, predict, mode = row[1], row[4], row[2], row[3]
            x, y = row[5], row[6]
            t_content, t_submit, t_presented = row[7], row[8], row[9]
            if mode not in ("real", "sys", "own", "pred"):
                fail(f"неизвестный вид кончика: {mode!r}")
            # R5i писал системную догадку как `pred`; вид тот же, имя сменилось в R5j, когда
            # рядом появился третий вид (`own`).
            if mode == "pred":
                mode = "sys"
            try:
                kind = int(predict)
                item = (int(stroke), int(frame), float(x), float(y),
                        (float(t_presented) - float(t_content)) / 1000.0,
                        float(t_presented) / 1e6, kind)
                float(t_submit)
            except ValueError:
                fail(f"не число в строке: {row}")
            if kind not in KINDS:
                fail(f"неизвестный вид кончика в predict: {kind}")
            if KINDS[kind] != mode:
                rows["fallback"].append(item)
            elif cycle3 and (item[0] - 1) % 3 != kind:
                # Штрих не того вида, какой предписал круг: прибор потерял вид штриха.
                rows["fallback"].append(item)
                mismatched += 1
            else:
                rows[mode].append(item)
    if not any(rows.values()):
        fail("tip.csv пуст")
    # Порядок, в котором кадры видел глаз, — по времени показа, а не по порядку записи:
    # строки пишутся из обработчика показа и могут обгонять друг друга.
    for items in rows.values():
        items.sort(key=lambda r: (r[0], r[5]))
    return rows, mismatched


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


def speed_at(samples, t):
    """Скорость настоящего пути в момент `t`, точки/с, или None."""
    half = DIRECTION_HALF_MS / 1000.0
    a = position_at(samples, t - half)
    b = position_at(samples, t + half)
    if a is None or b is None:
        return None
    return math.hypot(b[0] - a[0], b[1] - a[1]) / (2.0 * half)


def tip_accuracy(rows, actual):
    """Ошибка кончика в момент `t_content` (R5i); за концом штриха и без пути — счётчиками."""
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
        t_content = t_presented - row[4] / 1000.0
        here = position_at(samples, t_content)
        if here is None:
            beyond += 1
            continue
        errors.append(math.hypot(x - here[0], y - here[1]))
    return errors, beyond, missing


def miss_at_presentation(rows, actual):
    """Промах и отставание кончика в момент показа кадра (R5j).

    Промах — расстояние до настоящего пути в `t_presented`. Отставание — проекция
    `путь − кончик` на направление хода пера, в мс по скорости пера: сколько времени перо
    потратило бы, чтобы доехать до нарисованной точки. Кадры, для которых путь в этот момент
    неизвестен (показан после последнего сэмпла штриха), не считаются — их число возвращается.
    """
    misses = []
    lags = []
    beyond = 0
    missing = 0
    slow = 0
    for row in rows:
        stroke, x, y = row[0], row[2], row[3]
        t_presented = row[5]
        samples = actual.get(stroke)
        if not samples:
            missing += 1
            continue
        here = position_at(samples, t_presented)
        if here is None:
            beyond += 1
            continue
        dx, dy = here[0] - x, here[1] - y
        misses.append(math.hypot(dx, dy))
        direction = direction_at(samples, t_presented)
        speed = speed_at(samples, t_presented)
        if direction is None or speed is None or speed < MIN_SPEED_PT_S:
            slow += 1
            continue
        lags.append((dx * direction[0] + dy * direction[1]) / speed * 1000.0)
    return misses, lags, beyond, slow, missing


def miss_jitter(rows, actual):
    """Дрожание кончика в момент показа: изменение вектора промаха от кадра к кадру, точки."""
    changes = []
    previous = None
    previous_stroke = None
    for row in rows:
        stroke, x, y = row[0], row[2], row[3]
        t_presented = row[5]
        if stroke != previous_stroke:
            previous = None
            previous_stroke = stroke
        samples = actual.get(stroke)
        here = position_at(samples, t_presented) if samples else None
        if here is not None:
            vector = (x - here[0], y - here[1])
            if previous is not None and (t_presented - previous[2]) * 1000.0 <= MAX_PAIR_GAP_MS:
                changes.append(math.hypot(vector[0] - previous[0][0],
                                          vector[1] - previous[0][1]))
            previous = (vector, stroke, t_presented)
    return changes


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

    Направление берётся у настоящего пути (окно ±`DIRECTION_HALF_MS` вокруг середины моментов
    кончика), а не у самого кончика: у кончика на повороте направление скачет, и откатом
    считался бы любой разворот рисунка. Проекция отрицательна — кончик на экране пошёл назад,
    хотя перо вперёд.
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


def pct_or_zero(sorted_values, p):
    """Как `pct`, но пустая выборка — ноль: «отката не было», а не «неизвестно».

    Пустая выборка откатов означает, что ни один кадр не пошёл назад. NaN здесь сравнивался бы
    с порогом как ложь и забраковал бы идеально ровное предсказание.
    """
    return pct(sorted_values, p) if sorted_values else 0.0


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
        "miss_p50": float("nan"),
        "miss_p95": float("nan"),
        "miss_rows": 0,
        "miss_beyond": 0,
        "miss_slow": 0,
        "lag_p50": float("nan"),
        "lag_p95": float("nan"),
        "lag_rows": 0,
        "lead_p50": float("nan"),
        "lead_p95": float("nan"),
        "steps": 0,
        "backward_share": float("nan"),
        "backward_p95": float("nan"),
        "skipped": 0,
        "shrink_share": float("nan"),
        "shrink_p95": float("nan"),
        "wobble_p95": float("nan"),
        "jitter_p95": float("nan"),
    }
    if rows:
        errors, beyond, _missing = tip_accuracy(rows, actual)
        errors.sort()
        result["accuracy_p50"] = pct(errors, 0.50)
        result["accuracy_p95"] = pct(errors, 0.95)
        result["beyond"] = beyond
        misses, lags, miss_beyond, miss_slow, _ = miss_at_presentation(rows, actual)
        misses.sort()
        lags.sort()
        result["miss_p50"] = pct(misses, 0.50)
        result["miss_p95"] = pct(misses, 0.95)
        result["miss_rows"] = len(misses)
        result["miss_beyond"] = miss_beyond
        result["miss_slow"] = miss_slow
        result["lag_p50"] = pct(lags, 0.50)
        result["lag_p95"] = pct(lags, 0.95)
        result["lag_rows"] = len(lags)
        jitter = sorted(miss_jitter(rows, actual))
        result["jitter_p95"] = pct(jitter, 0.95)
        steps, backward, share, skipped = rollback(rows, actual)
        result["steps"] = len(steps)
        result["backward_share"] = share
        result["backward_p95"] = pct_or_zero(sorted(backward), 0.95)
        result["skipped"] = skipped
        obgons, _changes, shrink, shrink_share, wobble_p95, _ = wobble(rows, actual)
        obgon_values = sorted(o[1] for o in obgons)
        result["lead_p50"] = pct(obgon_values, 0.50)
        result["lead_p95"] = pct(obgon_values, 0.95)
        result["shrink_share"] = shrink_share
        result["shrink_p95"] = pct_or_zero(sorted(shrink), 0.95)
        result["wobble_p95"] = wobble_p95
    return result


def report_r5i(rows, actual, out):
    """Прежний разбор двух видов кончика и правило R5i (reports/R5i-prediction.md)."""
    base = [r for r in rows["real"] if r[6] == 0]
    pred_tips = [r for r in rows["sys"] if r[6] == 1]
    fallback = [r for r in rows["fallback"] if r[6] == 1]
    real = summary(base, actual)
    pred = summary(pred_tips, actual)

    print(f"R5i: строк кончика {len(base) + len(pred_tips)}: без предсказания {real['rows']} "
          f"из {real['strokes']} штрихов, с предсказанием {pred['rows']} "
          f"из {pred['strokes']} штрихов; кадров с предсказанием, где догадок не пришло "
          f"(кончик по доставленному): {len(fallback)}")
    print(f"R5i: воспринимаемая задержка без предсказания p50 {real['perceived_p50']:.1f}, "
          f"p95 {real['perceived_p95']:.1f} мс; с предсказанием p50 {pred['perceived_p50']:.1f}, "
          f"p95 {pred['perceived_p95']:.1f} мс")
    print(f"R5i: точность кончика с предсказанием p50 {pred['accuracy_p50']:.2f}, "
          f"p95 {pred['accuracy_p95']:.2f} точки; за концом штриха {pred['beyond']}")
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
    enough = pred["rows"] >= MIN_ROWS and real["rows"] >= MIN_ROWS
    if not enough:
        print("R5i: РЕШЕНИЕ — приёмка не пройдена: меньше 300 строк кончика одного из видов")
        return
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


def per_stroke(rows, actual):
    """Разбор R5j: медианы промаха, отставания и скорости по каждому штриху отдельно.

    Проценты по строкам взвешивают штрих его длительностью: два длинных медленных штриха дают
    столько же строк, сколько двадцать коротких быстрых. Здесь у каждого штриха вес один, и
    видно, одинаково ли виды кончика вели себя на одном и том же движении.

    Возвращает (штрихи, срезы, сводка): список словарей по штрихам, срезы по скорости
    (`скорость<1500` / `скорость≥1500`) построчно, сводку — медиану по штрихам каждого вида.
    """
    buckets = {}
    bands = {}
    for row in rows:
        stroke, x, y, kind = row[0], row[2], row[3], row[6]
        t_presented = row[5]
        samples = actual.get(stroke)
        if not samples:
            continue
        here = position_at(samples, t_presented)
        if here is None:
            continue
        dx, dy = here[0] - x, here[1] - y
        miss = math.hypot(dx, dy)
        direction = direction_at(samples, t_presented)
        speed = speed_at(samples, t_presented)
        lag = None
        if direction is not None and speed is not None and speed >= MIN_SPEED_PT_S:
            lag = (dx * direction[0] + dy * direction[1]) / speed * 1000.0
        buckets.setdefault((kind, stroke), []).append((miss, lag, speed))
        if speed is not None:
            band = "скорость<1500" if speed < SPLIT_SPEED_PT_S else "скорость≥1500"
            bands.setdefault((kind, band), []).append((miss, lag, speed))

    def line(kind, values):
        misses = sorted(v[0] for v in values)
        lags = sorted(v[1] for v in values if v[1] is not None)
        speeds = sorted(v[2] for v in values if v[2] is not None)
        return {"kind": kind, "rows": len(values),
                "miss_p50": pct(misses, 0.50), "miss_p95": pct(misses, 0.95),
                "lag_p50": pct(lags, 0.50), "speed_p50": pct(speeds, 0.50)}

    strokes = []
    for (kind, stroke), values in sorted(buckets.items()):
        entry = line(kind, values)
        entry["stroke"] = str(stroke)
        strokes.append(entry)

    aggregates = []
    for kind in sorted({s["kind"] for s in strokes}):
        of_kind = [s for s in strokes if s["kind"] == kind]
        aggregates.append({
            "kind": kind, "stroke": "сводка", "rows": len(of_kind),
            "miss_p50": pct(sorted(s["miss_p50"] for s in of_kind), 0.50),
            "miss_p95": float("nan"),
            "lag_p50": pct(sorted(s["lag_p50"] for s in of_kind), 0.50),
            "speed_p50": pct(sorted(s["speed_p50"] for s in of_kind), 0.50),
        })
    for (kind, band), values in sorted(bands.items()):
        entry = line(kind, values)
        entry["stroke"] = band
        aggregates.append(entry)
    return strokes, aggregates


def write_per_stroke(path, strokes, aggregates):
    """CSV разбора: строка на штрих, затем сводки (`штрих=сводка`) и срезы по скорости."""
    with open(path, "w", encoding="utf-8") as f:
        f.write("вид,штрих,строк,промах_p50,промах_p95,отставание_p50,скорость_p50\n")
        for row in strokes + aggregates:
            name = KINDS.get(row["kind"], str(row["kind"]))
            f.write(f"{name},{row['stroke']},{row['rows']},{row['miss_p50']:.3f},"
                    f"{row['miss_p95']:.3f},{row['lag_p50']:.3f},{row['speed_p50']:.1f}\n")


def decision_r5j(real, sys_, own):
    """Условия правила R5j. Возвращает список (текст, пройдено)."""
    return [
        (f"отставание p95 {own['lag_p95']:.1f} мс при пределе {DECISION_LAG_P95_MS:.0f}",
         own["lag_p95"] <= DECISION_LAG_P95_MS),
        (f"промах p95 {own['miss_p95']:.2f} / p50 {own['miss_p50']:.2f} точки при пределах "
         f"{DECISION_MISS_P95_PT:.0f} / {DECISION_MISS_P50_PT:.0f}",
         own["miss_p95"] <= DECISION_MISS_P95_PT and own["miss_p50"] <= DECISION_MISS_P50_PT),
        (f"шаг назад {own['backward_share']:.1%} кадров, p95 {own['backward_p95']:.2f} точки "
         f"при пределах {DECISION_BACKWARD_SHARE:.0%} / {DECISION_BACKWARD_P95_PT:.0f}",
         own["backward_share"] <= DECISION_BACKWARD_SHARE
         and own["backward_p95"] <= DECISION_BACKWARD_P95_PT),
        (f"промах p95 своего {own['miss_p95']:.2f} против системного {sys_['miss_p95']:.2f}: "
         f"не больше ×{DECISION_MISS_RATIO:.1f}",
         own["miss_p95"] <= DECISION_MISS_RATIO * sys_["miss_p95"]),
    ]


def report_r5j(rows, actual, out, per_stroke_out=None):
    species = [("real", "без предсказания"), ("sys", "системное"), ("own", "своё")]
    stats = {name: summary(rows[name], actual) for name, _ in species}
    real, sys_, own = stats["real"], stats["sys"], stats["own"]
    fallback = rows["fallback"]

    print(f"R5j: строк кончика: " + ", ".join(
        f"{label} {stats[name]['rows']} из {stats[name]['strokes']} штрихов"
        for name, label in species)
        + f"; кадров с предсказанием, но по доставленному сэмплу: {len(fallback)}")

    print("R5j: воспринимаемая задержка p50 / p95, мс: "
          + ", ".join(f"{label} {stats[name]['perceived_p50']:.1f} / "
                      f"{stats[name]['perceived_p95']:.1f}" for name, label in species)
          + " (у своего предсказания она нулевая по построению — целились в момент показа)")
    print("R5j: промах в момент показа p50 / p95, точки: "
          + ", ".join(f"{label} {stats[name]['miss_p50']:.2f} / {stats[name]['miss_p95']:.2f}"
                      for name, label in species))
    print("R5j: отставание в момент показа p50 / p95, мс: "
          + ", ".join(f"{label} {stats[name]['lag_p50']:.1f} / {stats[name]['lag_p95']:.1f}"
                      for name, label in species))
    print("R5j: кадров, где промах не измерить (путь в момент показа неизвестен / перо стоит) — "
          + ", ".join(f"{label} {stats[name]['miss_beyond']} / {stats[name]['miss_slow']}"
                      for name, label in species)
          + "; строк с промахом: " + ", ".join(f"{stats[name]['miss_rows']}"
                                               for name, _ in species))
    print("R5j: шаг назад по ходу пера (доля кадров, p95 в точках): "
          + ", ".join(f"{label} {stats[name]['backward_share']:.1%} / "
                      f"{stats[name]['backward_p95']:.2f}" for name, label in species))
    print("R5j: дрожание кончика в момент показа p95, точки; сжатие обгона (доля, p95): "
          + ", ".join(f"{label} {stats[name]['jitter_p95']:.2f}; "
                      f"{stats[name]['shrink_share']:.1%}, {stats[name]['shrink_p95']:.2f}"
                      for name, label in species))

    enough = all(stats[name]["rows"] >= MIN_ROWS and stats[name]["strokes"] >= MIN_STROKES
                 for name, _ in species)
    if not enough:
        print(f"R5j: РЕШЕНИЕ — приёмка не пройдена: меньше {MIN_ROWS} строк или "
              f"{MIN_STROKES} штрихов у одного из видов")
    else:
        conditions = decision_r5j(real, sys_, own)
        for text, ok in conditions:
            print(f"R5j: {text} → " + ("пройдено" if ok else "не пройдено"))
        print("R5j: РЕШЕНИЕ — "
              + ("включать" if all(ok for _text, ok in conditions) else "не включать")
              + " своё предсказание с длинным горизонтом")

    if per_stroke_out:
        compared = rows["real"] + rows["sys"] + rows["own"]
        strokes, aggregates = per_stroke(compared, actual)
        write_per_stroke(per_stroke_out, strokes, aggregates)
        by_kind = {row["kind"]: row for row in aggregates if row["stroke"] == "сводка"}
        print("R5j: по штрихам (медиана медиан), промах / отставание / скорость: "
              + ", ".join(f"{label} {by_kind[kind]['miss_p50']:.1f} точки / "
                          f"{by_kind[kind]['lag_p50']:.1f} мс / "
                          f"{by_kind[kind]['speed_p50']:.0f} точ/с"
                          for kind, label in ((0, "без предсказания"), (1, "системное"),
                                              (2, "своё"))
                          if kind in by_kind))
        for band in ("скорость<1500", "скорость≥1500"):
            of_band = [row for row in aggregates if row["stroke"] == band]
            if of_band:
                print(f"R5j: срез {band}: " + ", ".join(
                    f"{KINDS.get(row['kind'], row['kind'])} промах p50/p95 "
                    f"{row['miss_p50']:.1f}/{row['miss_p95']:.1f} точки, строк {row['rows']}"
                    for row in of_band))
        print(f"R5j: разбор по штрихам {per_stroke_out}")

    if out:
        with open(out, "w", encoding="utf-8") as f:
            f.write("метрика,real,sys,own\n")
            for key in ("rows", "strokes", "perceived_p50", "perceived_p95", "perceived_max",
                        "accuracy_p50", "accuracy_p95", "miss_p50", "miss_p95", "miss_rows",
                        "miss_beyond", "miss_slow", "lag_p50", "lag_p95", "lag_rows",
                        "jitter_p95", "lead_p50", "lead_p95", "backward_share", "backward_p95",
                        "steps", "shrink_share", "shrink_p95", "wobble_p95"):
                f.write(f"{key},{real[key]},{sys_[key]},{own[key]}\n")
        print(f"R5j: сводка {out}")


def selftest():
    """Синтетика: путь +x на 1000 точ/с, кадры каждые 16 мс, показ через 35 мс после кадра.

    Три вида кончика на одном движении: `real` отстаёт от пера на показанном кадре ровно на
    35 мс (35 точек), `sys` — на 31 (догадка на 4 мс вперёд), `own` целится в момент показа и
    попадает в перо (промах и отставание нулевые). Второй штрих — «резинка»: вынос на 20 точек
    снимается следующим кадром, шаг назад 4 точки, дрожание обгона 20.
    """
    t0 = 10.0
    path = [(t0 + k / 1000.0, float(k), 0.0) for k in range(0, 600, 4)]
    actual = {1: path, 2: path}
    rows = {"real": [], "sys": [], "own": [], "fallback": []}
    for frame in range(0, 30):
        t_frame = t0 + 0.016 * frame
        t_presented = t_frame + 0.035
        k = (t_frame - t0) * 1000.0
        rows["real"].append((1, frame, k, 0.0, 35.0, t_presented, 0))
        rows["sys"].append((1, frame, k + 4.0, 0.0, 31.0, t_presented, 1))
        rows["own"].append((1, frame, k + 35.0, 0.0, 0.0, t_presented, 2))
    for frame, offset in ((0, 0.0), (1, 20.0), (2, 0.0), (3, 20.0), (4, 0.0), (5, 20.0)):
        t_frame = t0 + 0.016 * frame
        k = (t_frame - t0) * 1000.0
        rows["sys"].append((2, frame, k + 4.0 + offset, 0.0, 31.0, t_frame + 0.035, 1))

    real = summary(rows["real"], actual)
    sys_ = summary(rows["sys"], actual)
    own = summary(rows["own"], actual)
    ok = True

    def check(condition, message):
        nonlocal ok
        if not condition:
            print(f"R5j: самопроверка провалена: {message}")
            ok = False

    check(abs(real["perceived_p50"] - 35.0) <= 0.5,
          f"задержка без предсказания {real['perceived_p50']:.2f} вместо 35")
    check(abs(sys_["perceived_p50"] - 31.0) <= 0.5,
          f"задержка с системным предсказанием {sys_['perceived_p50']:.2f} вместо 31")
    check(abs(own["perceived_p50"]) <= 0.5,
          f"задержка своего предсказания {own['perceived_p50']:.2f} вместо 0")
    check(abs(real["miss_p50"] - 35.0) <= 0.5,
          f"промах без предсказания {real['miss_p50']:.2f} вместо 35 точек")
    check(abs(sys_["miss_p50"] - 31.0) <= 0.5,
          f"промах системного {sys_['miss_p50']:.2f} вместо 31 точки")
    check(abs(own["miss_p50"]) <= 0.5,
          f"промах своего {own['miss_p50']:.2f} вместо 0 точек")
    check(abs(real["lag_p50"] - 35.0) <= 0.5,
          f"отставание без предсказания {real['lag_p50']:.2f} мс вместо 35")
    check(abs(sys_["lag_p50"] - 31.0) <= 0.5,
          f"отставание системного {sys_['lag_p50']:.2f} мс вместо 31")
    check(abs(own["lag_p50"]) <= 0.5,
          f"отставание своего {own['lag_p50']:.2f} мс вместо 0")
    check(real["backward_share"] <= 0.01,
          f"без предсказания откат {real['backward_share']:.1%} вместо 0")
    # «Резинка» — во втором штрихе системного вида: шаг назад 20 − 16 = 4 точки, дрожание 20.
    check(sys_["backward_share"] >= 0.05, f"«резинка» не найдена ({sys_['backward_share']:.1%})")
    check(abs(sys_["backward_p95"] - 4.0) <= 0.5,
          f"шаг назад {sys_['backward_p95']:.2f} вместо 4 точек")
    check(abs(sys_["shrink_p95"] - 20.0) <= 0.5 and sys_["shrink_share"] >= 0.05,
          f"дрожание обгона {sys_['shrink_share']:.1%}, p95 {sys_['shrink_p95']:.2f} вместо 20")
    check(abs(sys_["lead_p95"] - 20.0) <= 0.5,
          f"обгон p95 {sys_['lead_p95']:.2f} вместо 20 точек")
    # Правило: идеальное своё предсказание проходит все четыре условия.
    conditions = decision_r5j(real, sys_, own)
    check(all(passed for _text, passed in conditions),
          "правило забраковало точное предсказание: "
          + "; ".join(text for text, passed in conditions if not passed))
    # И наоборот: своё предсказание с промахом 20 точек правила не проходит.
    overshoot = {"miss_p50": 20.0, "miss_p95": 20.0, "lag_p50": 20.0, "lag_p95": 20.0,
                 "backward_share": 0.0, "backward_p95": 0.0}
    check(not all(passed for _text, passed in decision_r5j(real, sys_, overshoot)),
          "правило пропустило предсказание с промахом 20 точек")
    if ok:
        print("R5j: самопроверка пройдена: промах 35 / 31 / 0 точек, отставание 35 / 31 / 0 мс, "
              "откат без предсказания 0, «резинка» видна, правило различает точное и грубое")


def main(argv):
    if "--selftest" in argv:
        selftest()
        return
    tip_path = None
    trace_path = None
    out = None
    per_stroke_out = None
    legacy = "--r5i" in argv
    cycle3 = "--cycle3" in argv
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
        if argv[i] == "--per-stroke" and i + 1 < len(argv):
            per_stroke_out = argv[i + 1]
            i += 2
            continue
        if argv[i] in ("--r5i", "--cycle3"):
            i += 1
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
    rows, mismatched = read_tip(tip_path, cycle3=cycle3)
    if cycle3 and mismatched:
        print(f"R5j: строк с видом, не совпадающим с кругом режима (в сравнение не пошли): "
              f"{mismatched}")
    actual = read_actual(trace_path)
    if legacy:
        report_r5i(rows, actual, out)
    else:
        report_r5j(rows, actual, out, per_stroke_out)


if __name__ == "__main__":
    main(sys.argv)
