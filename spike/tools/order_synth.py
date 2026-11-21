#!/usr/bin/env python3
"""R6b: синтетическая съёмка двойного кадра с известной δ — самопроверка прибора order_lag.py.

Прибор мог бы «найти» разницу путей и там, где её нет (кривая вероятности сдвигается от любой
систематики детектора). Поэтому проверка идёт на видео, которое генерируется здесь же: экран
60 Гц, пары кадров через Δ по расписанию приложения, камера 240 к/с со случайной фазой,
съёмка с шумом цвета и потерянными кадрами. δ задаётся вручную; прибор не знает, какая она.

    python3 -I tools/order_synth.py 0    /tmp/s0.mp4
    python3 -I tools/order_synth.py 16.7 /tmp/s167.mp4
    python3 -I tools/order_lag.py /tmp/s0.mp4 --min-cycles 20

Ожидание: для δ = 0 интервал накрывает ноль, для δ = 16,7 — накрывает 16,7.
"""

import math
import random
import subprocess
import sys

T_MS = 1000.0 / 60.0          # интервал панели
CAM_FPS = 240.0               # камера
W, H = 640, 360               # кадр камеры
BAR = (30, 96)                # полоса пары по строкам
HDR_UPPER = (30, 62)          # заголовок, когда первым шёл транзакционный
HDR_LOWER = (63, 95)          # заголовок, когда первым шёл обычный
CYAN = (0, 217, 255)
RED = (255, 13, 13)
WHITE = (255, 255, 255)
BG = (18, 18, 22)


def frame(colour, fraction, band):
    """Кадр камеры: тёмный фон и полоса цвета `colour` шириной `fraction` от полной."""
    y0, y1 = band
    img = bytearray(bytes(BG) * (W * H))
    if fraction > 0:
        half = int(0.5 * 600 * 0.95 * fraction)
        for y in range(y0, y1 + 1):
            base = (y * W + 320 - half) * 3
            img[base:base + 2 * half * 3] = bytes(colour) * (2 * half)
    return b"P6\n%d %d\n255\n" % (W, H) + bytes(img)


def schedule(count):
    """Δ и порядок — как в приложении: шаг 3 по кругу из 10, порядок чередуется."""
    return [{"delta": 30.0 * ((c * 3) % 10) / 9.0, "tx_first": c % 2 == 0}
            for c in range(1, count + 1)]


def simulate(cycles, delta_tx, drop=0.02, seed=1):
    """Интервалы экрана: что и с какой шириной видно в каждый момент.

    δ = задержка обычного − задержка транзакционного. Кадр показывается на ближайшем тике после
    `commit + задержка пути`; если оба кадра пары попали на один тик, на экране только второй.
    """
    rnd = random.Random(seed)
    intervals = []
    t_commit = rnd.uniform(0, T_MS)
    for c in cycles:
        delta = c["delta"]
        tx_first = c["tx_first"]
        lat_normal = 0.6
        lat_tx = lat_normal - delta_tx
        comm_a = t_commit
        comm_b = comm_a + delta
        tick_a = math.ceil((comm_a + (lat_tx if tx_first else lat_normal)) / T_MS) * T_MS
        tick_b = math.ceil((comm_b + (lat_normal if tx_first else lat_tx)) / T_MS) * T_MS
        first = "red" if tx_first else "cyan"
        second = "cyan" if tx_first else "red"
        if rnd.random() < drop:
            intervals.append((tick_a, tick_a + T_MS, first, 1.0, BAR))
        elif tick_b == tick_a:
            intervals.append((tick_a, tick_a + T_MS, second, 1.0, BAR))
        else:
            intervals.append((tick_a, tick_b, first, 1.0, BAR))
            intervals.append((tick_b, tick_b + 200, second, 1.0, BAR))
        b_end = intervals[-1][1]
        fraction = 0.20 + 0.60 * min(1.0, max(0.0, delta / 30.0))
        band = HDR_UPPER if tx_first else HDR_LOWER
        intervals.append((b_end, b_end + 100, "white", fraction, band))
        t_commit = b_end + 100 + rnd.uniform(0, T_MS)
    return intervals


def frames(intervals, count, phase):
    palette = {"cyan": CYAN, "red": RED, "white": WHITE}
    for i in range(count):
        t = phase + i * (1000.0 / CAM_FPS)
        state = None
        for start, end, colour, fraction, band in intervals:
            if start <= t < end:
                state = (colour, fraction, band)
                break
        if state is None:
            yield frame(BG, 0.0, BAR)
        else:
            yield frame(palette[state[0]], state[1], state[2])


def main():
    if len(sys.argv) < 3:
        raise SystemExit("нужно: order_synth.py <δ_мс> <файл.mp4> [секунд]")
    delta_tx = float(sys.argv[1])
    out = sys.argv[2]
    seconds = float(sys.argv[3]) if len(sys.argv) > 3 else 30.0
    intervals = simulate(schedule(400), delta_tx)
    phase = random.Random(7).uniform(0, 1000.0 / CAM_FPS)
    proc = subprocess.Popen(
        ["ffmpeg", "-y", "-v", "error", "-f", "image2pipe", "-vcodec", "ppm",
         "-framerate", "240", "-i", "-", "-c:v", "libx264", "-pix_fmt", "yuv420p",
         "-preset", "ultrafast", out],
        stdin=subprocess.PIPE)
    for data in frames(intervals, int(seconds * CAM_FPS), phase):
        proc.stdin.write(data)
    proc.stdin.close()
    proc.wait()
    if proc.returncode != 0:
        raise SystemExit(f"ffmpeg не собрал {out}")
    print(f"записано {out}: {seconds:.0f} с, δ_true = {delta_tx} мс")


if __name__ == "__main__":
    main()
