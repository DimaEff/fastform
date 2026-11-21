#!/usr/bin/env python3
"""R6: двойной кадр — разница путей презентации без человека, без касания и без повторяемости.

Прибор вне приложения: `presentedTime` в транзакционном режиме не приходит (R5), а камера 240 к/с
не различает 16,7 мс по касанию пера — разброс живой руки ±27–42 мс (см. `runs/R6-camera.md`).
Здесь меряется не задержка, а сам вопрос «успевает ли транзакционный путь на тик раньше».

Приложение (`-r6-order`) выпускает пары кадров одной полосы: A одним путём, B другим, через Δ.
Компоновщик забирает содержимое раз в интервал панели T = 16,7 мс. Если B попадает в тот же тик,
что и A, на экране остаётся только B — «оба цвета» пропадают. Отсюда

    P(оба цвета) = (Δ + δ) / T,   δ = задержка обычного пути минус задержка транзакционного.

Δ гуляет по 0…30 мс, поэтому по наклону и сдвигу кривой P(оба) восстанавливается δ. Порядок
путей чередуется, а кривые «транзакционный первым» и «транзакционный вторым» сдвинуты в разные
стороны: их разница и есть 2δ, поэтому систематика детектора и потерянные кадры в δ не входят.

Что нужно в кадре (это рисует приложение):
  * полоса в верхней части экрана: бирюза — обычный путь, красный — транзакционный;
  * после каждой пары — белый заголовок; его ширина кодирует Δ пары (0,20…0,80 полной полосы
    = 0…30 мс), а половина высоты — какой путь шёл первым (верхняя половина — транзакционный).

Часы приложения и камеры не синхронизируются вовсе: заголовок идёт после пары и несёт всё нужное
сам. Человеку остаётся снимать полосу ~60 с.

Запуск:
    python3 -I tools/order_lag.py media/r6/order.MOV
    python3 -I tools/order_lag.py clip.MOV --csv reports/r6-order.csv --fps 240

Код возврата: 0 — пар достаточно и δ определена, 1 — пар меньше `--min-cycles` (съёмка не удалась),
2 — видео не прочитано.
"""

import argparse
import io
import math
import subprocess
import sys

# Пороги по каналам, 0…255, те же, что у чернил и пера в ink_lag.py: бирюза (0, 0.85, 1) — красный
# почти нулевой; красный (1, 0.05, 0.05) — зелёный и синий почти нулевые; белый — все три высокие.
CYAN_R_MAX, CYAN_GB_MIN = 95, 145
RED_R_MIN, RED_GB_MAX = 145, 95
# Белый на тёмной съёмке не дотягивает до 165: в первом живом клипе (IMG_7344, тёмная комната,
# телефон лежит) заголовок — (190, 155, 160), и строгий порог оставлял от него десятки пикселей
# по краю. 140 отделяет заголовок от красного (20, 20, 42) и бирюзы (37, 159, 181) с запасом.
WHITE_MIN = 140

# Экран идёт с интервалом панели 16,67 мс (60 Гц). Именно эта величина переводит Δ в вероятность.
TICK_MS = 1000.0 / 60.0
# Ширина заголовка в долях полной полосы, которой приложение кодирует Δ (см. App.swift).
HDR_MIN, HDR_MAX = 0.20, 0.80
DELTA_MAX_MS = 30.0

# Проба экрана: во сколько мест клипа заглянуть, чтобы найти полосу.
PROBES = 12
PROBE_WIDTH = 480


def _table(lo, hi):
    """Таблица для bytes.translate: 1 там, где значение в диапазоне, иначе 0."""
    return bytes(1 if lo <= v <= hi else 0 for v in range(256))


T_CYAN_R = _table(0, CYAN_R_MAX)
T_CYAN_GB = _table(CYAN_GB_MIN, 255)
T_RED_R = _table(RED_R_MIN, 255)
T_RED_GB = _table(0, RED_GB_MAX)
T_WHITE = _table(WHITE_MIN, 255)


# ---------------------------------------------------------------- ввод кадров

def ffprobe_size(path):
    """Размер кадра, который отдаёт ffmpeg, с учётом поворота (iPhone пишет вертикальный поток
    горизонтальным и ставит поворот в метаданные; ffmpeg поворачивает кадр сам)."""
    out = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0",
         "-show_entries", "stream=width,height", "-of", "csv=p=0:s=x", path],
        capture_output=True, text=True, check=False)
    if out.returncode != 0 or "x" not in out.stdout:
        raise SystemExit(f"R6order: ffprobe не прочитал {path}: {out.stderr.strip()}")
    width, height = out.stdout.strip().split("\n")[0].split("x")[:2]
    width, height = int(width), int(height)
    rot = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0",
         "-show_entries", "stream_side_data=rotation", "-of", "csv=p=0", path],
        capture_output=True, text=True, check=False)
    angle = 0
    for token in rot.stdout.replace(",", " ").split():
        try:
            angle = int(float(token))
        except ValueError:
            continue
    if abs(angle) % 180 == 90:
        width, height = height, width
    return width, height


def ffprobe_duration(path):
    out = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0",
         "-show_entries", "stream=duration", "-of", "csv=p=0", path],
        capture_output=True, text=True, check=False)
    try:
        return float(out.stdout.strip().split("\n")[0])
    except ValueError:
        raise SystemExit(f"R6order: ffprobe не отдал длительность {path}: {out.stderr.strip()}")


def ppm_header(stream):
    """Размер кадра из заголовка PPM — его надо съедать перед каждым кадром."""
    magic = stream.read(2)
    if not magic:
        return None
    if magic != b"P6":
        raise SystemExit(f"R6order: ждали PPM, пришло {magic!r}")
    numbers = []
    while len(numbers) < 3:
        ch = stream.read(1)
        if not ch:
            raise SystemExit("R6order: обрыв потока в заголовке PPM")
        if ch.isdigit():
            digits = ch
            while True:
                nxt = stream.read(1)
                if not nxt:
                    raise SystemExit("R6order: обрыв потока в заголовке PPM")
                if nxt.isdigit():
                    digits += nxt
                else:
                    numbers.append(int(digits))
                    break
    return numbers[0], numbers[1]


def ppm_frames(stream):
    while True:
        header = ppm_header(stream)
        if header is None:
            return
        width, height = header
        data = stream.read(width * height * 3)
        if not data or len(data) < width * height * 3:
            return
        yield width, height, data


def probe_frame(path, at_seconds):
    cmd = ["ffmpeg", "-v", "error", "-ss", f"{at_seconds:.3f}", "-i", path,
           "-frames:v", "1", "-vf", f"scale={PROBE_WIDTH}:-2", "-f", "image2pipe",
           "-pix_fmt", "rgb24", "-vcodec", "ppm", "-"]
    proc = subprocess.run(cmd, capture_output=True, check=False)
    if proc.returncode != 0 or not proc.stdout:
        return None
    stream = io.BytesIO(proc.stdout)
    width, height = ppm_header(stream)
    return width, height, stream.read(width * height * 3)


# ---------------------------------------------------------------- маски

def mask_bits(data, tables):
    """Маска пикселей одним целым числом: каналы переводятся таблицами и складываются побитово.

    Побитовое И по 8-битным переводам — это и есть «красный в диапазоне И зелёный в диапазоне
    И синий в диапазоне» для каждого пикселя; целое число позволяет потом одним вызовом получить
    границы прямоугольника без циклов по пикселям (видео 240 к/с — сотни тысяч кадров).
    """
    r = data[0::3].translate(tables[0])
    g = data[1::3].translate(tables[1])
    b = data[2::3].translate(tables[2])
    return int.from_bytes(r, "big") & int.from_bytes(g, "big") & int.from_bytes(b, "big")


def box_of(bits, width, total_bits):
    """Прямоугольник маски (x0, y0, x1, y1) по крайним единичным битам.

    Пиксель занимает в целом числе байт, то есть восемь бит, поэтому позицию бита надо делить
    на восемь: иначе координаты уезжают в восемь раз.
    """
    if not bits:
        return None
    first = (total_bits - bits.bit_length()) // 8                 # индекс первого
    last = (total_bits - (bits & -bits).bit_length()) // 8        # индекс последнего
    return (first % width, first // width, last % width, last // width)


def find_bar_box(path):
    """Полоса пары по клипу: бирюза и красный есть в каждом цикле, поэтому их объединённая
    рамка по нескольким пробам и есть полоса. Белый не годится — белых пятен в комнате много."""
    duration = ffprobe_duration(path)
    box = None
    found = 0
    size = None
    for i in range(PROBES):
        at = duration * (i + 0.5) / PROBES
        frame = probe_frame(path, at)
        if frame is None:
            continue
        width, height, data = frame
        size = (width, height)
        total = width * height * 8
        bits = mask_bits(data, (T_CYAN_R, T_CYAN_GB, T_CYAN_GB)) \
            | mask_bits(data, (T_RED_R, T_RED_GB, T_RED_GB))
        b = box_of(bits, width, total)
        if b is None or bits.bit_count() < width * height * 0.005:
            continue
        found += 1
        box = b if box is None else (min(box[0], b[0]), min(box[1], b[1]),
                                     max(box[2], b[2]), max(box[3], b[3]))
    if box is None or found < 3:
        raise SystemExit(f"R6order: полоса пары не найдена в {path}: "
                         f"цветных кадров {found} из {PROBES}")
    return box, found, size


def classify(path, box, size, args):
    """Покадровый разбор полосы: какой цвет, какой ширины, где по высоте.

    Кадр — это прямоугольник цвета на тёмном фоне; поэтому цвет кадра — тот, чья маска занимает
    больше пикселей, ширина — расстояние между крайними её пикселями, а вертикальное положение —
    середина между верхней и нижней границей. Половина высоты у заголовка и есть отметка порядка.
    """
    x0, y0, x1, y1 = box
    mx = max(4, int((x1 - x0 + 1) * 0.10))
    my = max(3, int((y1 - y0 + 1) * 0.10))
    # Обрезка обязана остаться внутри кадра: полоса у самого края кадра — обычное дело, а crop
    # за границей ffmpeg отвергает целиком.
    cx = min(max(0, x0 - mx), max(0, size[0] - 1))
    cy = min(max(0, y0 - my), max(0, size[1] - 1))
    cw = min(x1 - x0 + 1 + 2 * mx, size[0] - cx)
    ch = min(y1 - y0 + 1 + 2 * my, size[1] - cy)
    vf = f"scale={PROBE_WIDTH}:-2,crop={cw}:{ch}:{cx}:{cy}"
    # Полоса занимает не меньше 0,2·0,95 ≈ 10 % площади рамки; порог заметно ниже.
    min_pixels = max(8, int(cw * ch * 0.01))
    cmd = ["ffmpeg", "-v", "error", "-i", path, "-vf", vf, "-fps_mode", "passthrough",
           "-f", "image2pipe", "-pix_fmt", "rgb24", "-vcodec", "ppm", "-"]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    records = []
    try:
        for index, (width, height, data) in enumerate(ppm_frames(proc.stdout)):
            total = width * height * 8
            cands = []
            for label, tables in (("c", (T_CYAN_R, T_CYAN_GB, T_CYAN_GB)),
                                  ("r", (T_RED_R, T_RED_GB, T_RED_GB)),
                                  ("w", (T_WHITE, T_WHITE, T_WHITE))):
                bits = mask_bits(data, tables)
                n = bits.bit_count()
                if n < min_pixels:
                    continue
                b = box_of(bits, width, total)
                cands.append((n, label, b))
            if not cands:
                records.append((index, "-", 0, 0.0))
                continue
            n, label, b = max(cands)
            records.append((index, label, b[2] - b[0] + 1, (b[1] + b[3]) / 2))
    finally:
        proc.stdout.close()
        err = proc.stderr.read().decode(errors="replace")
        proc.wait()
        if proc.returncode not in (0, -13):
            print(f"R6order: ffmpeg: {err[:300]}", file=sys.stderr)
    # Середина полосы в координатах кадра-обрезки: по ней отличается верхняя половина заголовка
    # (транзакционный шёл первым) от нижней.
    mid_world = (y0 + y1) / 2 - cy
    return records, mid_world


def compress(records, min_run=2):
    """Склеивает покадровые метки в отрезки одного цвета; одиночные кадры — ошибки распознавания
    на границе двух кадров экрана, они прилипают к соседу."""
    runs = []
    for index, label, width, mid in records:
        if runs and runs[-1]["label"] == label:
            runs[-1]["end"] = index
            runs[-1]["samples"].append((width, mid))
        else:
            runs.append({"label": label, "start": index, "end": index,
                         "samples": [(width, mid)]})
    merged = []
    for run in runs:
        if merged and run["end"] - run["start"] + 1 < min_run:
            merged[-1]["end"] = run["end"]
            merged[-1]["samples"].extend(run["samples"])
        else:
            merged.append(run)
    out = []
    for run in merged:
        widths = sorted(w for w, _ in run["samples"] if w)
        mids = sorted(m for _, m in run["samples"] if m)
        out.append({"label": run["label"], "start": run["start"], "end": run["end"],
                    "frames": run["end"] - run["start"] + 1,
                    "width": widths[len(widths) // 2] if widths else 0,
                    "mid": mids[len(mids) // 2] if mids else 0})
    return out


def cycles_of(runs, mid_world, args):
    """Пары по заголовкам: белый отрезок закрывает цикл, цветные отрезки перед ним — это A и B."""
    cycles = []
    pending = []
    have_bar = False
    for run in runs:
        # Заголовок живёт 100 мс (≈24 кадра при 240 к/с): короче — смазанная граница, длиннее —
        # это уже не заголовок, а что-то постоянное в кадре (белая подпись приложения, лист
        # бумаги), и такой отрезок цикл не закрывает.
        if run["label"] == "w" and args.min_header <= run["frames"] <= args.max_header:
            if have_bar and pending:
                colours = [r["label"] for r in pending if r["label"] in ("c", "r")]
                full = max((r["width"] for r in pending if r["label"] in ("c", "r")), default=0)
                if colours and full:
                    ratio = run["width"] / full
                    delta = DELTA_MAX_MS * min(1.0, max(0.0, (ratio - HDR_MIN) / (HDR_MAX - HDR_MIN)))
                    span = run["start"] - pending[0]["start"]
                    cycles.append({
                        "colours": colours,
                        "both": len(set(colours)) == 2,
                        "delta": delta,
                        "ratio": ratio,
                        "order": "first" if run["mid"] < mid_world else "second",
                        "frames": span,
                    })
            pending = []
            have_bar = False
        elif run["label"] in ("c", "r"):
            pending.append(run)
            have_bar = True
        elif run["label"] == "-" and run["frames"] > args.gap_frames:
            pending = []
            have_bar = False
    return cycles


def fit_delta(cycles):
    """δ по всему набору пар: максимум правдоподобия по сетке δ и доли «оба цвета» q.

    Модель пары: A и B закоммичены с разницей Δ, компоновщик забирает содержимое раз в T; оба
    цвета видны, если они попали в разные тики, то есть с вероятностью (Δ ± δ)/T. δ входит
    с плюсом, когда первым шёл транзакционный. q — общая доля пар, где второй цвет не дошёл
    (потерянный кадр, смазанная граница): она одинакова для обоих порядков, поэтому на δ почти
    не влияет, но без неё «оба цвета» в верхнем конце Δ упиралось бы в единицу.
    """
    usable = [c for c in cycles if c["frames"] <= 400]

    def ll_of(delta, q):
        ll = 0.0
        for c in usable:
            s = 1.0 if c["order"] == "first" else -1.0
            p = q * min(1.0, max(0.0, (c["delta"] + s * delta) / TICK_MS))
            p = min(0.999999, max(1e-6, p))
            ll += math.log(p) if c["both"] else math.log(1.0 - p)
        return ll

    best = None
    for di in range(-80, 121):                 # δ от −20 до +30 мс шагом 0,25
        delta = di * 0.25
        for qi in range(0, 26):                # q от 0,50 до 1,00 шагом 0,02
            q = 0.50 + qi * 0.02
            ll = ll_of(delta, q)
            if best is None or ll > best[0]:
                best = (ll, delta, q)
    if best is None:
        return None
    peak = best[0]
    inside = []
    for di in range(-80, 121):
        delta = di * 0.25
        for qi in range(0, 26):
            q = 0.50 + qi * 0.02
            if 2 * (peak - ll_of(delta, q)) <= 3.84:
                inside.append(delta)
    return {"delta": best[1], "q": best[2], "ll": peak,
            "lo": min(inside) if inside else None, "hi": max(inside) if inside else None}


def bin_table(cycles):
    """Таблица «доля пар с обоими цветами» по Δ и порядку — видно глазами, что вышло."""
    bins = [(0, 6), (6, 11), (11, 16), (16, 21), (21, 26), (26, 40)]
    rows = []
    for lo, hi in bins:
        line = {"bin": f"{lo}–{hi}"}
        for order in ("first", "second"):
            subset = [c for c in cycles if lo <= c["delta"] < hi and c["order"] == order]
            line[order] = (sum(1 for c in subset if c["both"]), len(subset))
        rows.append(line)
    return rows


def analyse(path, args):
    box, found, size = find_bar_box(path)
    print(f"R6order: {path}")
    print(f"  полоса в пробе: x {box[0]}…{box[2]}, y {box[1]}…{box[3]} "
          f"(цветных проб {found} из {PROBES})")
    records, mid_world = classify(path, box, size, args)
    print(f"  кадров разобрано: {len(records)}")
    runs = compress(records)
    cycles = cycles_of(runs, mid_world, args)
    print(f"  циклов с заголовком: {len(cycles)}")
    if not cycles:
        print("R6order: ни одной пары — полоса в заголовках не нашлась", file=sys.stderr)
        return 1
    if args.csv:
        with open(args.csv, "w", encoding="utf-8") as f:
            f.write("cycle,delta_ms,ratio,order,both,frames,colours\n")
            for i, c in enumerate(cycles):
                f.write(f"{i},{c['delta']:.2f},{c['ratio']:.3f},{c['order']},"
                        f"{int(c['both'])},{c['frames']},{''.join(c['colours'])}\n")
        print(f"  CSV: {args.csv}")
    for row in bin_table(cycles):
        a = row["first"]
        b = row["second"]
        pa = f"{a[0]}/{a[1]}" if a[1] else "—"
        pb = f"{b[0]}/{b[1]}" if b[1] else "—"
        print(f"  Δ {row['bin']:>6} мс: транзакционный первым {pa:>5}, вторым {pb:>5}")
    result = fit_delta(cycles)
    if result is None:
        return 1
    lo = "—" if result["lo"] is None else f"{result['lo']:+.1f}"
    hi = "—" if result["hi"] is None else f"{result['hi']:+.1f}"
    print(f"  δ = задержка обычного − задержка транзакционного: "
          f"{result['delta']:+.2f} мс [{lo}; {hi}], q = {result['q']:.2f}")
    if result["lo"] is not None and result["lo"] > 0:
        print("  → транзакционный путь приходит раньше обычного")
    elif result["hi"] is not None and result["hi"] < 0:
        print("  → обычный путь приходит раньше транзакционного")
    else:
        print("  → разница путей не отличается от нуля")
    return 0 if len(cycles) >= args.min_cycles else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("videos", nargs="+")
    parser.add_argument("--csv")
    parser.add_argument("--fps", type=float, default=240.0,
                        help="частота кадров съёмки в реальном времени (240 — замедленная съёмка)")
    parser.add_argument("--min-header", type=int, default=4,
                        help="сколько кадров минимум длится заголовок, чтобы считаться заголовком")
    parser.add_argument("--max-header", type=int, default=60,
                        help="сколько кадров максимум длится заголовок (100 мс ≈ 24 кадра)")
    parser.add_argument("--gap-frames", type=int, default=120,
                        help="пропуск длиннее этого числа кадров рвёт цикл")
    parser.add_argument("--min-cycles", type=int, default=40)
    args = parser.parse_args()
    status = 0
    for path in args.videos:
        status = max(status, analyse(path, args))
    return status


if __name__ == "__main__":
    sys.exit(main())
