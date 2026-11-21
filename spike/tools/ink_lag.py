#!/usr/bin/env python3
"""R6: задержка чернил по видео с телефона — зазор между кончиком пера и концом линии.

Прибор вне приложения: `presentedTime` в транзакционном режиме не приходит (R5), а значит путь
`commit → пиксель` изнутри не виден. Метод, которым меряют задержку чернил снаружи: на съёмке
240 к/с перо идёт впереди, чернила отстают на `задержка × скорость`, поэтому

    задержка = зазор между кончиком пера и концом линии / скорость пера

Скорость берётся из того же видео по движению кончика — абсолютного времени не нужно. Сравниваются
два клипа (обычная презентация и транзакция); систематическая ошибка распознавания кончика в разнице
сокращается, абсолютное число — нет (см. `runs/R6-camera.md`).

Что нужно в кадре (это рисует приложение в режиме `-r6-camera`):
  * пурпурная рамка по краю экрана — по ней находится экран и полоса, в которой ищем перо;
  * бирюзовые чернила (0, 0.85, 1) — их нет ни у белого пера, ни у серого рельса;
  * белое перо и серый рельс на 60 % высоты экрана.

Штрихи находятся по приросту чернил, а не по перу: перо видно и когда оно над экраном, а новые
чернила появляются только при касании.

Режимы: зазор (по умолчанию), стимул-вспышка (`--flash` — съёмка сверху, касание по появлению пера
в круге точки) и съёмка сбоку (`--side` — касание по остановке пера на стекле). Почему два
последних: см. «Отступления» в `runs/R6-camera.md`.

Запуск:
    python3 -I tools/ink_lag.py media/r6/guard.MOV media/r6/tx.MOV
    python3 -I tools/ink_lag.py clip.MOV --fps 120 --csv reports/r6-ink-lag.csv
    python3 -I tools/ink_lag.py --side media/r6/guard.MOV media/r6/tx.MOV

Код возврата: 0 — по каждому клипу не меньше `--min-strokes` пригодных штрихов, 1 — меньше (метод
на этом видео не сработал), 2 — видео не прочитано.
"""

import argparse
import io
import subprocess
import sys

# Пороги по каналам, 0…255. Чернила (0, 0.85, 1) — красный почти нулевой, зелёный и синий высокие;
# перо белое — все три высокие; рельс (0.35) и фон (0.07) ниже порога пера; рамка пурпурная.
INK_R_MAX = 95
INK_GB_MIN = 145
PEN_MIN = 165
# Порог пера в режиме стимула-вспышки. На реальной съёмке экран освещён сбоку и перо выходит
# бледным: в разобранных клипах максимум третьего канала по перу — 166, а тело пера лежит в
# 128…159, тогда как фон не выше 100. Строгий порог штрихов (165) на таком кадре не видит пера
# вовсе — отсюда отдельный, мягкий, но применённый только к квадрату вокруг точки-цели.
PEN_LOW = 120
MAGENTA_R_MIN, MAGENTA_G_MAX, MAGENTA_B_MIN = 110, 95, 110
# Точка-цель (0.2, 0.9, 0.3): зелёный высокий, остальные каналы низкие. Отдельные пороги, чтобы
# бирюзовые чернила (синий высокий) и белое перо (все каналы высокие) в точку не попадали.
# Верхняя граница «остальных» каналов была 150 и оказалась слишком мягкой: лампа, стоящая сбоку
# по протоколу, красит в зеленоватое всю бледную поверхность стола, и центр масс маски уезжал
# с точки на подсвеченный край кадра — потолок поиска пера ставился по чужому пятну. Сама точка
# (0.2, 0.9, 0.3) — насыщенно-зелёная: в живом клипе её пиксели (63, 220, 67), то есть красный
# и синий вдвое ниже зелёного. 110 отсекает зелёную дымку и оставляет только точку.
GREEN_G_MIN = 150
GREEN_OTHER_MAX = 110

# Резкий тап в съёмке сбоку: перо проходит последние ряды быстрее этого (ряда на кадр при
# 240 к/с). Медленнее — перо последний миллиметр ползёт, «остановка» видна задолго до стекла.
FAST_DESCENT = 1.5

ONE = b"\x01"


def _table(lo, hi):
    """Таблица для bytes.translate: 1 там, где значение в диапазоне, иначе 0."""
    return bytes(1 if lo <= v <= hi else 0 for v in range(256))


T_INK_R = _table(0, INK_R_MAX)
T_INK_GB = _table(INK_GB_MIN, 255)
T_PEN = _table(PEN_MIN, 255)
T_PEN_LOW = _table(PEN_LOW, 255)
T_GREEN_G = _table(GREEN_G_MIN, 255)
T_GREEN_OTHER = _table(0, GREEN_OTHER_MAX)


# ---------------------------------------------------------------- ввод кадров

def ffprobe_size(path):
    """Размер кадра, который отдаёт ffmpeg, а не тот, что записан в потоке.

    iPhone пишет вертикальное видео как горизонтальный поток с поворотом в метаданных
    (`rotation=-90`), а ffmpeg по умолчанию поворачивает кадр сам. Тогда `width`/`height` из
    заголовка потока — это размер ДО поворота, и полоса, посчитанная по нему, попадает не туда
    (первый заход на реальных клипах упал именно так). Меняем местами при повороте на 90/270.
    """
    out = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0",
         "-show_entries", "stream=width,height", "-of", "csv=p=0:s=x", path],
        capture_output=True, text=True, check=False)
    if out.returncode != 0 or "x" not in out.stdout:
        raise SystemExit(f"R6: ffprobe не прочитал {path}: {out.stderr.strip()}")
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
    """Длительность клипа в секундах: нужна, чтобы разложить пробы фона по всему клипу."""
    out = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0",
         "-show_entries", "stream=duration", "-of", "csv=p=0", path],
        capture_output=True, text=True, check=False)
    try:
        return float(out.stdout.strip().split("\n")[0])
    except ValueError:
        raise SystemExit(f"R6: ffprobe не отдал длительность {path}: {out.stderr.strip()}")


def ppm_header(stream):
    """Размер кадра из заголовка PPM. Заголовок есть у каждого кадра, и его надо съедать перед
    каждым чтением: иначе кадр сдвинется на его длину и цветовые каналы поедут."""
    magic = stream.read(2)
    if not magic:
        return None
    if magic != b"P6":
        raise SystemExit(f"R6: ждали PPM, пришло {magic!r}")
    numbers = []
    while len(numbers) < 3:
        ch = stream.read(1)
        if not ch:
            raise SystemExit("R6: обрыв потока в заголовке PPM")
        if ch.isdigit():
            digits = ch
            while True:
                nxt = stream.read(1)
                if not nxt:
                    raise SystemExit("R6: обрыв потока в заголовке PPM")
                if nxt.isdigit():
                    digits += nxt
                else:
                    numbers.append(int(digits))
                    break
    return numbers[0], numbers[1]


def ppm_frames(stream):
    """Кадры из потока PPM: у каждого свой заголовок, за ним ровно w·h·3 байт."""
    while True:
        header = ppm_header(stream)
        if header is None:
            return
        width, height = header
        data = stream.read(width * height * 3)
        if not data or len(data) < width * height * 3:
            return
        yield width, height, data


def probe_frame(path, at_seconds=1.0):
    """Один маленький кадр — чтобы найти пурпурную рамку и посчитать полосу."""
    cmd = ["ffmpeg", "-v", "error", "-ss", str(at_seconds), "-i", path,
           "-frames:v", "1", "-vf", "scale=480:-2", "-f", "image2pipe",
           "-pix_fmt", "rgb24", "-vcodec", "ppm", "-"]
    proc = subprocess.run(cmd, capture_output=True, check=False)
    if proc.returncode != 0 or not proc.stdout:
        raise SystemExit(f"R6: ffmpeg не отдал кадр из {path}: {proc.stderr.decode()[:300]}")
    stream = io.BytesIO(proc.stdout)
    width, height = ppm_header(stream)
    data = stream.read(width * height * 3)
    return width, height, data


def find_screen(data, width, height, min_share=0.25):
    """Прямоугольник пурпурной рамки: min/max по пикселям, у которых красный и синий высокие,
    а зелёный низкий. Возвращает (x0, y0, x1, y1) или None.

    `min_share` — какую долю кадра рамка должна занимать по высоте: в съёмке сбоку экран виден
    узкой полосой (десятки процентов кадра), и общий порог в четверть кадра там тесен.
    """
    x0, y0, x1, y1 = width, height, -1, -1
    for y in range(height):
        base = y * width * 3
        for x in range(width):
            i = base + x * 3
            r, g, b = data[i], data[i + 1], data[i + 2]
            if r >= MAGENTA_R_MIN and g <= MAGENTA_G_MAX and b >= MAGENTA_B_MIN:
                if x < x0: x0 = x
                if x > x1: x1 = x
                if y < y0: y0 = y
                if y > y1: y1 = y
    if x1 < 0 or x1 - x0 < width * min_share or y1 - y0 < height * min_share:
        return None
    return x0, y0, x1, y1


# ---------------------------------------------------------------- разбор кадра

def row_extents(mask, width, height, min_run=1):
    """(первый, последний) столбец с маской в каждой строке или None.

    `min_run` отбрасывает одиночные пиксели: на реальной съёмке шум сенсора даёт по всей строке
    пятна, и без порога «конец чернил» уезжал бы в шум, а не в линию.
    """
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


def longest_run(row, width, minimum, maximum=None):
    """Самый длинный прогон единиц в строке: (начало, конец) или None.

    `maximum` отбрасывает слишком длинные прогоны: на реальной съёмке серые рельсы выходят почти
    белыми (камера тянет экспозицию и баланс), и без верхнего предела «пером» оказывалась самая
    нижняя линия, а не карандаш.
    """
    best = None
    i = row.find(ONE)
    while i >= 0:
        j = row.find(b"\x00", i)
        if j < 0:
            j = width
        length = j - i
        if length >= minimum and (maximum is None or length <= maximum):
            if best is None or length > (best[1] - best[0]):
                best = (i, j)
        i = row.find(ONE, j)
    return best


def pen_tip(mask, width, height, min_run=4, max_run=None):
    """Кончик пера — самая нижняя строка, в которой перо есть. Возвращает (y, x) или None."""
    for y in range(height - 1, -1, -1):
        run = longest_run(mask[y * width:(y + 1) * width], width, min_run, max_run)
        if run:
            return y, (run[0] + run[1] - 1) / 2
    return None


def frame_masks(data):
    return data[0::3], data[1::3], data[2::3]


def ink_mask(data):
    r, g, b = frame_masks(data)
    return int.from_bytes(r.translate(T_INK_R), "big") \
        & int.from_bytes(g.translate(T_INK_GB), "big") \
        & int.from_bytes(b.translate(T_INK_GB), "big")


def pen_mask(data):
    r, g, b = frame_masks(data)
    return int.from_bytes(r.translate(T_PEN), "big") \
        & int.from_bytes(g.translate(T_PEN), "big") \
        & int.from_bytes(b.translate(T_PEN), "big")


_LEVEL_TABLES = {}


def level_table(threshold):
    """Таблица «все три канала не ниже порога»; строится один раз на порог."""
    table = _LEVEL_TABLES.get(threshold)
    if table is None:
        table = _LEVEL_TABLES[threshold] = _table(threshold, 255)
    return table


def pen_low_mask(data, threshold=PEN_LOW):
    """Перо мягким порогом — для стимула-вспышки, где перо под лампой бледное.

    В съёмке сбоку порог 120 цепляет блик у ближнего края стекла (он ярче подписи, но бледнее
    пера), поэтому там порог задаётся отдельно (`--side-pen-min`; в живых клипах — 200) и обязан
    быть одинаковым для обоих клипов пары.
    """
    table = level_table(threshold)
    r, g, b = frame_masks(data)
    return int.from_bytes(r.translate(table), "big") \
        & int.from_bytes(g.translate(table), "big") \
        & int.from_bytes(b.translate(table), "big")


# ---------------------------------------------------------------- разбор клипа

def analyse(path, args):
    width, height = ffprobe_size(path)
    probe_w, probe_h, probe = probe_frame(path, args.probe_at)
    screen = find_screen(probe, probe_w, probe_h)
    scale_x = width / probe_w
    scale_y = height / probe_h
    if screen:
        sx0, sy0, sx1, sy1 = screen
        top = (sy0 + (sy1 - sy0) * args.band[0]) * scale_y
        bottom = (sy0 + (sy1 - sy0) * args.band[1]) * scale_y
        note = f"рамка найдена: экран {sx0 * scale_x:.0f}…{sx1 * scale_x:.0f} по x"
    else:
        top = height * args.band[0]
        bottom = height * args.band[1]
        note = "рамка НЕ найдена — полоса взята от кадра целиком"
    y0 = int(max(0, top)) & ~1
    y1 = int(min(height, bottom)) & ~1
    if y1 - y0 < 40:
        y1 = min(height, y0 + 41) & ~1
    crop_h = y1 - y0
    out_w = min(args.scale, width) & ~1
    # Ширина — через `iw`, а не числом: ffmpeg 8 не знает размер входа на этапе настройки фильтра
    # и отвергает буквальную ширину как «слишком большую» (на реальных клипах упало именно так).
    vf = f"crop=iw:{crop_h}:0:{y0}"
    if out_w < width:
        vf += f",scale={out_w}:-2"

    cmd = ["ffmpeg", "-v", "error", "-i", path, "-vf", vf, "-fps_mode", "passthrough",
           "-f", "image2pipe", "-pix_fmt", "rgb24", "-vcodec", "ppm", "-"]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    print(f"R6: {path}", file=sys.stderr)
    print(f"R6: кадр {width}×{height}, полоса y={y0}…{y1} ({crop_h} px), рабочий размер "
          f"{out_w}×{crop_h}, {note}", file=sys.stderr)

    # Предел ширины «пера»: карандаш на стекле — десятки пикселей, линия — сотни. 0 — взять по ширине.
    max_run = args.max_run if args.max_run > 0 else max(40, out_w // 10)
    frames = []
    base = 0            # накопленные чернила до текущего штриха
    last_ink = 0        # маска чернил предыдущего кадра
    last_count = 0      # число чернильных пикселей в предыдущем кадре
    pen_cover = 0       # где перо побывало за весь клип: оттуда чернила «не новые»
    stroke = None       # текущий штрих: список кадров
    strokes = []
    last_active = -10 ** 9
    merge = int(args.merge * args.fps)
    duplicates = 0
    prev_hash = None
    index = 0
    fw = fh = n = 0
    full = 0
    for fw, fh, data in ppm_frames(proc.stdout):
        if fw * fh != n:
            n = fw * fh
            full = int.from_bytes(ONE * n, "big")
            if n and (fw, fh) != (out_w, crop_h):
                print(f"R6: рабочий кадр {fw}×{fh}", file=sys.stderr)
        digest = hash(data[::97])
        if digest == prev_hash:
            duplicates += 1
        prev_hash = digest

        ink = ink_mask(data)
        pen_int = pen_mask(data)
        pen = pen_int.to_bytes(n, "big")
        tip = pen_tip(pen, fw, fh, args.min_run, max_run)
        # Признак «перо ведёт» — ЧИСТЫЙ прирост числа чернильных пикселей. Симметричная разность
        # (XOR) на реальной съёмке врёт: шум сенсора добавляет и убирает по сотне пикселей в каждом
        # кадре, XOR-прирост не опускался ниже порога даже на паузах, и все палочки склеивались в
        # один «штрих» на весь клип. Чистый прирост на паузе ≈ 0, на палочке — толщина × скорость.
        ink_count = ink.to_bytes(n, "big").count(ONE)
        grown = (ink & (full ^ last_ink)).to_bytes(n, "big").count(ONE)
        active = ink_count - last_count >= args.min_new
        new_lo = new_hi = None
        # Из прироста вычитается всё, что перо когда-либо накрывало: чернила, открывшиеся из-под
        # уходящего пера, — не новые чернила, а показавшаяся старая. Без этого «конец линии» прыгал
        # к перу, и задержка выходила заниженной (на синтетике 24,8 вместо 33,3 мс).
        added_mask = ink & (full ^ base) & (full ^ pen_cover)
        if active:
            rows = row_extents(added_mask.to_bytes(n, "big"), fw, fh, args.min_run_ink)
            if any(rows):
                new_lo = min(r[0] for r in rows if r)
                new_hi = max(r[1] for r in rows if r)

        record = {"i": index, "added": grown, "new_lo": new_lo, "new_hi": new_hi,
                  "tip": tip}
        if active:
            if stroke is None:
                stroke = []
            stroke.append(record)
            last_active = index
        elif stroke is not None and index - last_active > merge:
            strokes.append(stroke)
            stroke = None
            base = last_ink
        if not active and stroke is None:
            base = last_ink
        last_ink = ink
        last_count = ink_count
        pen_cover |= pen_int
        frames.append(record)
        index += 1
        if index % 500 == 0:
            print(f"R6:   кадров {index}, штрихов {len(strokes)}", file=sys.stderr)
    if stroke:
        strokes.append(stroke)
    proc.stdout.close()
    err = proc.stderr.read().decode()[:300]
    proc.wait()

    total = index
    step = []
    prev = None
    for record in frames:
        if record["added"] > 0:
            if prev is not None:
                step.append(record["i"] - prev)
            prev = record["i"]

    results = []
    for number, frames_in_stroke in enumerate(strokes, 1):
        samples = [f for f in frames_in_stroke if f["tip"] is not None]
        if len(samples) < args.min_samples:
            continue
        xs = [f["tip"][1] for f in samples]
        direction = 1 if xs[-1] >= xs[0] else -1
        lags = []
        speeds = []
        # Полуокно скорости укорачивается под короткую палочку: при 3–4 см и быстром пере на штрих
        # приходится 15–25 кадров, и окно в 6 кадров с каждой стороны съедало бы почти весь штрих.
        # На краях штриха окно не выбрасывается, а прижимается к краю: иначе каждый штрих терял бы
        # по 2·window кадров и коротких палочек не хватило бы на медиану.
        window = max(2, min(args.window, len(samples) // 4))
        for k, f in enumerate(samples):
            lo = max(0, k - window)
            hi = min(len(samples) - 1, k + window)
            if hi == lo:
                continue
            speed = (samples[hi]["tip"][1] - samples[lo]["tip"][1]) / ((hi - lo) / args.fps)
            end = f["new_hi"] if direction > 0 else f["new_lo"]
            if end is None:
                continue
            speeds.append(speed)
            if abs(speed) < args.min_speed:
                continue
            gap = (f["tip"][1] - end) * direction
            lags.append(gap / abs(speed) * 1000)
        if args.debug:
            print(f"R6:   штрих {number}: кадров {len(frames_in_stroke)}, с пером "
                  f"{len(samples)}, замеров {len(lags)}", file=sys.stderr)
        if len(lags) < args.min_samples:
            continue
        lags.sort()
        speeds.sort()
        results.append({
            "stroke": number,
            "samples": len(lags),
            "speed": speeds[len(speeds) // 2] if speeds else 0.0,
            "lag": lags[len(lags) // 2],
            "direction": direction,
        })

    if total:
        share = 100.0 * duplicates / total
        print(f"R6: кадров {total}, дублей {duplicates} ({share:.1f} %)", file=sys.stderr)
        if share > 90.0:
            print("R6: почти все кадры повторяются — скорее всего видео экспортировано не как "
                  "исходное замедление (иначе ожидаемо 50–80 %: экран обновляется вдвое-втрое "
                  "реже съёмки)", file=sys.stderr)
    else:
        print("R6: кадров нет", file=sys.stderr)
    if err:
        print(f"R6: ffmpeg: {err}", file=sys.stderr)
    if step:
        step.sort()
        print(f"R6: чернила растут каждые {step[len(step) // 2]} кадров — это "
              f"{args.fps / max(1, step[len(step) // 2]):.0f} Гц экрана", file=sys.stderr)
    return {"path": path, "frames": total, "duplicates": duplicates,
            "strokes": len(strokes), "results": results}


# ---------------------------------------------------------------- стимул-вспышка

def crop_frame_mask(path, vf, at_seconds, threshold):
    """Маска пера в одном кадре: тот же кроп и масштаб, что у основного прохода по клипу."""
    cmd = ["ffmpeg", "-v", "error", "-ss", str(at_seconds), "-i", path,
           "-frames:v", "1", "-vf", vf, "-f", "image2pipe",
           "-pix_fmt", "rgb24", "-vcodec", "ppm", "-"]
    proc = subprocess.run(cmd, capture_output=True, check=False)
    if proc.returncode != 0 or not proc.stdout:
        raise SystemExit(f"R6: ffmpeg не отдал кадр {at_seconds:.2f} с из {path}: "
                         f"{proc.stderr.decode()[:300]}")
    stream = io.BytesIO(proc.stdout)
    width, height = ppm_header(stream)
    data = stream.read(width * height * 3)
    return width, height, pen_low_mask(data, threshold)


def static_bright(path, vf, duration, threshold, samples=24):
    """Пиксели, яркие во всех пробах клипа: подписи, блики лампы, края стола.

    Первые три кадра для этого не годятся: запись часто начинается, когда камера ещё не набрала
    экспозицию (в дубле 2026-11-21 кадры 0–2 были тёмными), и тогда вычитание не убирает ни
    подпись, ни блик лампы — белая подсказка на экране держала «нижний ряд пера» на потолке весь
    клип. Пробы разложены по всему клипу, а перо не стоит на одном пикселе весь клип, поэтому в
    пересечение всех проб оно не попадает.
    """
    bg = None
    for i in range(samples):
        at = duration * (i + 0.5) / samples
        _, _, mask = crop_frame_mask(path, vf, at, threshold)
        bg = mask if bg is None else (bg & mask)
    return bg


def green_mask(data):
    """Зелёная точка-цель: зелёный высокий, красный и синий низкие. Точка рисуется обычным
    `UIView` поверх слоя Metal, поэтому чернила её не закрывают — координата точки на весь клип
    одна и та же, и искать её достаточно в первом кадре."""
    r, g, b = frame_masks(data)
    return int.from_bytes(r.translate(T_GREEN_OTHER), "big") \
        & int.from_bytes(g.translate(T_GREEN_G), "big") \
        & int.from_bytes(b.translate(T_GREEN_OTHER), "big")


def blob_centre(mask, width, height):
    """Центр маски (среднее по пикселям) или None. Точка одна, поэтому центра масс достаточно.

    Сумма координат набирается по прогонам строк: `bytes.find`/`rfind` быстрее, чем перебор
    каждого пикселя, а пятно — плотное, и прогонов в нём немного.
    """
    raw = mask.to_bytes(width * height, "big")
    count = raw.count(ONE)
    if count == 0:
        return None
    sx = sy = 0
    for y in range(height):
        row = raw[y * width:(y + 1) * width]
        n = row.count(ONE)
        if not n:
            continue
        sy += y * n
        total = 0
        pos = 0
        while True:
            i = row.find(ONE, pos)
            if i < 0:
                break
            j = row.find(b"\x00", i)
            if j < 0:
                j = width
            # сумма позиций в прогоне [i, j) арифметической прогрессией
            total += (i + j - 1) * (j - i) // 2
            pos = j
        sx += total
    return sy / count, sx / count


def find_dot_in_band(path, y0, crop_h, frames=30):
    """Точка-цель в полосе: (y, x, ширина кадра) или None.

    Отдельный короткий проход, потому что квадрат вокруг точки нарезается уже по ходу основного
    потока, а координата нужна на первом же кадре. Тридцати кадров хватает: точка статична.
    """
    cmd = ["ffmpeg", "-v", "error", "-i", path, "-vf", f"crop=iw:{crop_h}:0:{y0}",
           "-frames:v", str(frames), "-fps_mode", "passthrough",
           "-f", "image2pipe", "-pix_fmt", "rgb24", "-vcodec", "ppm", "-"]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    found = None
    try:
        for fw, fh, data in ppm_frames(proc.stdout):
            centre = blob_centre(green_mask(data), fw, fh)
            if centre is not None:
                found = (centre[0], centre[1], fw)
                break
    finally:
        proc.stdout.close()
        proc.wait()
    return found


def analyse_flash(path, args):
    """Задержка по стимулу-вспышке: касание точки пером против полосы, зажёгшейся по касанию.

    В кадре два события, и оба видны однозначно: кончик пера входит в круг зелёной точки
    (физическое касание) и в верхней полосе экрана появляются бирюзовые пиксели (реакция
    приложения, отрисованная тем же проходом Metal, что и чернила). Скорость пера не нужна:
    задержка = номер кадра вспышки − номер кадра касания. Оба числа — «первый кадр, где событие
    видно», поэтому систематическая ошибка у них общая и в разнице клипов сокращается.

    Полоса вспышки читается по двум строкам в 10 % высоты экрана: по ширине это тысячи пикселей,
    скачок с нуля до них не спутать, а строки не пересекаются ни с пером, ни с текстом.
    """
    width, height = ffprobe_size(path)
    probe_w, probe_h, probe = probe_frame(path, args.probe_at)
    screen = find_screen(probe, probe_w, probe_h)
    scale_y = height / probe_h
    if screen:
        sx0, sy0, sx1, sy1 = screen
        top = (sy0 + (sy1 - sy0) * args.band[0]) * scale_y
        bottom = (sy0 + (sy1 - sy0) * args.band[1]) * scale_y
        bar = (sy0 + (sy1 - sy0) * 0.10) * scale_y
        note = "рамка найдена"
    else:
        top = height * args.band[0]
        bottom = height * args.band[1]
        bar = height * 0.10
        note = "рамка НЕ найдена — полоса взята от кадра целиком"
    y0 = int(max(0, top)) & ~1
    y1 = int(min(height, bottom)) & ~1
    bar = int(max(0, bar)) & ~1
    crop_h = y1 - y0
    if crop_h < 40:
        raise SystemExit(f"R6: полоса {y0}…{y1} слишком узкая для {path}")

    # Точку-цель ищем до основного прохода: квадрат вокруг неё нарезается уже по ходу потока.
    found = find_dot_in_band(path, y0, crop_h)
    if found is None:
        print(f"R6: {path}: точка-цель не найдена — это не клип стимула-вспышки", file=sys.stderr)
        return {"path": path, "taps": 0, "results": [], "frames": 0}
    dot_y, dot_x = int(found[0]), int(found[1])
    radius = int(args.touch_radius)
    # Круг точки по строкам: для каждой строки — отрезок [x0, x1) внутри круга. Так счёт пера в
    # круге идёт прогонами строк, а не перебором пикселей: кадров тысячи, перебор не окупается.
    circle_rows = []
    for y in range(max(0, dot_y - radius), min(crop_h, dot_y + radius + 1)):
        dy = y - dot_y
        dx = int((radius * radius - dy * dy) ** 0.5)
        x0 = max(0, dot_x - dx)
        x1 = min(width, dot_x + dx + 1)
        if x1 > x0:
            circle_rows.append((y, x0, x1))

    # Две области одним проходом: полоса около точки и две строки полосы вспышки, склеенные в один
    # кадр. Отдельный проход по видео стоил бы второго декодирования — а оно здесь дороже разбора.
    graph = (f"[0:v]crop=iw:{crop_h}:0:{y0}[a];"
             f"[0:v]crop=iw:2:0:{bar}[b];"
             f"[a][b]vstack=inputs=2[out]")
    cmd = ["ffmpeg", "-v", "error", "-i", path, "-filter_complex", graph, "-map", "[out]",
           "-fps_mode", "passthrough", "-f", "image2pipe", "-pix_fmt", "rgb24",
           "-vcodec", "ppm", "-"]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    print(f"R6: {path}", file=sys.stderr)
    print(f"R6: кадр {width}×{height}, полоса пера y={y0}…{y1} ({crop_h} px), строки вспышки "
          f"y={bar}…{bar + 1}, {note}", file=sys.stderr)
    print(f"R6: точка-цель y={dot_y}, x={dot_x}; круг касания радиусом {radius} px",
          file=sys.stderr)

    # Касание — «сколько пера видно в круге точки». Так событие не зависит от того, как человек
    # держит перо: кончик, тело и тень попадают в круг одинаково, а наклон пера на счёт не влияет.
    records = []
    index = 0
    duplicates = 0
    prev_hash = None
    for fw, fh, data in ppm_frames(proc.stdout):
        band_rows = fh - 2
        band_bytes = band_rows * fw * 3
        band_data = data[:band_bytes]
        bar_data = data[band_bytes:]
        mask = pen_low_mask(band_data).to_bytes(band_rows * fw, "big")
        pen = 0
        for y, x0, x1 in circle_rows:
            if y < band_rows:
                pen += mask[y * fw + x0:y * fw + x1].count(ONE)
        bar_ink = ink_mask(bar_data).to_bytes(len(bar_data) // 3, "big").count(ONE)
        records.append({"i": index, "pen": pen, "bar": bar_ink})
        digest = hash(data[::97])
        if digest == prev_hash:
            duplicates += 1
        prev_hash = digest
        index += 1
        if index % 500 == 0:
            print(f"R6:   кадров {index}", file=sys.stderr)
    proc.stdout.close()
    err = proc.stderr.read().decode()[:300]
    proc.wait()
    if not records:
        print(f"R6: {path}: кадров нет", file=sys.stderr)
        return {"path": path, "taps": 0, "results": [], "frames": 0}

    for record in records:
        record["over"] = record["pen"] >= args.touch_px
        record["flash"] = record["bar"] >= args.flash_px

    # Касания — прогоны «кончик в круге точки» длиной не меньше двух кадров: одиночный кадр — это
    # шум. Конец прогона — отрыв пера (перо ушло из круга), по нему меряется гашение полосы.
    runs = []
    start = 0
    state = records[0]["over"]
    for record in records[1:]:
        if record["over"] != state:
            runs.append((state, start, record["i"] - 1))
            state = record["over"]
            start = record["i"]
    runs.append((state, start, records[-1]["i"]))

    # Касание засчитывается, только если перед ним перо действительно отсутствовало в круге
    # достаточно долго. Иначе «касание» — это дребезг счёта пера у порога: человек держит перо над
    # точкой, отрыв в кадре не виден, и первый живой заход провалился именно так.
    gaps = {}
    for state, begin, end in runs:
        if not state:
            gaps[end + 1] = end - begin + 1
    found = [r for r in runs if r[0] and r[2] - r[1] + 1 >= args.min_tap_frames]
    contacts = [r for r in found if gaps.get(r[1], 0) >= args.min_gap_frames]
    if dropped := len(found) - len(contacts):
        print(f"R6: отброшено касаний {dropped} из {len(found)}: перед ними перо не уходило из круга "
              f"на {args.min_gap_frames} кадров", file=sys.stderr)

    flashes = []
    previous = records[0]["flash"]
    for record in records[1:]:
        if record["flash"] != previous:
            flashes.append((record["i"], record["flash"]))
            previous = record["flash"]

    results = []
    for _, begin, end in contacts:
        on = next((f for f, state in flashes if state and f >= begin), None)
        # Гашение ищем в пределах этого же цикла — от конца касания, а не от начала следующего:
        # вспышка гаснет через задержку после физического отрыва.
        # Гашение ищем от конца касания включительно: в правильном клипе оно не может наступить
        # раньше отрыва, а нулевая задержка (гашение в том же кадре) — законный крайний случай.
        off = next((f for f, state in flashes if not state and f >= end), None)
        row = {"contact": begin, "lift": end,
               "latency": None if on is None else (on - begin) / args.fps * 1000.0,
               "lift_latency": None if off is None else (off - end) / args.fps * 1000.0}
        results.append(row)
        if args.debug:
            latency = "—" if row["latency"] is None else f"{row['latency']:.1f}"
            print(f"R6:   касание {begin}…{end}, вспышка {on}, задержка {latency} мс",
                  file=sys.stderr)

    good = [r for r in results if r["latency"] is not None]
    if total := index:
        share = 100.0 * duplicates / total
        print(f"R6: кадров {total}, дублей {duplicates} ({share:.1f} %)", file=sys.stderr)
    if err:
        print(f"R6: ffmpeg: {err}", file=sys.stderr)
    return {"path": path, "frames": index, "taps": len(contacts), "found": len(found),
            "results": good, "all": results, "dot": (dot_y, dot_x), "fps": args.fps}


def lowest_bright_row(mask, width, height, min_run=2):
    """Самая нижняя строка, где пера не меньше min_run пикселей: в профиль это и есть кончик.

    Сверху так нельзя: оттуда кончик проецируется внутрь тела пера, и «нижняя точка» оказывается
    кистью, а не кончиком. Сбоку перо видно с ребра, и его нижняя точка — место касания стекла.
    """
    for y in range(height - 1, -1, -1):
        if mask[y * width:(y + 1) * width].count(ONE) >= min_run:
            return y
    return None


def analyse_side(path, args):
    """Съёмка сбоку: касание — это момент, когда перо перестаёт опускаться.

    Сверху касание находится по появлению пера в круге точки, то есть на десятки миллисекунд
    раньше, чем перо коснулось стекла, и тем раньше, чем быстрее человек опускает руку. Для разницы
    в 4 кадра (16,7 мс) такая ошибка слишком велика. Сбоку виден сам момент: перо упёрлось в стекло
    и дальше не идёт. Уровень стекла заранее не задаётся — это самый низкий ряд, до которого перо
    доходит в этом клипе, а по каждому касанию берётся его собственная площадка (перо может
    опускаться не в одну и ту же точку).

    Фон — поблочное И по всему клипу, а не по первым кадрам: перо висит над стеклом почти всё
    время клипа, и в первом кадре его нет только случайно. Постоянное (стол, подписи, блики лампы)
    при этом остаётся, а перо и мигающий текст уходят. Лампа по протоколу стоит сбоку и красит стол
    зеленоватым, поэтому зелёную точку-цель ищут по насыщенному зелёному (GREEN_OTHER_MAX), а перо —
    только в полосе столбцов вокруг этой точки: за полосой лежат предметы со стола.
    """
    width, height = ffprobe_size(path)
    probe_w, probe_h, probe = probe_frame(path, args.probe_at)
    screen = find_screen(probe, probe_w, probe_h, min_share=0.10)
    k = width / probe_w
    if screen:
        sx0, sy0, sx1, sy1 = (int(v * k) for v in screen)
        pad = max(8, int((sy1 - sy0) * args.side_pad))
        x0, x1 = max(0, sx0 - 8), min(width, sx1 + 9)
        y0, y1 = max(0, sy0 - pad), min(height, sy1 + pad)
        note = "рамка найдена"
    else:
        x0, y0, x1, y1 = 0, 0, width, height
        note = "рамка НЕ найдена — взят кадр целиком"
    crop_w, crop_h = x1 - x0, y1 - y0
    if crop_w < 80 or crop_h < 40:
        raise SystemExit(f"R6: рамка {x0}…{x1} × {y0}…{y1} слишком мала для {path}")

    # Потолок поиска — ряд зелёной точки: на стекло перо опускается в точку и ниже не уходит.
    # Без потолка самый низкий бледный ряд в кадре — это блик у ближнего края стекла и отражение
    # пера под ним; «уровень стекла» тогда оказывается на сотни пикселей ниже точки, и касание
    # в кадре не находится вовсе (так провалился первый живой клип).
    scale = args.side_width / crop_w
    ceil = None
    dot_x = None
    dot_note = "точка-цель не найдена — поиск пера без потолка"
    if screen:
        bx0, by0, bx1, by1 = screen
        sub_w, sub_h = bx1 - bx0 + 1, by1 - by0 + 1
        sub = b"".join(
            probe[((by0 + i) * probe_w + bx0) * 3:((by0 + i) * probe_w + bx1 + 1) * 3]
            for i in range(sub_h))
        centre = blob_centre(green_mask(sub), sub_w, sub_h)
        if centre is not None:
            dot_y = (by0 + centre[0]) * k
            dot_x = ((bx0 + centre[1]) * k - x0) * scale
            margin = args.side_dot_margin * (sy1 - sy0) * scale
            ceil = max(1, int((dot_y - y0) * scale + margin))
            dot_note = (f"точка-цель в ряду {(dot_y - y0) * scale:.0f}, ищу перо выше {ceil} "
                        f"(запас {margin:.0f} px), столбец {dot_x:.0f}")

    # Столбцы — только вокруг точки-цели. В кадр попадает не один экран: слева стоят вещи со
    # стола, у нижнего края — блик. В дубле 2026-11-21 слева в кадре стояла светлая коробка,
    # которая мерцает вокруг порога пера, и «нижний ряд пера» весь клип держался на её ряду,
    # пока перо было высоко, — касаний не находилось. Перо опускается в точку, поэтому ищем его
    # только в полосе вокруг точки.
    window_row = None
    if dot_x is not None:
        half = int(args.side_dot_window * args.side_width)
        wx0 = max(0, int(dot_x) - half)
        wx1 = min(args.side_width, int(dot_x) + half)
        if wx1 - wx0 >= 8:
            window_row = b"\x00" * wx0 + ONE * (wx1 - wx0) \
                + b"\x00" * (args.side_width - wx1)

    vf = f"crop={crop_w}:{crop_h}:{x0}:{y0},scale={args.side_width}:-2"
    bg = static_bright(path, vf, ffprobe_duration(path), args.side_pen_min)
    cmd = ["ffmpeg", "-v", "error", "-i", path, "-vf", vf,
           "-fps_mode", "passthrough", "-f", "image2pipe", "-pix_fmt", "rgb24",
           "-vcodec", "ppm", "-"]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    print(f"R6: {path}", file=sys.stderr)
    print(f"R6: кадр {width}×{height}, экран y={y0}…{y1}, x={x0}…{x1}, рабочая ширина "
          f"{args.side_width} px, {note}; {dot_note}", file=sys.stderr)

    records = []
    index = 0
    duplicates = 0
    prev_hash = None
    window = None
    window_h = None
    for fw, fh, data in ppm_frames(proc.stdout):
        mask = pen_low_mask(data, args.side_pen_min) & ~bg
        if window_row is not None and fw == args.side_width:
            if window_h != fh:
                window = int.from_bytes(window_row * fh, "big")
                window_h = fh
            mask &= window
        top = fh if ceil is None else min(ceil, fh)
        reach = lowest_bright_row(mask.to_bytes(fw * fh, "big")[:top * fw], fw, top,
                                  args.side_min_run)
        bar = ink_mask(data).to_bytes(len(data) // 3, "big").count(ONE)
        records.append({"i": index, "reach": reach, "bar": bar})
        digest = hash(data[::97])
        if digest == prev_hash:
            duplicates += 1
        prev_hash = digest
        index += 1
        if index % 500 == 0:
            print(f"R6:   кадров {index}", file=sys.stderr)
    proc.stdout.close()
    err = proc.stderr.read().decode()[:300]
    proc.wait()
    if not records:
        print(f"R6: {path}: кадров нет", file=sys.stderr)
        return {"path": path, "taps": 0, "results": [], "frames": 0}

    if duplicates and index:
        print(f"R6: кадров {index}, дублей {duplicates} ({100.0 * duplicates / index:.1f} %); "
              f"дубли сглаживают площадку, но не сдвигают её начало", file=sys.stderr)
    if err:
        print(f"R6: ffmpeg: {err}", file=sys.stderr)

    reaches = [r["reach"] for r in records if r["reach"] is not None]
    if not reaches:
        print(f"R6: {path}: перо в кадре не найдено — это не клип съёмки сбоку", file=sys.stderr)
        return {"path": path, "taps": 0, "results": [], "frames": index}
    floor = max(reaches)
    # Уровни нажатия — от собственной тишины клипа, а не от стекла: человек опускает перо в точку
    # не в один и тот же пиксель, и площадки разных касаний расходятся на несколько рядов.
    # Десятый процентиль — это перо в воздухе (оно проводит там больше десятой части кадров).
    idle = sorted(-1 if r["reach"] is None else r["reach"] for r in records)[len(records) // 10]
    on_level = idle + (floor - idle) * args.side_on_share
    off_level = idle + (floor - idle) * args.side_off_share
    # Гистерезис: пока перо на стекле, камера успевает перестроить экспозицию от вспышки, и
    # «нижний ряд пера» проседает на несколько рядов — без отпускания по низкому уровню нажатие
    # рвалось бы посередине и подъём считался бы раньше времени.
    over = False
    for record in records:
        reach = -1 if record["reach"] is None else record["reach"]
        if over and reach < off_level:
            over = False
        elif not over and reach >= on_level:
            over = True
        record["over"] = over
        record["flash"] = record["bar"] >= args.flash_px

    # Нажатия — прогоны «перо опущено». Держат перо ~0,5 с (120 кадров), поэтому короткий прогон —
    # это проход пера мимо, а не касание.
    runs = []
    start = 0
    state = records[0]["over"]
    for record in records[1:]:
        if record["over"] != state:
            runs.append((state, start, record["i"] - 1))
            state = record["over"]
            start = record["i"]
    runs.append((state, start, records[-1]["i"]))
    found = [r for r in runs if r[0] and r[2] - r[1] + 1 >= args.min_tap_frames]
    presses = [r for r in found if r[2] - r[1] + 1 >= args.side_hold]

    flashes = []
    previous = records[0]["flash"]
    for record in records[1:]:
        if record["flash"] != previous:
            flashes.append((record["i"], record["flash"]))
            previous = record["flash"]

    results = []
    for pi, (_, begin, end) in enumerate(presses):
        # Своя площадка касания: стекло одно, но человек может опускать перо не в тот же пиксель,
        # и тогда общий уровень клипа смазал бы начало касания на несколько кадров.
        tapmax = max(records[i]["reach"] for i in range(begin, end + 1))
        near = [i for i in range(begin, end + 1)
                if records[i]["reach"] >= tapmax - args.side_refine]
        contact = near[0]
        # Подъём — первый кадр после касания, где перо ушло от своей площадки на заданный отступ.
        # По яркости отрыв не отделить от перестройки экспозиции на вспышку, поэтому это проверка
        # на согласованность, а не второй замер.
        lift = next((i for i in range(contact, end + 1)
                     if records[i]["reach"] <= tapmax - args.side_lift_drop), end)
        # Скорость спуска в восьми кадрах перед касанием: по ней видно, резкий это тап или
        # перо последний миллиметр ползло. Группировка по ней не смотрит на вспышку, поэтому
        # ею можно отбирать замеры, не подгоняя ответ.
        back = max(begin, contact - 8)
        span = contact - back
        descent = ((records[contact]["reach"] - records[back]["reach"]) / span
                   if span else 0.0)
        # Вспышка обязана начаться, пока перо ещё на стекле: если перо опустилось и поднялось
        # без вспышки, это был не тап, а зависание в последнем миллиметре — приложение касания
        # не получило. Иначе такому «касанию» доставалась вспышка следующего тапа (1600 мс).
        on = next((f for f, state in flashes if state and contact <= f <= end), None)
        # Гашение — только до начала следующего нажатия. Если приложение не получило отпускания,
        # первое «гашение» после подъёма — это отпускание следующего тапа, и замер выходит
        # в две секунды. Такие подъёмы не замер, а признак потерянного события.
        until = presses[pi + 1][1] if pi + 1 < len(presses) else None
        off = next((f for f, state in flashes
                    if not state and f >= lift and (until is None or f < until)), None)
        row = {"contact": contact, "lift": lift, "descent": descent,
               "latency": None if on is None else (on - contact) / args.fps * 1000.0,
               "lift_latency": None if off is None else (off - lift) / args.fps * 1000.0}
        results.append(row)
        if args.debug:
            latency = "—" if row["latency"] is None else f"{row['latency']:.1f}"
            print(f"R6:   касание {contact}…{lift} (площадка {tapmax}), вспышка {on}, "
                  f"задержка {latency} мс", file=sys.stderr)

    # Вспышка раньше касания — это не замер, а склейка соседних касаний: перо ещё ползло
    # вниз с прошлого тапа, а вспышка уже была от прошлого. Минус допускается только в кадр.
    good = [r for r in results
            if r["latency"] is not None and r["latency"] >= -1000.0 / args.fps]
    print(f"R6: уровень стекла — ряд {floor} (в рабочем масштабе)", file=sys.stderr)
    return {"path": path, "frames": index, "taps": len(presses), "found": len(found),
            "results": good, "all": results, "fps": args.fps}


def summarise_flash(info):
    results = info["results"]
    if not results:
        print(f"R6: {info['path']}: пригодных касаний 0 из {info.get('found', info['taps'])} — "
              f"метод не сработал")
        return None
    lags = sorted(r["latency"] for r in results)
    lifts = sorted(r["lift_latency"] for r in results if r["lift_latency"] is not None)
    median = lags[len(lags) // 2]
    spread = (lags[-1] - lags[0]) / 2.0
    print(f"R6: {info['path']}")
    print(f"R6:   кадров {info['frames']}, касаний найдено {info.get('found', info['taps'])}, "
          f"принято {info['taps']}, пригодных {len(results)}")
    print(f"R6:   задержка от касания до вспышки: медиана {median:.1f} мс, половина разброса "
          f"±{spread:.1f}, крайние {lags[0]:.1f}…{lags[-1]:.1f}")
    if lifts:
        print(f"R6:   от подъёма до гашения: медиана {lifts[len(lifts) // 2]:.1f} мс "
              f"({len(lifts)} шт.)")
    # Резкий тап и медленное подведение — разные замеры: у медленного перо последний
    # миллиметр ползёт, и «перо остановилось» случается задолго до стекла. Решает не
    # медиана всех касаний, а совпадение резких: у них касание видно в пределах кадра.
    fast = sorted(r["latency"] for r in results if r.get("descent", 0.0) >= FAST_DESCENT)
    if fast:
        print(f"R6:   резкие тапы (спуск ≥ {FAST_DESCENT:g} ряда/кадр): медиана "
              f"{fast[len(fast) // 2]:.1f} мс ({len(fast)} шт.), "
              f"крайние {fast[0]:.1f}…{fast[-1]:.1f}")
    print(f"R6:   шаг съёмки {1000.0 / info.get('fps', 240.0):.2f} мс — предел одного замера, "
          f"медиана точнее")
    return median


# ---------------------------------------------------------------- вывод

def summarise(info):
    results = info["results"]
    if not results:
        print(f"R6: {info['path']}: пригодных штрихов 0 из {info['strokes']} — метод не сработал")
        return None
    lags = sorted(r["lag"] for r in results)
    speeds = sorted(r["speed"] for r in results)
    median = lags[len(lags) // 2]
    spread = (lags[-1] - lags[0]) / 2.0
    print(f"R6: {info['path']}")
    print(f"R6:   кадров {info['frames']}, дублей {info['duplicates']}, штрихов найдено "
          f"{info['strokes']}, пригодных {len(results)}")
    print(f"R6:   задержка по штрихам: медиана {median:.1f} мс, половина разброса ±{spread:.1f}, "
          f"крайние {lags[0]:.1f}…{lags[-1]:.1f}")
    print(f"R6:   скорость пера: медиана {speeds[len(speeds) // 2]:.0f} px/s, "
          f"крайние {speeds[0]:.0f}…{speeds[-1]:.0f}")
    return median


def main():
    parser = argparse.ArgumentParser(description="R6: задержка чернил по видео (зазор перо—линия)")
    parser.add_argument("videos", nargs="+", help="клипы: обычная презентация, транзакция, …")
    parser.add_argument("--fps", type=float, default=240.0,
                        help="частота съёмки (240 — «замедленное видео» iPhone), не частота файла")
    parser.add_argument("--band", type=float, nargs=2, default=(0.40, 0.72),
                        help="полоса поиска в долях высоты экрана")
    parser.add_argument("--scale", type=int, default=1280, help="рабочая ширина кадра, px")
    parser.add_argument("--min-new", type=int, default=12, help="чистый прирост чернил на кадр, px")
    parser.add_argument("--min-run-ink", type=int, default=6,
                        help="минимальная длина чернильного прогона в строке, px (шум короче)")
    parser.add_argument("--min-run", type=int, default=4, help="минимальная ширина пера, px")
    parser.add_argument("--max-run", type=int, default=0,
                        help="максимальная ширина пера, px (0 — по ширине кадра): длинный прогон — "
                             "это рельс, а не перо")
    parser.add_argument("--min-samples", type=int, default=8, help="кадров на штрих")
    parser.add_argument("--min-speed", type=float, default=60.0, help="порог скорости, px/s")
    parser.add_argument("--window", type=int, default=6, help="полуокно скорости, кадров")
    parser.add_argument("--merge", type=float, default=0.08,
                        help="склейка пауз внутри штриха, с")
    parser.add_argument("--min-strokes", type=int, default=10, help="приёмка: штрихов на клип")
    parser.add_argument("--probe-at", type=float, default=1.0, help="секунда для поиска рамки")
    parser.add_argument("--csv", help="куда выписать строки по штрихам")
    parser.add_argument("--debug", action="store_true", help="печатать разбор по штрихам")
    # Стимул-вспышка: тот же прибор, другое событие в кадре (см. `runs/R6-camera.md`).
    parser.add_argument("--flash", action="store_true",
                        help="режим стимула-вспышки: задержка от касания точки до полосы")
    parser.add_argument("--touch-radius", type=int, default=45,
                        help="радиус круга вокруг точки-цели, где считается перо, px")
    parser.add_argument("--touch-px", type=int, default=250,
                        help="пикселей пера в круге точки, чтобы считать это касанием")
    parser.add_argument("--flash-px", type=int, default=200,
                        help="ярких пикселей в строках вспышки, чтобы считать её зажжённой")
    parser.add_argument("--min-tap-frames", type=int, default=2,
                        help="кадров подряд «перо на точке», чтобы считать это касанием")
    parser.add_argument("--min-gap-frames", type=int, default=30,
                        help="приёмка: кадров, на которых перо должно уйти из круга перед касанием")
    parser.add_argument("--probe-frames", type=int, default=60,
                        help="сколько первых кадров искать точку-цель")
    # Съёмка сбоку: касание — момент остановки пера на стекле (см. `runs/R6-camera.md`).
    parser.add_argument("--side", action="store_true",
                        help="режим съёмки сбоку: касание по остановке пера на стекле")
    parser.add_argument("--side-width", type=int, default=1280,
                        help="рабочая ширина кадра в режиме сбоку, px (1280 — ~0,35 мм на ряд "
                             "в типичной съёмке; на 640 площадка в 4 ряда шире миллиметра)")
    parser.add_argument("--side-pen-min", type=int, default=150,
                        help="порог «это перо» по всем трём каналам: 120 в съёмке сбоку цепляет "
                             "блик у ближнего края стекла")
    parser.add_argument("--side-on-share", type=float, default=0.5,
                        help="доля пути от тишины до стекла, с которой перо считается опущенным")
    parser.add_argument("--side-off-share", type=float, default=0.25,
                        help="доля пути, ниже которой нажатие закончилось (гистерезис против "
                             "перестройки экспозиции)")
    parser.add_argument("--side-refine", type=int, default=2,
                        help="допуск своей площадки касания внутри нажатия, рядов")
    parser.add_argument("--side-lift-drop", type=int, default=10,
                        help="насколько перо должно уйти от площадки, чтобы это был подъём, рядов")
    parser.add_argument("--side-dot-margin", type=float, default=0.10,
                        help="насколько ниже точки-цели ещё искать перо, доля высоты экрана "
                             "в кадре (перо ниже точки не уходит)")
    parser.add_argument("--side-dot-window", type=float, default=0.12,
                        help="полуширина полосы поиска вокруг точки-цели, доля рабочей ширины "
                             "кадра: за полосой стоят вещи со стола, их нельзя брать за перо")
    parser.add_argument("--side-min-run", type=int, default=2,
                        help="пикселей пера в строке, чтобы считать её пером")
    parser.add_argument("--side-hold", type=int, default=6,
                        help="кадров, чтобы прогон «перо опущено» считался нажатием")
    parser.add_argument("--side-pad", type=float, default=0.25,
                        help="поля вокруг рамки по вертикали, доля её высоты")
    args = parser.parse_args()

    infos = []
    medians = []
    for path in args.videos:
        try:
            if args.side:
                info = analyse_side(path, args)
            elif args.flash:
                info = analyse_flash(path, args)
            else:
                info = analyse(path, args)
        except SystemExit:
            raise
        except Exception as error:  # noqa: BLE001 — отчёт важнее трассы
            print(f"R6: {path}: разбор не удался: {error}", file=sys.stderr)
            return 2
        infos.append(info)
        median = summarise_flash(info) if (args.flash or args.side) else summarise(info)
        medians.append(median)

    if args.csv:
        with open(args.csv, "w", encoding="utf-8") as handle:
            if args.flash or args.side:
                handle.write("clip,contact_frame,lift_frame,flash_frame,latency_ms,lift_ms\n")
                for info in infos:
                    for row in info["all"]:
                        contact = row["contact"]
                        on = "" if row["latency"] is None else \
                            f"{contact + round(row['latency'] * args.fps / 1000.0):d}"
                        latency = "" if row["latency"] is None else f"{row['latency']:.2f}"
                        lift = "" if row["lift"] is None else f"{row['lift']}"
                        lift_ms = "" if row["lift_latency"] is None \
                            else f"{row['lift_latency']:.2f}"
                        handle.write(f"{info['path']},{contact},{lift},{on},"
                                     f"{latency},{lift_ms}\n")
            else:
                handle.write("clip,stroke,direction,samples,speed_px_s,lag_ms\n")
                for info in infos:
                    for row in info["results"]:
                        handle.write(f"{info['path']},{row['stroke']},{row['direction']},"
                                     f"{row['samples']},{row['speed']:.1f},{row['lag']:.2f}\n")
        print(f"R6: строки по штрихам: {args.csv}")

    ok = all(len(info["results"]) >= args.min_strokes for info in infos)
    if len(medians) >= 2 and all(m is not None for m in medians):
        print()
        print(f"R6: {args.videos[0]} → {medians[0]:.1f} мс, "
              f"{args.videos[1]} → {medians[1]:.1f} мс")
        delta = medians[1] - medians[0]
        print(f"R6: РАЗНИЦА (второй − первый): {delta:+.1f} мс")
        if abs(delta) < 4.0:
            print("R6: меньше кадра 240 к/с — путь до экрана не изменился")
        elif delta <= -12.0:
            print("R6: около минус интервала 60 Гц — транзакция убирает кадр компоновщика")
        elif delta > 4.0:
            print("R6: второй режим ХУЖЕ первого")
        else:
            print("R6: разница меньше интервала — режим меняет путь частично")
    if not ok:
        what = "касаний" if (args.flash or args.side) else "штрихов"
        for info in infos:
            if len(info["results"]) < args.min_strokes:
                print(f"R6: ПРИЁМКА НЕ ПРОЙДЕНА: {info['path']} — пригодных {what} "
                      f"{len(info['results'])} при пороге {args.min_strokes}")
        return 1
    print("R6: ПРИЁМКА ПРОЙДЕНА")
    return 0


if __name__ == "__main__":
    sys.exit(main())
