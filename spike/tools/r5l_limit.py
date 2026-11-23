#!/usr/bin/env python3
"""R5l: предел ускорения офлайн — на записанной сессии R5k, без устройства и человека.

Читает трассу (`trace.csv`, доставленные сэмплы) и кончик (`tip.csv`, кадры) сессии R5k и
пересчитывает точки кадров `own_quad` двумя вариантами:

- **базовый** — ровно то, что считало приложение в R5k: квадратичный МНК по окну, λ = 0,5,
  без предела. Он обязан вернуть записанные точки — это проверка прибора, без неё офлайну
  верить нечему;
- **предельный** (объявлен в `runs/R5l-acceleration-limit.md` до счёта): гистерезис `a·v < 0`
  снимает член ускорения, иначе модуль ускорения ограничен 40 000 точ/с², вес λ = 0,25.

Статистику R5l не пересчитывает: файл варианта в формате `tip.csv` разбирает `tools/tip_stats.py`
тем же кодом, что считал R5k, — иначе числа нельзя было бы сравнивать.

usage: python3 -I tools/r5l_limit.py --trace logs/r5k-tip/trace.csv --tip logs/r5k-tip/tip.csv \
           --out-tip reports/tip-r5l-variant.csv --csv reports/r5l-instrument.csv
       python3 -I tools/r5l_limit.py --selftest
"""
import csv
import math
import sys

LAMBDA_BASE = 0.5
LAMBDA_LIMIT = 0.25
ACCEL_CAP = 40_000.0
WINDOW_MAX = 12
WINDOW_SEC = 0.048
HORIZON_MIN = 0.0005
HORIZON_MAX = 0.055

# `t_content` в `tip.csv` округлён до микросекунды, горизонт — до сотой мс: суммарная ошибка
# до 5,5 мкс. Без допуска выбор «последнего сэмпла» съезжает на один сэмпл там, где округление
# ушло вниз, и точка уезжает на десятки точек (проверено: p95 промаха 24 точки вместо 0,02).
TOL_SEC = 1e-5

# Проверка прибора: базовый вариант обязан вернуть записанные точки. Остаток — округление
# `x,y` до 0,001 и горизонта до 0,01 мс; предварительная проверка дала p95 0,022, max 0,045.
CHECK_MAX_PT = 0.1
CHECK_P95_PT = 0.05
# Записанные скорость и ускорение против восстановленных: 1,00 — оценка без смещения.
CHECK_RATIO = 0.02

COLUMNS = ["вариант", "строк", "сверено", "не восстановлено", "макс_точки", "p95_точки",
           "скорость_отношение", "ускорение_отношение", "предел", "итог"]


def fail(message):
    print(f"R5l: {message}", file=sys.stderr)
    sys.exit(1)


def read_trace(path):
    """{штрих: [(t, x, y), …]} по доставленным сэмплам (`a`), по времени."""
    actual = {}
    with open(path, encoding="utf-8", newline="") as handle:
        for row in csv.reader(handle):
            if not row or row[0] == "cell" or row[0] != "a":
                continue
            try:
                actual.setdefault(int(row[1]), []).append(
                    (float(row[4]), float(row[5]), float(row[6])))
            except (ValueError, IndexError):
                fail(f"не разобрана строка трассы: {row}")
    if not actual:
        fail("в трассе нет доставленных сэмплов")
    for samples in actual.values():
        samples.sort()
    return actual


def read_tip(path):
    """Сырые строки `tip.csv` (список полей) — чтобы записать файл варианта без потерь."""
    rows = []
    with open(path, encoding="utf-8", newline="") as handle:
        for row in csv.reader(handle):
            if not row or row[0] == "cell":
                continue
            if len(row) != 13:
                fail(f"строка tip.csv из {len(row)} полей, ожидалось 13: {row[:4]}")
            rows.append(row)
    if not rows:
        fail("tip.csv пуст")
    return rows


def det(m):
    return (m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]))


def fit_quadratic(window):
    """Скорость и ускорение в самом новом сэмпле окна — тот же код, что в приложении.

    Время отсчитывается от самого нового сэмпла и нормируется на длину окна: без нормировки
    суммы четвёртой степени теряют точность в `Double`. Задача 3×3 — правилом Крамера.
    """
    n = float(len(window))
    t0 = window[-1][0]
    span = max(window[-1][0] - window[0][0], 1e-4)
    s = [0.0] * 5
    for t, _, _ in window:
        u = (t - t0) / span
        s[1] += u
        s[2] += u * u
        s[3] += u * u * u
        s[4] += u * u * u * u
    m = [[n, s[1], s[2]], [s[1], s[2], s[3]], [s[2], s[3], s[4]]]
    base = det(m)
    if abs(base) < 1e-18:
        return None
    result = []
    for axis in (1, 2):
        b = [sum(p[axis] for p in window),
             sum(((p[0] - t0) / span) * p[axis] for p in window),
             sum(((p[0] - t0) / span) ** 2 * p[axis] for p in window)]
        coefficients = []
        for column in (1, 2):
            shifted = [row[:] for row in m]
            for i in range(3):
                shifted[i][column] = b[i]
            coefficients.append(det(shifted) / base)
        result.append((coefficients[0] / span, 2.0 * coefficients[1] / (span * span)))
    # По осям: результат [((vx, ax), (vy, ay))] — ниже он раскладывается в скорость и ускорение.
    return (result[0][0], result[1][0]), (result[0][1], result[1][1])


def fit_linear(window):
    """Линейный МНК по времени — ветка приложения, когда сэмплов меньше четырёх (начало штриха)."""
    n = float(len(window))
    t_mean = sum(p[0] for p in window) / n
    x_mean = sum(p[1] for p in window) / n
    y_mean = sum(p[2] for p in window) / n
    stt = stx = sty = 0.0
    for t, x, y in window:
        dt = t - t_mean
        stt += dt * dt
        stx += dt * (x - x_mean)
        sty += dt * (y - y_mean)
    if stt <= 1e-12:
        return None
    return (stx / stt, sty / stt), (0.0, 0.0)


def window_at(samples, last):
    """Окно R5k: последние не больше 12 сэмплов не старше 48 мс от самого нового."""
    window = []
    for sample in reversed(samples[-WINDOW_MAX:]):
        if last[0] - sample[0] > WINDOW_SEC:
            break
        window.append(sample)
    window.reverse()
    return window


def predict(last, velocity, accel, horizon, lam, cap=None, hysteresis=False):
    """Точка кончика. `cap` — предел модуля ускорения; `hysteresis` — снять член ускорения,
    если оно направлено против хода пера (торможение и разворот)."""
    (vx, vy), (ax, ay) = velocity, accel
    if hysteresis and ax * vx + ay * vy < 0:
        ax = ay = 0.0
    if cap is not None:
        length = math.hypot(ax, ay)
        if length > cap:
            ax *= cap / length
            ay *= cap / length
    h2 = 0.5 * lam * horizon * horizon
    return (last[1] + vx * horizon + ax * h2,
            last[2] + vy * horizon + ay * h2,
            math.hypot(ax, ay))


def reconstruct(samples, row):
    """Окно, последний сэмпл и горизонт кадра `own_quad` по записанным полям.

    `t_content` — момент, в который целился кончик (он же `t` хвоста); `horizon_ms` — горизонт
    того же счёта, поэтому последний сэмпл лежит в `t_content − горизонт` с точностью округления.
    """
    horizon = float(row[10]) / 1000.0
    target = float(row[7]) / 1e6 - horizon
    candidates = [p for p in samples if p[0] <= target + TOL_SEC]
    if len(candidates) < 3:
        return None
    last = candidates[-1]
    window = window_at(candidates, last)
    if len(window) < 3:
        return None
    # Как в приложении: ускорение считается только по окну не короче четырёх сэмплов, иначе —
    # линейная ветка (первые кадры штриха, где окно ещё не набралось).
    if len(window) >= 4:
        fit = fit_quadratic(window)
        linear = False
    else:
        fit = fit_linear(window)
        linear = True
    if fit is None:
        return None
    return last, fit, horizon, linear


def quantile(values, percent):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(percent * len(ordered)))]


def run(trace_path, tip_path, out_tip, csv_path):
    actual = read_trace(trace_path)
    rows = read_tip(tip_path)

    residuals = []
    speed_ratios = []
    accel_ratios = []
    compared = 0
    skipped = 0
    replaced = 0
    linear_rows = []
    out_rows = []
    for row in rows:
        if row[3] != "own_quad":
            out_rows.append(row)
            continue
        stroke = int(row[1])
        samples = actual.get(stroke)
        reconstructed = reconstruct(samples, row) if samples else None
        if reconstructed is None:
            skipped += 1
            out_rows.append(row)
            continue
        last, fit, horizon, linear = reconstructed
        compared += 1
        if linear:
            linear_rows.append(int(row[4]))
        # Базовый вариант — то, что записало приложение: проверка прибора.
        base_x, base_y, _ = predict(last, fit[0], fit[1], horizon, LAMBDA_BASE)
        residuals.append(max(abs(base_x - float(row[5])), abs(base_y - float(row[6]))))
        recorded_speed = float(row[11])
        recorded_accel = float(row[12])
        speed = math.hypot(*fit[0])
        accel = math.hypot(*fit[1])
        if recorded_speed > 1 and speed > 1:
            speed_ratios.append(recorded_speed / speed)
        if recorded_accel > 1 and accel > 1:
            accel_ratios.append(recorded_accel / accel)
        # Предельный вариант — объявленный до счёта.
        if horizon <= HORIZON_MIN:
            out_rows.append(row)
            continue
        x, y, accel_eff = predict(last, fit[0], fit[1], horizon, LAMBDA_LIMIT,
                                  cap=ACCEL_CAP, hysteresis=True)
        variant = row[:]
        variant[5] = f"{x:.3f}"
        variant[6] = f"{y:.3f}"
        variant[11] = f"{speed:.1f}"
        variant[12] = f"{accel_eff:.1f}"
        out_rows.append(variant)
        replaced += 1

    if not compared:
        fail("ни один кадр own_quad не восстановлен — сверять нечего")
    worst = max(residuals)
    p95 = quantile(residuals, 0.95)
    speed_ratio = quantile(speed_ratios, 0.5) if speed_ratios else 0.0
    accel_ratio = quantile(accel_ratios, 0.5) if accel_ratios else 0.0
    ok = (worst <= CHECK_MAX_PT and p95 <= CHECK_P95_PT
          and abs(speed_ratio - 1) <= CHECK_RATIO and abs(accel_ratio - 1) <= CHECK_RATIO)
    print(f"R5l: прибор: сверено {compared} кадров, не восстановлено {skipped}, "
          f"|Δ| p95 {p95:.4f} / max {worst:.4f} точки при допуске "
          f"{CHECK_P95_PT} / {CHECK_MAX_PT}; скорость ×{speed_ratio:.4f}, "
          f"ускорение ×{accel_ratio:.4f} → " + ("пройдено" if ok else "НЕ ПРОЙДЕНО"),
          file=sys.stderr)
    if not ok:
        fail("базовый вариант не воспроизводит запись: офлайн-счёт недействителен")

    with open(out_tip, "w", encoding="utf-8", newline="") as handle:
        handle.write("cell,stroke,predict,mode,frame,x,y,t_content_us,t_submit_us,"
                     "t_presented_us,horizon_ms,speed_pt_s,accel_pt_s2\n")
        for row in out_rows:
            handle.write(",".join(row) + "\n")
    print(f"R5l: файл варианта {out_tip}: заменено {replaced} кадров own_quad из {compared}",
          file=sys.stderr)

    if csv_path:
        with open(csv_path, "w", encoding="utf-8") as handle:
            handle.write(",".join(COLUMNS) + "\n")
            handle.write(",".join([
                "базовый", str(len(rows)), str(compared), str(skipped),
                f"{worst:.4f}", f"{p95:.4f}", f"{speed_ratio:.4f}", f"{accel_ratio:.4f}",
                "λ 0,5 без предела", "пройдено" if ok else "не пройдено",
            ]) + "\n")
            handle.write(",".join([
                "предел", str(len(rows)), str(compared), str(skipped),
                "", "", "", "", "λ 0,25, 40 000 точ/с², гистерезис", f"заменено {replaced}",
            ]) + "\n")
            # Окно из трёх сэмплов — линейная ветка приложения (начало штриха): числа по ней в
            # отчёте тоже должны быть строкой CSV.
            handle.write(",".join([
                "линейная ветка", str(len(rows)), str(len(linear_rows)), "0",
                "", "", "", "", "окно 3 сэмпла, как в приложении",
                "кадры " + " ".join(str(frame) for frame in linear_rows),
            ]) + "\n")
        print(f"R5l: проверка прибора {csv_path}", file=sys.stderr)
    return 0


def check_summary(path):
    """Приёмка по N: у каждого вида не меньше 300 строк и 10 штрихов.

    `tip_stats.py` в этом случае только печатает «приёмка не пройдена» и выходит с нулём —
    `plan/52 §4` требует, чтобы приёмка падала. Проверка живёт здесь, потому что статистику
    R5l не переписывает.
    """
    with open(path, encoding="utf-8") as handle:
        rows = {row["метрика"]: row for row in csv.DictReader(handle)}
    bad = []
    for species in ("real", "sys", "own_lin", "own_quad"):
        count = int(rows["rows"][species])
        strokes = int(rows["strokes"][species])
        if count < 300 or strokes < 10:
            bad.append(f"{species}: {count} строк / {strokes} штрихов")
    if bad:
        fail("приёмка не пройдена: мало данных — " + "; ".join(bad))
    print("R5l: N приёмки: " + ", ".join(
        f"{species} {rows['rows'][species]} строк / {rows['strokes'][species]} штрихов"
        for species in ("real", "sys", "own_lin", "own_quad")), file=sys.stderr)
    return 0


def selftest(csv_path=None):
    """Синтетика: путь с разгоном и разворотом. Предел обязан быть ближе базового."""
    def path_at(t):
        # 0…0,3 с — разгон 1000 → 6000 точ/с по x; 0,3…0,6 с — резкий разворот и ход назад.
        if t <= 0.3:
            return 100.0 + 1000.0 * t + 0.5 * (5000.0 / 0.3) * t * t, 500.0
        dt = t - 0.3
        return 100.0 + 1000.0 * 0.3 + 0.5 * (5000.0 / 0.3) * 0.09 - 6000.0 * dt + 0.5 * 40000.0 * dt * dt, 500.0

    samples = [(i * 0.004, *path_at(i * 0.004)) for i in range(0, 150)]
    misses_base = []
    misses_limit = []
    hysteresis_linear = 0
    checked = 0
    for frame in range(30, 145, 4):
        last_index = frame
        last = samples[last_index]
        window = window_at(samples[:last_index + 1], last)
        if len(window) < 4:
            continue
        fit = fit_quadratic(window)
        if fit is None:
            continue
        horizon = 0.035
        bx, by, _ = predict(last, fit[0], fit[1], horizon, LAMBDA_BASE)
        lx, ly, _ = predict(last, fit[0], fit[1], horizon, LAMBDA_LIMIT,
                            cap=ACCEL_CAP, hysteresis=True)
        target = last[0] + horizon
        truth = path_at(target)
        misses_base.append(math.hypot(bx - truth[0], by - truth[1]))
        misses_limit.append(math.hypot(lx - truth[0], ly - truth[1]))
        checked += 1
        (vx, vy), (ax, ay) = fit[0], fit[1]
        if ax * vx + ay * vy < 0:
            # Гистерезис: член ускорения снят, точка — линейная.
            linear = predict(last, fit[0], (0.0, 0.0), horizon, LAMBDA_LIMIT)
            if abs(lx - linear[0]) < 1e-9 and abs(ly - linear[1]) < 1e-9:
                hysteresis_linear += 1
    if checked < 20:
        fail(f"самопроверка: мало кадров ({checked})")
    base_p95 = quantile(misses_base, 0.95)
    limit_p95 = quantile(misses_limit, 0.95)
    print(f"R5l: самопроверка: кадров {checked}, промах p95 базовый {base_p95:.2f} / "
          f"предельный {limit_p95:.2f} точки, гистерезис сработал {hysteresis_linear} раз",
          file=sys.stderr)
    if not hysteresis_linear:
        fail("самопроверка: гистерезис ни разу не сработал на развороте")
    if limit_p95 >= base_p95:
        fail(f"самопроверка: предел не ближе базового ({limit_p95:.2f} ≥ {base_p95:.2f})")
    if csv_path:
        with open(csv_path, "w", encoding="utf-8") as handle:
            handle.write("кадров,промах_p95_базовый,промах_p95_предельный,"
                         "гистерезис_срабатываний,итог\n")
            handle.write(f"{checked},{base_p95:.2f},{limit_p95:.2f},"
                         f"{hysteresis_linear},пройдена\n")
        print(f"R5l: самопроверка {csv_path}", file=sys.stderr)
    print("R5l: самопроверка пройдена", file=sys.stderr)
    return 0


def main(argv):
    if "--selftest" in argv:
        csv_path = None
        if "--csv" in argv:
            index = argv.index("--csv")
            if index + 1 >= len(argv):
                fail("нужен путь: --csv reports/r5l-selftest.csv")
            csv_path = argv[index + 1]
        return selftest(csv_path)
    if "--check-summary" in argv:
        index = argv.index("--check-summary")
        if index + 1 >= len(argv):
            fail("нужен путь: --check-summary reports/tip-r5l.csv")
        return check_summary(argv[index + 1])
    args = {"--trace": None, "--tip": None, "--out-tip": None, "--csv": None}
    i = 0
    while i < len(argv):
        if argv[i] in args and i + 1 < len(argv):
            args[argv[i]] = argv[i + 1]
            i += 2
        else:
            fail(f"непонятный аргумент: {argv[i]}")
    if not args["--trace"] or not args["--tip"] or not args["--out-tip"]:
        fail("нужны --trace, --tip и --out-tip")
    return run(args["--trace"], args["--tip"], args["--out-tip"], args["--csv"])


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
