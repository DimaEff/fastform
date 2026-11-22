#!/usr/bin/env python3
"""Кончик штриха: задержка, промах, отставание и «резинка» (R5i, R5j, R5k).

Вход — два файла живой ячейки:

- `tip.csv`: `cell,stroke,predict,mode,frame,x,y,t_content_us,t_submit_us,t_presented_us`
  и (с R5k) ещё `horizon_ms,speed_pt_s,accel_pt_s2`. Одна строка на кадр, в котором нарисован
  кончик активного штриха. `predict` — вид кончика: 0 — по доставленному сэмплу (`mode=real`),
  1 — по системной догадке (`mode=sys`), 2 — по своему линейному предсказанию (`mode=own`),
  3 — по своему с ускорением (`mode=own_quad`). `t_content` — время сэмпла, из которого построен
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
   «к какому моменту они относятся». С R5k тот же промах печатается **в мс** (промах / скорость
   пера): точки без скорости не значат ничего — пять точек это 1,6 мс на 3000 точ/с и 10 мс
   на 500.
3. **Отставание в момент показа** (R5j): проекция `настоящий путь − кончик` на направление хода
   пера в `t_presented`, переведённая в мс по скорости пера. Ноль — чернила под пером, плюс —
   чернила позади.
4. **Точность догадки** (R5i): расстояние кончика до пути в `t_content` — то, насколько догадка
   угадала свой собственный момент.
5. **«Резинка»**: обгон кончика — проекция `кончик − путь` на ход пера в `t_content`; сжатие
   обгона между кадрами — чернила откатились назад, хотя перо шло вперёд. Плюс прямой шаг назад
   по ходу пера между соседними кадрами (направление — у настоящего пути, окно ±5 мс вокруг
   середины моментов кончика) — в точках (R5j) и в мс (R5k).

Режимы: по умолчанию — три вида кончика и правило R5j; `--cycle4` — четыре вида (линейное
предсказание как контроль рядом с квадратичным) и правило R5k; `--r5i` — прежний разбор двух
видов и правило R5i (числа отчёта R5i воспроизводятся из его CSV именно так).

Запуск: python3 -I tools/tip_stats.py logs/r5j-tip/tip.csv --trace logs/r5j-tip/trace.csv
                              [--csv reports/tip-r5j.csv]
                              [--per-stroke reports/tip-r5j-per-stroke.csv]
        python3 -I tools/tip_stats.py logs/r5k-tip/tip.csv --cycle4 [--csv …] [--per-stroke …]
        python3 -I tools/tip_stats.py logs/r5i-tip/tip.csv --r5i [--csv …]
        python3 -I tools/tip_stats.py --selftest
Код возврата 1 — данных нет или они битые: приёмка прогона не пройдена.
"""

import csv
import math
import os
import sys

TIP_FIELDS = (10, 13)
TRACE_FIELDS = 7
KINDS = {0: "real", 1: "sys", 2: "own", 3: "own_quad"}
MODES = ("real", "sys", "own", "own_lin", "own_quad", "pred")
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

# Правило R5k (объявлено в runs/R5k-acceleration.md): всё в мс, порог — половина кадра 60 Гц.
# Ниже этой скорости промах в мс не считается: у стоящего пера делить не на что.
MIN_MS_SPEED_PT_S = 500.0
DECISION_R5K_LAG_P50_MS = 4.0
DECISION_R5K_LAG_P95_MS = 16.0
DECISION_R5K_MISS_MS_P50 = 8.0
DECISION_R5K_MISS_MS_P95 = 16.0
DECISION_R5K_BACKWARD_MS_P95 = 8.0
DECISION_R5K_MISS_RATIO = 0.85


def fail(message):
    print(f"R5j: ОШИБКА: {message}")
    sys.exit(1)


def read_tip(path, cycle=0):
    """Строки кончика по видам. Элемент: (штрих, кадр, x, y, задержка_мс, t_presented_с, вид,
    горизонт_мс, скорость, ускорение).

    Строка идёт в свой вид, только если вид кончика и `predict` согласованы. Остальное —
    `fallback`: штрих с предсказанием, но кадр прошёл по доставленному сэмплу (система не дала
    догадок, у своего предсказания не было горизонта). Смешивать их с чистыми видами нельзя.

    `cycle` — длина круга режима (0 — не проверять, 3 — R5j, 4 — R5k): вид строки обязан совпадать
    с тем, что предписал режим (штрих 1 — real, 2 — sys, 3 — own, 4 — own_quad): строка с чужим
    видом уходит в `fallback`, а её число возвращается отдельно. Это ловит прибор, который
    потерял вид штриха.

    Последние три поля есть только в файлах R5k; в старых они `NaN`. Первые десять полей
    у R5i, R5j и R5k одинаковы, поэтому старые файлы читаются этим же кодом.
    """
    nan = float("nan")
    rows = {"real": [], "sys": [], "own": [], "own_quad": [], "fallback": []}
    mismatched = 0
    with open(path, encoding="utf-8", newline="") as f:
        for row in csv.reader(f):
            if not row or row[0] == "cell":
                continue
            if len(row) not in TIP_FIELDS:
                fail(f"строка tip.csv из {len(row)} полей, ожидалось {TIP_FIELDS}: {row[:4]}")
            stroke, frame, predict, mode = row[1], row[4], row[2], row[3]
            x, y = row[5], row[6]
            t_content, t_submit, t_presented = row[7], row[8], row[9]
            if mode not in MODES:
                fail(f"неизвестный вид кончика: {mode!r}")
            # R5i писал системную догадку как `pred`; вид тот же, имя сменилось в R5j, когда
            # рядом появился третий вид (`own`). `own_lin` — то же `own`, названное явно в R5k,
            # когда рядом встал четвёртый вид.
            if mode == "pred":
                mode = "sys"
            elif mode == "own_lin":
                mode = "own"
            try:
                kind = int(predict)
                item = (int(stroke), int(frame), float(x), float(y),
                        (float(t_presented) - float(t_content)) / 1000.0,
                        float(t_presented) / 1e6, kind,
                        float(row[10]) if len(row) > 10 else nan,
                        float(row[11]) if len(row) > 11 else nan,
                        float(row[12]) if len(row) > 12 else nan)
                float(t_submit)
            except ValueError:
                fail(f"не число в строке: {row}")
            if kind not in KINDS:
                fail(f"неизвестный вид кончика в predict: {kind}")
            if KINDS[kind] != mode:
                rows["fallback"].append(item)
            elif cycle and (item[0] - 1) % cycle != kind:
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


def accel_at(samples, t):
    """Ускорение настоящего пути в момент `t`, точки/с², или None (R5k).

    Вторая разность по трём точкам пути: `|p(t−h) − 2·p(t) + p(t+h)| / h²`. Настоящий путь
    между сэмплами линейный, поэтому это кривизна ломаной, а не «истинное» ускорение пера, —
    но сравнить записанное прибором ускорение с ней достаточно: ошибка в разы видна.
    """
    half = DIRECTION_HALF_MS / 1000.0
    a = position_at(samples, t - half)
    b = position_at(samples, t)
    c = position_at(samples, t + half)
    if a is None or b is None or c is None:
        return None
    dx = a[0] - 2.0 * b[0] + c[0]
    dy = a[1] - 2.0 * b[1] + c[1]
    return math.hypot(dx, dy) / (half * half)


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


def miss_ms(rows, actual):
    """Промах в мс: промах в точках, делённый на скорость пера в момент показа (R5k).

    Точки без скорости не значат ничего: пять точек — это 1,6 мс на 3000 точ/с и 10 мс на 500.
    Считается только там, где перо идёт быстрее `MIN_MS_SPEED_PT_S`: у стоящего пера делить
    не на что.
    """
    values = []
    for row in rows:
        stroke, x, y = row[0], row[2], row[3]
        t_presented = row[5]
        samples = actual.get(stroke)
        if not samples:
            continue
        here = position_at(samples, t_presented)
        speed = speed_at(samples, t_presented)
        if here is None or speed is None or speed < MIN_MS_SPEED_PT_S:
            continue
        values.append(math.hypot(here[0] - x, here[1] - y) / speed * 1000.0)
    return values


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


def rollback_ms(rows, actual):
    """Тот же шаг назад, но в мс хода пера (R5k): точки без скорости не сравнить с порогом.

    Доля кадров назад от этого не меняется (знак от скорости не зависит), поэтому считается
    только распределение величины шага. Пары, где перо в этот момент стоит, пропускаются.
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
            middle = ((p_presented - p_perceived / 1000.0)
                      + (t_presented - perceived / 1000.0)) / 2.0
            direction = direction_at(samples, middle) if samples else None
            speed = speed_at(samples, middle) if samples else None
            if (dt_ms > MAX_PAIR_GAP_MS or length < MIN_STEP_PT or direction is None
                    or speed is None or speed < MIN_MS_SPEED_PT_S):
                skipped += 1
            else:
                projection = (dx * direction[0] + dy * direction[1]) / speed * 1000.0
                steps.append(projection)
                if projection < 0:
                    backward.append(-projection)
        previous = row
    return steps, backward, skipped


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
        "miss_ms_p50": float("nan"),
        "miss_ms_p95": float("nan"),
        "miss_ms_rows": 0,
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
        "backward_ms_p95": float("nan"),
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
        misses_ms = sorted(miss_ms(rows, actual))
        result["miss_ms_p50"] = pct(misses_ms, 0.50)
        result["miss_ms_p95"] = pct(misses_ms, 0.95)
        result["miss_ms_rows"] = len(misses_ms)
        jitter = sorted(miss_jitter(rows, actual))
        result["jitter_p95"] = pct(jitter, 0.95)
        steps, backward, share, skipped = rollback(rows, actual)
        result["steps"] = len(steps)
        result["backward_share"] = share
        result["backward_p95"] = pct_or_zero(sorted(backward), 0.95)
        result["skipped"] = skipped
        _steps_ms, backward_ms, _skipped_ms = rollback_ms(rows, actual)
        result["backward_ms_p95"] = pct_or_zero(sorted(backward_ms), 0.95)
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


def decision_r5k(lin, quad):
    """Условия правила R5k. Возвращает список (текст, пройдено).

    Все пределы в мс: точки на разных скоростях несравнимы. Четвёртое условие — сравнение с
    линейной оценкой в этой же сессии, иначе разница руки и дня смешалась бы с разницей алгоритма.
    """
    return [
        (f"отставание p50 {quad['lag_p50']:.1f} / p95 {quad['lag_p95']:.1f} мс при пределах "
         f"{DECISION_R5K_LAG_P50_MS:.0f} / {DECISION_R5K_LAG_P95_MS:.0f}",
         quad["lag_p50"] <= DECISION_R5K_LAG_P50_MS
         and quad["lag_p95"] <= DECISION_R5K_LAG_P95_MS),
        (f"промах в мс p50 {quad['miss_ms_p50']:.1f} / p95 {quad['miss_ms_p95']:.1f} при пределах "
         f"{DECISION_R5K_MISS_MS_P50:.0f} / {DECISION_R5K_MISS_MS_P95:.0f}",
         quad["miss_ms_p50"] <= DECISION_R5K_MISS_MS_P50
         and quad["miss_ms_p95"] <= DECISION_R5K_MISS_MS_P95),
        (f"шаг назад {quad['backward_share']:.1%} кадров, p95 {quad['backward_ms_p95']:.1f} мс "
         f"при пределах {DECISION_BACKWARD_SHARE:.0%} / {DECISION_R5K_BACKWARD_MS_P95:.0f}",
         quad["backward_share"] <= DECISION_BACKWARD_SHARE
         and quad["backward_ms_p95"] <= DECISION_R5K_BACKWARD_MS_P95),
        (f"промах p95 с ускорением {quad['miss_p95']:.2f} против линейного {lin['miss_p95']:.2f} "
         f"точки: не больше ×{DECISION_R5K_MISS_RATIO:.2f}",
         quad["miss_p95"] <= DECISION_R5K_MISS_RATIO * lin["miss_p95"]),
    ]


def report_r5k(rows, actual, out, per_stroke_out=None):
    """Разбор R5k: четыре вида кончика, промах в мс, правило в мс."""
    species = [("real", "без предсказания"), ("sys", "системное"),
               ("own", "своё линейное"), ("own_quad", "своё с ускорением")]
    stats = {name: summary(rows[name], actual) for name, _ in species}
    real, sys_, lin, quad = (stats["real"], stats["sys"], stats["own"], stats["own_quad"])
    fallback = rows["fallback"]

    print(f"R5k: строк кончика: " + ", ".join(
        f"{label} {stats[name]['rows']} из {stats[name]['strokes']} штрихов"
        for name, label in species)
        + f"; кадров с предсказанием, но по доставленному сэмплу: {len(fallback)}")
    print("R5k: воспринимаемая задержка p50 / p95, мс: "
          + ", ".join(f"{label} {stats[name]['perceived_p50']:.1f} / "
                      f"{stats[name]['perceived_p95']:.1f}" for name, label in species)
          + " (у своих она нулевая по построению — целились в момент показа)")
    print("R5k: промах в момент показа p50 / p95, точки: "
          + ", ".join(f"{label} {stats[name]['miss_p50']:.2f} / {stats[name]['miss_p95']:.2f}"
                      for name, label in species))
    print("R5k: промах в мс (перо ≥ 500 точ/с) p50 / p95: "
          + ", ".join(f"{label} {stats[name]['miss_ms_p50']:.1f} / "
                      f"{stats[name]['miss_ms_p95']:.1f}" for name, label in species)
          + "; строк: " + ", ".join(f"{stats[name]['miss_ms_rows']}" for name, _ in species))
    print("R5k: отставание в момент показа p50 / p95, мс: "
          + ", ".join(f"{label} {stats[name]['lag_p50']:.1f} / {stats[name]['lag_p95']:.1f}"
                      for name, label in species))
    print("R5k: шаг назад по ходу пера (доля кадров, p95 в точках, p95 в мс): "
          + ", ".join(f"{label} {stats[name]['backward_share']:.1%} / "
                      f"{stats[name]['backward_p95']:.2f} / {stats[name]['backward_ms_p95']:.1f}"
                      for name, label in species))
    print("R5k: дрожание кончика в момент показа p95, точки; сжатие обгона (доля, p95): "
          + ", ".join(f"{label} {stats[name]['jitter_p95']:.2f}; "
                      f"{stats[name]['shrink_share']:.1%}, {stats[name]['shrink_p95']:.2f}"
                      for name, label in species))

    extra = [row for row in rows["own_quad"] if not math.isnan(row[7]) and row[7] > 0]
    if extra:
        recorded = sorted(row[8] for row in extra if not math.isnan(row[8]))
        real_speed = []
        real_accel = []
        for row in extra:
            samples = actual.get(row[0])
            if not samples:
                continue
            speed = speed_at(samples, row[5])
            if speed is not None and not math.isnan(row[8]) and row[8] > 1 and speed > 1:
                real_speed.append(row[8] / speed)
            accel = accel_at(samples, row[5])
            if accel is not None and not math.isnan(row[9]) and row[9] > 1 and accel > 1:
                real_accel.append(row[9] / accel)
        speed_ratio = pct(sorted(real_speed), 0.50)
        accel_ratio = pct(sorted(real_accel), 0.50)
        print(f"R5k: в {len(extra)} кадрах с ускорением прибор записал горизонт p50 "
              f"{pct(sorted(row[7] for row in extra), 0.50):.1f} мс, скорость p50 "
              f"{pct(recorded, 0.50):.0f} точ/с, ускорение p50 {pct(sorted(row[9] for row in extra), 0.50):.0f}"
              f" точ/с²; записанное против настоящего: скорость ×{speed_ratio:.2f}, "
              f"ускорение ×{accel_ratio:.2f} (1,00 — оценка без смещения)")
        # Ошибка первого захода R5k была именно здесь: скорость считалась на старом конце окна,
        # а ускорение выходило в разы больше настоящего. Прибор обязан предупредить о таком сам.
        if speed_ratio < 0.5 or speed_ratio > 2.0 or accel_ratio > 3.0:
            print("R5k: ВНИМАНИЕ — приборная оценка расходится с настоящим движением больше чем "
                  "вдвое/втрое: кончик этого вида считает не то, что объявлено, — числа вида "
                  "в сравнение не годятся")

    enough = all(stats[name]["rows"] >= MIN_ROWS and stats[name]["strokes"] >= MIN_STROKES
                 for name, _ in species)
    if not enough:
        print(f"R5k: РЕШЕНИЕ — приёмка не пройдена: меньше {MIN_ROWS} строк или "
              f"{MIN_STROKES} штрихов у одного из видов")
    else:
        conditions = decision_r5k(lin, quad)
        for text, ok in conditions:
            print(f"R5k: {text} → " + ("пройдено" if ok else "не пройдено"))
        print("R5k: РЕШЕНИЕ — "
              + ("включать" if all(ok for _text, ok in conditions) else "не включать")
              + " предсказание с ускорением")

    if per_stroke_out:
        compared = rows["real"] + rows["sys"] + rows["own"] + rows["own_quad"]
        strokes, aggregates = per_stroke(compared, actual)
        write_per_stroke(per_stroke_out, strokes, aggregates)
        by_kind = {row["kind"]: row for row in aggregates if row["stroke"] == "сводка"}
        print("R5k: по штрихам (медиана медиан), промах / отставание / скорость: "
              + ", ".join(f"{label} {by_kind[kind]['miss_p50']:.1f} точки / "
                          f"{by_kind[kind]['lag_p50']:.1f} мс / "
                          f"{by_kind[kind]['speed_p50']:.0f} точ/с"
                          for kind, label in ((0, "без предсказания"), (1, "системное"),
                                              (2, "своё линейное"),
                                              (3, "своё с ускорением"))
                          if kind in by_kind))
        for band in ("скорость<1500", "скорость≥1500"):
            of_band = [row for row in aggregates if row["stroke"] == band]
            if of_band:
                print(f"R5k: срез {band}: " + ", ".join(
                    f"{KINDS.get(row['kind'], row['kind'])} промах p50/p95 "
                    f"{row['miss_p50']:.1f}/{row['miss_p95']:.1f} точки, строк {row['rows']}"
                    for row in of_band))
        print(f"R5k: разбор по штрихам {per_stroke_out}")

    if out:
        with open(out, "w", encoding="utf-8") as f:
            f.write("метрика,real,sys,own_lin,own_quad\n")
            for key in ("rows", "strokes", "perceived_p50", "perceived_p95", "perceived_max",
                        "accuracy_p50", "accuracy_p95", "miss_p50", "miss_p95", "miss_rows",
                        "miss_ms_p50", "miss_ms_p95", "miss_ms_rows", "miss_beyond", "miss_slow",
                        "lag_p50", "lag_p95", "lag_rows", "jitter_p95", "lead_p50", "lead_p95",
                        "backward_share", "backward_p95", "backward_ms_p95", "steps",
                        "shrink_share", "shrink_p95", "wobble_p95"):
                f.write(f"{key},{real[key]},{sys_[key]},{lin[key]},{quad[key]}\n")
        print(f"R5k: сводка {out}")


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

    # R5k: разгон. Путь `x(t) = ½·a·t²` при a = 20 000 точ/с², сэмплы каждые 4 мс, кадры каждые
    # 16 мс, показ через 35 мс. Линейная оценка по окну 48 мс на разгоне отстаёт от пера
    # (окно видит среднюю скорость, а перо уже быстрее), квадратичная с λ = 0,5 — меньше.
    # Здесь же проверяются промах в мс, шаг назад в мс и правило R5k.
    accel_pt_s2 = 20000.0
    t_start = 20.0
    dense = [(t_start + k / 1000.0, 0.5 * accel_pt_s2 * (k / 1000.0) ** 2, 0.0)
             for k in range(0, 460, 4)]
    accelerated = {1: dense}

    def window_at(t_end):
        window = [s for s in dense if s[0] <= t_end][-12:]
        return [s for s in window if t_end - s[0] <= 0.048 + 1e-9]

    def quad_fit(window):
        """Скорость в последнем сэмпле и ускорение — тот же расчёт, что в приложении."""
        n = len(window)
        if n < 4:
            return None
        t0 = window[-1][0]
        span = max(window[-1][0] - window[0][0], 1e-4)
        ts = [(s[0] - t0) / span for s in window]
        matrix = [[n, sum(ts), sum(t * t for t in ts)],
                  [sum(ts), sum(t * t for t in ts), sum(t ** 3 for t in ts)],
                  [sum(t * t for t in ts), sum(t ** 3 for t in ts), sum(t ** 4 for t in ts)]]

        def det(m):
            return (m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                    - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                    + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]))

        base = det(matrix)
        if abs(base) < 1e-18:
            return None
        values = [s[1] for s in window]
        b = [sum(values), sum(t * v for t, v in zip(ts, values)),
             sum(t * t * v for t, v in zip(ts, values))]
        out = []
        for column in (1, 2):
            shifted = [row[:] for row in matrix]
            for r in range(3):
                shifted[r][column] = b[r]
            out.append(det(shifted) / base)
        return out[0] / span, 2 * out[1] / (span * span)

    def lin_fit(window):
        n = len(window)
        tm = sum(s[0] for s in window) / n
        xm = sum(s[1] for s in window) / n
        stt = sum((s[0] - tm) ** 2 for s in window)
        stx = sum((s[0] - tm) * (s[1] - xm) for s in window)
        return stx / stt

    rows_k = {"real": [], "sys": [], "own": [], "own_quad": [], "fallback": []}
    for frame in range(19):
        t_target = t_start + 0.1 + 0.016 * frame
        window = window_at(t_target)
        last = window[-1]
        t_presented = t_target + 0.035
        horizon = t_presented - last[0]
        v_lin = lin_fit(window)
        v_quad, a_quad = quad_fit(window)
        rows_k["own"].append((1, frame, last[1] + v_lin * horizon, 0.0,
                              (t_presented - t_target) * 1000.0, t_presented, 2,
                              horizon * 1000.0, v_lin, 0.0))
        rows_k["own_quad"].append((1, frame,
                                   last[1] + v_quad * horizon + 0.5 * 0.5 * a_quad * horizon ** 2,
                                   0.0, (t_presented - t_target) * 1000.0, t_presented, 3,
                                   horizon * 1000.0, v_quad, a_quad))

    lin_stats = summary(rows_k["own"], accelerated)
    quad_stats = summary(rows_k["own_quad"], accelerated)
    check(quad_stats["miss_p95"] < DECISION_R5K_MISS_RATIO * lin_stats["miss_p95"],
          f"на разгоне квадратичная оценка не лучше линейной по промаху p95: "
          f"{quad_stats['miss_p95']:.1f} против {lin_stats['miss_p95']:.1f} точки")
    check(quad_stats["lag_p95"] < lin_stats["lag_p95"],
          f"на разгоне квадратичная оценка не лучше линейной по отставанию p95: "
          f"{quad_stats['lag_p95']:.1f} против {lin_stats['lag_p95']:.1f} мс")
    check(quad_stats["miss_ms_rows"] > 0,
          "промах в мс не посчитался ни на одном кадре разгона")
    conditions_k = decision_r5k(lin_stats, quad_stats)
    check(all(passed for _text, passed in conditions_k),
          "правило R5k забраковало предсказание с ускорением: "
          + "; ".join(text for text, passed in conditions_k if not passed))
    check(not decision_r5k(lin_stats, lin_stats)[3][1],
          "правило R5k пропустило линейную оценку под видом квадратичной")

    if ok:
        print("R5j: самопроверка пройдена: промах 35 / 31 / 0 точек, отставание 35 / 31 / 0 мс, "
              "откат без предсказания 0, «резинка» видна, правило различает точное и грубое")
        print(f"R5k: самопроверка пройдена: на разгоне 20 000 точ/с² промах p95 "
              f"{lin_stats['miss_p95']:.1f} → {quad_stats['miss_p95']:.1f} точки, отставание p95 "
              f"{lin_stats['lag_p95']:.1f} → {quad_stats['lag_p95']:.1f} мс, правило R5k "
              f"различает две оценки")


def main(argv):
    if "--selftest" in argv:
        selftest()
        return
    tip_path = None
    trace_path = None
    out = None
    per_stroke_out = None
    legacy = "--r5i" in argv
    cycle = 4 if "--cycle4" in argv else (3 if "--cycle3" in argv else 0)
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
        if argv[i] in ("--r5i", "--cycle3", "--cycle4"):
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
    rows, mismatched = read_tip(tip_path, cycle=cycle)
    if cycle and mismatched:
        print(f"R5j: строк с видом, не совпадающим с кругом режима (в сравнение не пошли): "
              f"{mismatched}")
    actual = read_actual(trace_path)
    if legacy:
        report_r5i(rows, actual, out)
    elif cycle == 4:
        report_r5k(rows, actual, out, per_stroke_out)
    else:
        report_r5j(rows, actual, out, per_stroke_out)


if __name__ == "__main__":
    main(sys.argv)
