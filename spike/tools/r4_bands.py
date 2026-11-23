#!/usr/bin/env python3
"""R4: разница задержки чернил PencilKit и нашей канвы по видео — две полосы.

Метод тот же, что в R6 (`tools/ink_lag.py`, разбор клипа): перо ведёт, конец чернил отстаёт,

    задержка = зазор между кончиком пера и концом чернил / скорость пера

но снят он сверху и сразу с двух полос экрана: в одной полосе наша канва, в другой `PKCanvasView`.
Полоса штриха известна по его же строкам, поэтому на клип прибор считает два числа: медиану зазора
верхней и нижней полосы. Экран находится по пурпурной рамке — её рисует приложение в режиме R4.

Систематика «перо закрывает конец линии» и ракурс полосы вычитаются обменом полос между клипами:

    ΔA = зазор низа − зазор верха (клип A: верх — наши, низ — PencilKit)
    ΔB = то же в обратном порядке (клип B: верх — PencilKit, низ — наши)
    L_pencil − L_ours = (ΔA − ΔB) / 2

Контроль: клип C — наши сверху с заведомой задержкой 16,7 мс, PencilKit снизу; тогда `ΔA − ΔC`
обязано быть 16,7 мс, иначе приёмка не проходит (стоп-условие run-файла).

Клип D — «из дампа»: реплей без человека. Пера в кадре нет, зазора нет; прибор считает по нему
только штрихи и ритм прироста чернил (проверка, что реплей идёт в ритме кадра).

Запуск (приёмка):

    python3 -I tools/r4_bands.py --a media/r4/a.MOV --control media/r4/c.MOV \\
            --b media/r4/b.MOV --inject media/r4/d.MOV --csv reports/r4-bands.csv

Самопроверка на синтетике (без устройства и без человека):

    python3 -I tools/r4_bands.py --selftest

Код возврата: 0 — приёмка пройдена; 1 — нет (меньше штрихов, контроль не восстановлен);
2 — видео не прочитано или разбор не удался.

Пороги по цвету скопированы из `tools/ink_lag.py` (R6): те же чернила (0, 0.85, 1), то же перо,
та же пурпурная рамка. Импортировать нельзя: `python3 -I` не кладёт каталог скрипта в `sys.path`.
"""

import argparse
import io
import os
import random
import shutil
import subprocess
import sys
import tempfile

# Пороги по каналам, 0…255 — те же, что в инструменте R6.
INK_R_MAX = 95
INK_GB_MIN = 145
PEN_MIN = 165
MAGENTA_R_MIN, MAGENTA_G_MAX, MAGENTA_B_MIN = 110, 95, 110

ONE = b"\x01"


def _table(lo, hi):
    """Таблица для bytes.translate: 1 там, где значение в диапазоне, иначе 0."""
    return bytes(1 if lo <= v <= hi else 0 for v in range(256))


T_INK_R = _table(0, INK_R_MAX)
T_INK_GB = _table(INK_GB_MIN, 255)
T_PEN = _table(PEN_MIN, 255)


# ---------------------------------------------------------------- ввод кадров

def ffprobe_size(path):
    proc = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
         "stream=width,height", "-of", "csv=p=0", path],
        capture_output=True, check=False)
    text = proc.stdout.decode().strip()
    if proc.returncode != 0 or "," not in text:
        raise RuntimeError(f"ffprobe не прочитал {path}: {proc.stderr.decode()[:200]}")
    width, height = text.split(",")[:2]
    return int(width), int(height)


def ppm_header(stream):
    if stream.readline().strip() != b"P6":
        raise RuntimeError("ffmpeg отдал не PPM")
    line = stream.readline()
    while line.startswith(b"#"):
        line = stream.readline()
    width, height = (int(v) for v in line.split())
    stream.readline()
    return width, height


def ppm_frames(stream):
    while True:
        magic = stream.readline()
        if not magic:
            return
        if magic.strip() != b"P6":
            raise RuntimeError("ffmpeg отдал не PPM")
        line = stream.readline()
        while line.startswith(b"#"):
            line = stream.readline()
        width, height = (int(v) for v in line.split())
        stream.readline()
        data = stream.read(width * height * 3)
        if len(data) < width * height * 3:
            return
        yield width, height, data


def probe_frame(path, at_seconds=1.0):
    cmd = ["ffmpeg", "-v", "error", "-ss", str(at_seconds), "-i", path,
           "-frames:v", "1", "-f", "image2pipe", "-pix_fmt", "rgb24",
           "-vcodec", "ppm", "-"]
    proc = subprocess.run(cmd, capture_output=True, check=False)
    if proc.returncode != 0 or not proc.stdout:
        raise RuntimeError(f"ffmpeg не отдал кадр {at_seconds:.2f} с из {path}: "
                           f"{proc.stderr.decode()[:300]}")
    stream = io.BytesIO(proc.stdout)
    width, height = ppm_header(stream)
    data = stream.read(width * height * 3)
    return width, height, data


# ---------------------------------------------------------------- разбор кадра

def find_screen(data, width, height):
    """Прямоугольник пурпурной рамки: min/max по её пикселям. None — рамки нет."""
    x0, y0, x1, y1 = width, height, -1, -1
    red, green, blue = data[0::3], data[1::3], data[2::3]
    for i in range(width * height):
        if (red[i] >= MAGENTA_R_MIN and green[i] <= MAGENTA_G_MAX
                and blue[i] >= MAGENTA_B_MIN):
            y, x = divmod(i, width)
            if x < x0:
                x0 = x
            if x > x1:
                x1 = x
            if y < y0:
                y0 = y
            if y > y1:
                y1 = y
    if x1 < 0:
        return None
    return x0, y0, x1, y1


def ink_mask(data):
    """Маска чернил как целое число бит на пиксель — битовые И работают на C-скорости."""
    r, g, b = data[0::3], data[1::3], data[2::3]
    return (int.from_bytes(r.translate(T_INK_R), "big")
            & int.from_bytes(g.translate(T_INK_GB), "big")
            & int.from_bytes(b.translate(T_INK_GB), "big"))


def pen_mask(data):
    r, g, b = data[0::3], data[1::3], data[2::3]
    return (int.from_bytes(r.translate(T_PEN), "big")
            & int.from_bytes(g.translate(T_PEN), "big")
            & int.from_bytes(b.translate(T_PEN), "big"))


def run_extremes(mask, width, height, min_run, max_run):
    """Крайние x по всем достаточно длинным и не слишком длинным прогонам маски.

    Длинный прогон — это рука или предмет на столе, а не перо: у пера прогон в строке — его
    ширина. `min_run` отбрасывает шум сенсора.
    """
    lo = hi = None
    for y in range(height):
        row = mask[y * width:(y + 1) * width]
        i = row.find(ONE)
        while i >= 0:
            j = row.find(b"\x00", i)
            if j < 0:
                j = width
            length = j - i
            if min_run <= length <= max_run:
                if lo is None or i < lo:
                    lo = i
                if hi is None or j - 1 > hi:
                    hi = j - 1
            i = row.find(ONE, j)
    return lo, hi


def row_extents(mask, width, height, min_run):
    """(первый, последний) столбец с маской в каждой строке или None — как в `ink_lag.py`."""
    rows = []
    for y in range(height):
        row = mask[y * width:(y + 1) * width]
        first = last = None
        i = row.find(ONE)
        while i >= 0:
            j = row.find(b"\x00", i)
            if j < 0:
                j = width
            if j - i >= min_run:
                if first is None:
                    first = i
                last = j - 1
            i = row.find(ONE, j)
        rows.append(None if first is None else (first, last))
    return rows


# ---------------------------------------------------------------- разбор клипа

def analyse_clip(path, args, verbose=True):
    """Две полосы клипа: штрихи по каждой полосе, зазор по кадрам, медианы.

    Возвращает {"path", "frames", "bands": {"top": [...], "bottom": [...]}}, где полоса — список
    пригодных штрихов {"lag", "samples", "speed", "direction"}, плюс "<band>_total" — сколько
    штрихов найдено всего (в клипе D перо не нужно, но штрихи посчитать надо).
    """
    width, height = ffprobe_size(path)
    probe_w, probe_h, probe = probe_frame(path, args.probe_at)
    screen = find_screen(probe, probe_w, probe_h)
    if screen is None:
        raise RuntimeError(f"{path}: пурпурной рамки нет — экран в кадре не найден")
    sx0, sy0, sx1, sy1 = screen
    kx, ky = width / probe_w, height / probe_h
    crop_x, crop_y = int(sx0 * kx), int(sy0 * ky)
    crop_w = int((sx1 - sx0 + 1) * kx) & ~1
    crop_h = int((sy1 - sy0 + 1) * ky) & ~1
    out_w = min(args.scale, crop_w) & ~1
    vf = f"crop={crop_w}:{crop_h}:{crop_x}:{crop_y}"
    if out_w < crop_w:
        vf += f",scale={out_w}:-2"

    cmd = ["ffmpeg", "-v", "error", "-i", path, "-vf", vf, "-fps_mode", "passthrough",
           "-f", "image2pipe", "-pix_fmt", "rgb24", "-vcodec", "ppm", "-"]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    print(f"R4: {path}", file=sys.stderr if verbose else io.StringIO())
    merge = int(args.merge * args.fps)
    bands = ("top", "bottom")
    state = {}
    frames_total = 0
    n = 0
    for fw, fh, data in ppm_frames(proc.stdout):
        if fw * fh != n:
            n = fw * fh
            mid = fh // 2
            state = {}
            for band in bands:
                a = 0 if band == "top" else mid * fw
                b = mid * fw if band == "top" else n
                height_band = mid if band == "top" else fh - mid
                # Окно поиска пера и конца чернил — вокруг линии полосы: рука и вещи со стола
                # остаются за окном, перо и чернила всегда у линии.
                half = int(height_band * args.pen_window)
                lo_row = max(0, height_band // 2 - half)
                hi_row = min(height_band, height_band // 2 + half)
                state[band] = {
                    "a": a, "b": b, "w": fw, "h": height_band, "lo": lo_row, "hi": hi_row,
                    "full": (1 << (8 * (b - a))) - 1,
                    "last": 0, "count": 0, "base": 0,
                    "cur": None, "strokes": [], "last_active": -10 ** 9,
                }
            if verbose:
                print(f"R4: кадр {width}×{height}, экран {crop_x},{crop_y} {crop_w}×{crop_h}, "
                      f"рабочий {fw}×{fh}", file=sys.stderr)

        ink_int = ink_mask(data)
        pen = pen_mask(data).to_bytes(n, "big")
        ink = ink_int.to_bytes(n, "big")
        for band in bands:
            st = state[band]
            a, b = st["a"], st["b"]
            rows_bytes = ink[a:b]
            ink_int_band = int.from_bytes(rows_bytes, "big")
            count = rows_bytes.count(ONE)
            grown = count - st["count"]
            active = grown >= args.min_new
            lo_row, hi_row = st["lo"], st["hi"]
            tip_lo, tip_hi = run_extremes(pen[a + lo_row * fw:a + hi_row * fw], fw,
                                          hi_row - lo_row, args.min_run, args.max_run)
            new_lo = new_hi = None
            if active:
                if st["cur"] is None:
                    # Новый штрих начинается по приросту чернил, а не по длинной полосе: в
                    # первых кадрах штриха от всей линии виден только узкий язычок в 2 точки,
                    # ни одна строка ещё не даёт длинного пробега. База — чернила последнего
                    # кадра простоя, то есть всё, что было до штриха (приложение очищает полосы
                    # между штрихами). Дальше `base` не меняется: ищем не прирост за кадр, а
                    # весь штрих целиком — его правый край и есть конец чернил.
                    st["base"] = st["last"]
                    st["cur"] = []
                    st["last_active"] = frames_total
                # Перо закрывает чернила только под собой и только в этом кадре: след пера,
                # накопленный за штрих, накрыл бы ровно ту область, где растут чернила.
                pen_band = int.from_bytes(pen[a:b], "big")
                added = ink_int_band & ~st["base"] & ~pen_band & st["full"]
                added_rows = added.to_bytes(b - a, "big")[lo_row * fw:hi_row * fw]
                rows = row_extents(added_rows, fw, hi_row - lo_row, args.min_run_ink)
                new_lo = min((r[0] for r in rows if r), default=None)
                new_hi = max((r[1] for r in rows if r), default=None)
            if active and new_lo is not None:
                st["cur"].append({"i": frames_total, "new_lo": new_lo, "new_hi": new_hi,
                                  "tip_lo": tip_lo, "tip_hi": tip_hi})
                st["last_active"] = frames_total
            elif st["cur"] is not None and frames_total - st["last_active"] > merge:
                # Пустой штрих (прирост был, а длинного пробега так и не появилось) — это
                # помеха в маске, а не штрих: не считаем его нигде.
                if st["cur"]:
                    st["strokes"].append(st["cur"])
                st["cur"] = None
            if st["cur"] is None and not active:
                st["base"] = st["last"]
            st["last"] = ink_int_band
            st["count"] = count
        frames_total += 1
        if verbose and frames_total % 1000 == 0:
            print(f"R4:   кадров {frames_total}, штрихов "
                  f"{sum(len(state[band]['strokes']) for band in bands)}", file=sys.stderr)
    for band in bands:
        if state.get(band) and state[band]["cur"]:
            state[band]["strokes"].append(state[band]["cur"])
    proc.stdout.close()
    err = proc.stderr.read().decode()[:300]
    proc.wait()
    if err and verbose:
        print(f"R4: ffmpeg: {err}", file=sys.stderr)

    result = {"path": path, "frames": frames_total, "bands": {}, "step": {}}
    for band in bands:
        strokes = state[band]["strokes"] if state else []
        result["bands"][band] = [m for m in (stroke_metrics(s, args) for s in strokes)
                                 if m is not None]
        result["bands"][band + "_total"] = len(strokes)
        result["step"][band] = growth_step(strokes)
    return result


def growth_step(strokes):
    """Шаги между кадрами прироста чернил, кадры."""
    steps = []
    prev = None
    for frames_in_stroke in strokes:
        for record in frames_in_stroke:
            if prev is not None:
                steps.append(record["i"] - prev)
            prev = record["i"]
    steps.sort()
    return steps[len(steps) // 2] if steps else None


def stroke_metrics(frames, args):
    """Зазор одного штриха: направление по концу чернил, зазор к кончику пера.

    Направление берётся по концу чернил, а не по перу: чернила видны в каждом кадре штриха,
    перо — нет, и один сбой маски не должен разворачивать знак всего штриха.
    """
    ends = [f for f in frames if f["new_hi"] is not None]
    if len(ends) < max(2, args.min_samples // 4):
        return None
    direction = 1 if ends[-1]["new_hi"] >= ends[0]["new_hi"] else -1
    with_tip = []
    for f in frames:
        tip = f["tip_hi"] if direction > 0 else f["tip_lo"]
        if tip is None:
            continue
        with_tip.append((f["i"], tip, f["new_hi"] if direction > 0 else f["new_lo"]))
    if len(with_tip) < args.min_samples:
        return None
    window = max(2, min(args.window, len(with_tip) // 4))
    speeds = []
    lags = []
    frame_ms = 1000.0 / args.fps
    for k, (_, tip, end) in enumerate(with_tip):
        lo = max(0, k - window)
        hi = min(len(with_tip) - 1, k + window)
        if hi == lo:
            continue
        speed = (with_tip[hi][1] - with_tip[lo][1]) / ((hi - lo) / args.fps)
        speeds.append(speed)
        if abs(speed) < args.min_speed or end is None:
            continue
        gap = (tip - end) * direction
        # Рука или вещь далеко от конца чернил — это не перо, а мусор в маске.
        if abs(gap) > args.max_gap_px:
            continue
        lag = gap / abs(speed) * 1000.0
        # Отрицательный зазор глубже двух кадров — сбой маски, а не замер.
        if lag < -2 * frame_ms:
            continue
        lags.append(lag)
    if len(lags) < args.min_samples:
        return None
    lags.sort()
    speeds.sort()
    return {"samples": len(lags), "frames": len(frames),
            "speed": speeds[len(speeds) // 2] if speeds else 0.0,
            "lag": lags[len(lags) // 2], "direction": direction}


def band_summary(strokes):
    """p50/p95 по штрихам полосы: каждому штриху один голос (его медиана)."""
    values = sorted(s["lag"] for s in strokes)
    if not values:
        return None
    speeds = sorted(s["speed"] for s in strokes)
    return {
        "strokes": len(values), "frames": sum(s["samples"] for s in strokes),
        "speed": speeds[len(speeds) // 2],
        "p50": values[len(values) // 2],
        "p95": values[min(len(values) - 1, int(round(0.95 * (len(values) - 1))))],
        "values": values,
    }


def clip_delta(info):
    """Δ = медиана низа − медиана верха; None, если полосы не набрали штрихов."""
    top = band_summary(info["bands"]["top"])
    bottom = band_summary(info["bands"]["bottom"])
    if not top or not bottom:
        return None, top, bottom
    return bottom["p50"] - top["p50"], top, bottom


# ---------------------------------------------------------------- самопроверка

def build_synthetic(directory, name, top, bottom, fps=240, width=320, height=180,
                    strokes_per_band=3, only=None):
    """Синтетический клип: две полосы, известные задержки (мс) на каждую.

    Рисуется без камеры: чернила — бирюзовая полоса до `ink_end`, перо — белый столбик
    с кончиком в `pen_x`. Столбик стоит почти вертикально: так его держат при съёмке
    (корпус от себя, а не вдоль штриха) — иначе корпус закрыл бы конец чернил целиком.
    """
    ink = bytes((0, 217, 255))
    pen = bytes((255, 255, 255))
    bg = bytes((18, 18, 23))
    magenta = bytes((217, 38, 217))
    base = bytearray(bg * (width * height))

    def fill(canvas, x0, y0, x1, y1, colour):
        x0 = max(0, int(x0))
        y0 = max(0, int(y0))
        x1 = min(width, int(x1))
        y1 = min(height, int(y1))
        if x1 <= x0 or y1 <= y0:
            return
        row = colour * (x1 - x0)
        for y in range(y0, y1):
            start = (y * width + x0) * 3
            canvas[start:start + len(row)] = row

    border = 4
    fill(base, 0, 0, width, border, magenta)
    fill(base, 0, height - border, width, height, magenta)
    fill(base, 0, 0, border, height, magenta)
    fill(base, width - border, 0, width, height, magenta)

    lines = {"top": height * 0.25, "bottom": height * 0.75}
    schemes = {"top": top, "bottom": bottom}
    if only:
        schemes = {only: schemes[only]}
    speed = 480.0                       # px/s: прирост 2 px/кадр × 8 px = 16 px при пороге 12
    x_start = width * 0.20
    x_end = width * 0.80
    travel = (x_end - x_start) / speed  # с
    pause = 0.20
    path = os.path.join(directory, name)
    os.makedirs(path, exist_ok=True)
    frames = []
    for band in ("top", "bottom"):
        if band not in schemes:
            continue
        _, latency_ms = schemes[band]
        y = int(lines[band])
        frames_in_pause = int(pause * fps)
        frames_in_travel = int(round(travel * fps))
        for _ in range(strokes_per_band):
            frames.extend([bytes(base)] * frames_in_pause)
            for k in range(frames_in_travel):
                canvas = bytearray(base)
                pen_x = x_start + speed * (k / fps)
                ink_end = pen_x - latency_ms / 1000.0 * speed
                fill(canvas, x_start, y - 4, ink_end, y + 4, ink)
                if k > 0:
                    fill(canvas, pen_x - 3, y - 30, pen_x + 3, y + 1, pen)
                frames.append(bytes(canvas))
            frames.extend([bytes(base)] * frames_in_pause)
    for k, frame in enumerate(frames):
        with open(os.path.join(path, f"{k:04d}.ppm"), "wb") as handle:
            handle.write(f"P6\n{width} {height}\n255\n".encode())
            handle.write(frame)
    video = os.path.join(directory, name + ".MOV")
    proc = subprocess.run(
        ["ffmpeg", "-v", "error", "-framerate", str(fps), "-i",
         os.path.join(path, "%04d.ppm"), "-c:v", "libx264", "-crf", "18",
         "-pix_fmt", "yuv420p", video], capture_output=True, check=False)
    shutil.rmtree(path, ignore_errors=True)
    if proc.returncode != 0:
        raise RuntimeError(f"синтетика не закодировалась: {proc.stderr.decode()[:300]}")
    return video


def selftest(argv):
    args = parse_args(list(argv) + ["--selftest"])
    rows = []
    directory = tempfile.mkdtemp(prefix="r4-selftest-")
    try:
        print("R4: самопроверка на синтетике (известные задержки 33,3 и 50,0 мс)", file=sys.stderr)
        a = build_synthetic(directory, "a", ("ours", 33.3), ("pencil", 50.0))
        b = build_synthetic(directory, "b", ("pencil", 50.0), ("ours", 33.3))
        c = build_synthetic(directory, "c", ("ours", 50.0), ("pencil", 50.0))
        d = build_synthetic(directory, "d", ("ours", 33.3), ("pencil", 50.0), only="top")
        args.min_strokes = 2
        infos = {}
        for name, path in (("A", a), ("B", b), ("C", c), ("D", d)):
            infos[name] = analyse_clip(path, args, verbose=False)
        deltas = {}
        for name in ("A", "B", "C"):
            delta, top, bottom = clip_delta(infos[name])
            if delta is None or not top or not bottom:
                print(f"R4: самопроверка ПРОВАЛЕНА: клип {name} не набрал штрихов "
                      f"(верх {top['strokes'] if top else 0}, "
                      f"низ {bottom['strokes'] if bottom else 0})")
                return 1
            deltas[name] = delta
            for band, summary in (("top", top), ("bottom", bottom)):
                rows.append({"kind": "band", "clip": name, "band": band,
                             "strokes": summary["strokes"], "frames": summary["frames"],
                             "speed_px_s": f"{summary['speed']:.1f}",
                             "lag_p50": f"{summary['p50']:.2f}",
                             "lag_p95": f"{summary['p95']:.2f}",
                             "note": "синтетика, самопроверка"})
            rows.append({"kind": "delta", "clip": name, "band": "bottom-top",
                         "lag_p50": f"{delta:+.2f}", "note": "синтетика, самопроверка"})
            print(f"R4:   {name}: верх {top['p50']:.1f} мс ({top['strokes']} штр.), "
                  f"низ {bottom['p50']:.1f} мс ({bottom['strokes']} штр.), "
                  f"Δ {delta:+.1f} мс", file=sys.stderr)
        path_estimate = (deltas["A"] - deltas["B"]) / 2
        control = deltas["A"] - deltas["C"]
        expected_path = 50.0 - 33.3
        ok = abs(path_estimate - expected_path) <= 4.0 and abs(control - 16.7) <= 4.0
        rows.append({"kind": "path", "clip": "A,B", "lag_p50": f"{path_estimate:+.2f}",
                     "note": f"известные {expected_path:+.1f}, допуск 4,0"})
        rows.append({"kind": "control", "clip": "A,C", "lag_p50": f"{control:+.2f}",
                     "note": "известные +16,7, допуск 4,0"})
        print(f"R4: самопроверка: разница путей {path_estimate:+.1f} мс при известных "
              f"{expected_path:+.1f}; контроль {control:+.1f} при 16,7 — "
              f"{'пройдена' if ok else 'ПРОВАЛЕНА'}")
        if args.csv:
            csv_rows(rows, args.csv)
            print(f"R4: самопроверка записана: {args.csv}", file=sys.stderr)
        return 0 if ok else 1
    finally:
        shutil.rmtree(directory, ignore_errors=True)


# ---------------------------------------------------------------- вывод

def parse_args(argv):
    parser = argparse.ArgumentParser(
        description="R4: разница задержки чернил PencilKit и нашей канвы по видео (две полосы)")
    parser.add_argument("--a", help="клип A: верх — наши, низ — PencilKit")
    parser.add_argument("--b", help="клип B: верх — PencilKit, низ — наши")
    parser.add_argument("--control", help="клип C: верх — наши с задержкой 16,7 мс, низ — PencilKit")
    parser.add_argument("--inject", help="клип D: реплей без человека (только штрихи)")
    parser.add_argument("--inject-band", choices=("top", "bottom"), default="top",
                        help="полоса нашей канвы в клипе D")
    parser.add_argument("--fps", type=float, default=240.0, help="частота съёмки, к/с")
    parser.add_argument("--scale", type=int, default=1280, help="рабочая ширина экрана, px")
    parser.add_argument("--probe-at", type=float, default=1.0, help="секунда для поиска рамки")
    parser.add_argument("--min-new", type=int, default=12, help="чистый прирост чернил на кадр, px")
    parser.add_argument("--min-run-ink", type=int, default=6,
                        help="минимальная длина чернильного прогона, px")
    parser.add_argument("--min-run", type=int, default=3, help="минимальная ширина пера, px")
    parser.add_argument("--max-run", type=int, default=60,
                        help="максимальная ширина пера, px: шире — рука или вещь со стола")
    parser.add_argument("--pen-window", type=float, default=0.30,
                        help="полуокно поиска пера вокруг линии полосы, доля высоты полосы")
    parser.add_argument("--max-gap-px", type=float, default=300.0,
                        help="зазор дальше этого — не перо у чернил, а мусор в маске")
    parser.add_argument("--min-samples", type=int, default=8, help="кадров с замером на штрих")
    parser.add_argument("--min-speed", type=float, default=60.0, help="порог скорости, px/s")
    parser.add_argument("--window", type=int, default=6, help="полуокно скорости, кадров")
    parser.add_argument("--merge", type=float, default=0.08, help="склейка паузы внутри штриха, с")
    parser.add_argument("--min-strokes", type=int, default=20, help="приёмка: штрихов в полосе")
    parser.add_argument("--control-ms", type=float, default=16.7,
                        help="объявленная задержка контрольного клипа, мс")
    parser.add_argument("--control-tol", type=float, default=8.0,
                        help="допуск восстановления контроля, мс")
    parser.add_argument("--iterations", type=int, default=8000, help="переборок бутстрэпа")
    parser.add_argument("--csv", help="куда выписать строки")
    parser.add_argument("--selftest", action="store_true", help="самопроверка на синтетике")
    return parser.parse_args(argv)


COLUMNS = ("kind", "clip", "band", "strokes", "frames", "samples", "speed_px_s",
           "lag_p50", "lag_p95", "lag_ms", "ci_lo", "ci_hi", "note")


def csv_rows(rows, path):
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(",".join(COLUMNS) + "\n")
        for row in rows:
            handle.write(",".join(str(row.get(key, "")) for key in COLUMNS) + "\n")


def main(argv):
    if "--selftest" in argv:
        return selftest(argv)
    args = parse_args(argv)
    if not (args.a and args.b and args.control and args.inject):
        print("R4: нужны все четыре клипа: --a, --b, --control, --inject", file=sys.stderr)
        return 2
    rows = []
    infos = {}
    try:
        for name, path in (("A", args.a), ("B", args.b), ("C", args.control), ("D", args.inject)):
            infos[name] = analyse_clip(path, args)
    except (RuntimeError, OSError, ValueError) as error:
        print(f"R4: разбор не удался: {error}", file=sys.stderr)
        return 2

    problems = []
    deltas = {}
    for name in ("A", "B", "C"):
        info = infos[name]
        delta, top, bottom = clip_delta(info)
        for band, summary in (("top", top), ("bottom", bottom)):
            total = info["bands"].get(band + "_total", 0)
            if summary:
                rows.append({"kind": "band", "clip": name, "band": band,
                             "strokes": summary["strokes"], "frames": summary["frames"],
                             "samples": summary["frames"],
                             "speed_px_s": f"{summary['speed']:.1f}",
                             "lag_p50": f"{summary['p50']:.2f}",
                             "lag_p95": f"{summary['p95']:.2f}",
                             "note": f"всего штрихов {total}"})
                print(f"R4: клип {name}, {band}: штрихов {summary['strokes']} из {total}, "
                      f"кадров с замером {summary['frames']}, "
                      f"скорость {summary['speed']:.0f} px/s, "
                      f"зазор p50 {summary['p50']:.1f} / p95 {summary['p95']:.1f} мс",
                      file=sys.stderr)
            else:
                print(f"R4: клип {name}, {band}: пригодных штрихов нет (всего {total})",
                      file=sys.stderr)
            if name in ("A", "B") and (not summary or summary["strokes"] < args.min_strokes):
                problems.append(f"{name}/{band}: штрихов "
                                f"{summary['strokes'] if summary else 0} при пороге "
                                f"{args.min_strokes}")
        if delta is not None:
            deltas[name] = delta
            rows.append({"kind": "delta", "clip": name, "lag_ms": f"{delta:+.2f}",
                         "note": "медиана низа − медиана верха"})
            print(f"R4: Δ{name} = {delta:+.1f} мс", file=sys.stderr)

    for name in ("A", "B", "C", "D"):
        info = infos[name]
        for band in ("top", "bottom"):
            for number, stroke in enumerate(info["bands"][band], 1):
                rows.append({"kind": "stroke", "clip": name, "band": band, "strokes": number,
                             "frames": stroke["frames"], "samples": stroke["samples"],
                             "speed_px_s": f"{stroke['speed']:.1f}",
                             "lag_ms": f"{stroke['lag']:.2f}",
                             "note": f"направление {stroke['direction']:+d}"})

    estimate = None
    if all(name in deltas for name in ("A", "B", "C")):
        top_a = band_summary(infos["A"]["bands"]["top"])
        bottom_a = band_summary(infos["A"]["bands"]["bottom"])
        top_b = band_summary(infos["B"]["bands"]["top"])
        bottom_b = band_summary(infos["B"]["bands"]["bottom"])
        if all((top_a, bottom_a, top_b, bottom_b)):
            estimate = (deltas["A"] - deltas["B"]) / 2
            # Бутстрэп целиком: полосы A и B — независимые выборки штрихов.
            rng = random.Random(20261122)
            samples = []
            for _ in range(args.iterations):
                sa_top = sorted(rng.choice(top_a["values"]) for _ in top_a["values"])
                sa_bot = sorted(rng.choice(bottom_a["values"]) for _ in bottom_a["values"])
                sb_top = sorted(rng.choice(top_b["values"]) for _ in top_b["values"])
                sb_bot = sorted(rng.choice(bottom_b["values"]) for _ in bottom_b["values"])
                da = sa_bot[len(sa_bot) // 2] - sa_top[len(sa_top) // 2]
                db = sb_bot[len(sb_bot) // 2] - sb_top[len(sb_top) // 2]
                samples.append((da - db) / 2)
            samples.sort()
            lo = samples[int(0.025 * (len(samples) - 1))]
            hi = samples[int(0.975 * (len(samples) - 1))]
            control = deltas["A"] - deltas["C"]
            rows.append({"kind": "path", "lag_ms": f"{estimate:+.2f}",
                         "ci_lo": f"{lo:+.2f}", "ci_hi": f"{hi:+.2f}",
                         "note": "(ΔA − ΔB) / 2"})
            rows.append({"kind": "control", "lag_ms": f"{control:+.2f}",
                         "note": f"ΔA − ΔC, объявлено {args.control_ms}"})
            print(f"R4: разница путей L_pencil − L_ours = {estimate:+.1f} мс, "
                  f"95% ДИ [{lo:+.1f}; {hi:+.1f}]", file=sys.stderr)
            print(f"R4: контроль: ΔA − ΔC = {control:+.1f} мс при объявленных "
                  f"{args.control_ms} мс (допуск ±{args.control_tol})", file=sys.stderr)
            if abs(control - args.control_ms) > args.control_tol:
                problems.append(f"контроль {control:+.1f} мс вне {args.control_ms} ± "
                                f"{args.control_tol} — метод отвергается")
        else:
            problems.append("в A или B не набралось штрихов для разницы путей")

    inject = infos["D"]
    inject_band = args.inject_band
    inject_total = inject["bands"].get(inject_band + "_total", 0)
    step = inject["step"].get(inject_band)
    rows.append({"kind": "inject", "clip": "D", "band": inject_band, "strokes": inject_total,
                 "frames": inject["frames"],
                 "note": (f"шаг прироста {step} кадров" if step else "роста нет")})
    print(f"R4: клип D (реплей): штрихов в полосе {inject_band} — {inject_total}, "
          f"кадров {inject['frames']}, "
          + (f"прирост каждые {step} кадров — {args.fps / step:.0f} Гц" if step else
             "прироста чернил нет"), file=sys.stderr)
    if inject_total < args.min_strokes:
        problems.append(f"D/{inject_band}: штрихов {inject_total} при пороге {args.min_strokes}")

    if estimate is not None:
        if abs(estimate) <= args.control_ms:
            conclusion = "пути в пределах одного периода: ценность не в латентности штриха"
        elif estimate > args.control_ms:
            conclusion = "PencilKit медленнее: свой путь оправдан по латентности"
        else:
            conclusion = "PencilKit быстрее на период и больше"
        rows.append({"kind": "verdict", "lag_ms": f"{estimate:+.2f}", "note": conclusion})
        print(f"R4: вывод по правилу: {conclusion}")

    if args.csv:
        csv_rows(rows, args.csv)
        print(f"R4: строки: {args.csv}")

    if problems:
        for line in problems:
            print(f"R4: ПРИЁМКА НЕ ПРОЙДЕНА: {line}", file=sys.stderr)
        return 1
    print("R4: ПРИЁМКА ПРОЙДЕНА")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
