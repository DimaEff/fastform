#!/usr/bin/env python3
"""Сводка по дампу ввода R2 (формат — spike/app/App/Dump.swift).

Числа для отчёта берутся отсюда, а не из консоли приложения: консоль не сохраняется,
а дамп — сохраняется и воспроизводится.

Запуск: python3 -I tools/dump_stats.py dumps/s02.f32dump
Код возврата 1 — дамп битый или пустой: приёмка прогона не пройдена.
"""

import struct
import sys

MAGIC = 0x32444646
VERSION = 1
HEADER = struct.Struct("<IIIIffII")      # 32 байта
STROKE_HEADER = struct.Struct("<IIII")    # 16 байт
SAMPLE = struct.Struct("<fff d")         # 20 байт

KINDS = {0: "палец", 1: "перо"}


def fail(message):
    print(f"R2: ОШИБКА: {message}")
    sys.exit(1)


def read(path):
    with open(path, "rb") as f:
        raw = f.read()

    if len(raw) < HEADER.size:
        fail(f"файл короче заголовка: {len(raw)} байт")

    magic, version, stroke_count, sample_count, width, height, _r1, _r2 = HEADER.unpack_from(raw, 0)
    if magic != MAGIC:
        fail(f"magic {magic:#010x}, ожидался {MAGIC:#010x}")
    if version != VERSION:
        fail(f"версия {version}, ожидалась {VERSION}")

    offset = HEADER.size
    strokes = []
    for index in range(stroke_count):
        if offset + STROKE_HEADER.size > len(raw):
            fail(f"обрыв на заголовке штриха {index + 1} (смещение {offset})")
        kind, count, delivered, predicted = STROKE_HEADER.unpack_from(raw, offset)
        offset += STROKE_HEADER.size
        need = count * SAMPLE.size
        if offset + need > len(raw):
            fail(f"обрыв в штрихе {index + 1}: нужно {need} байт, есть {len(raw) - offset}")
        points = [SAMPLE.unpack_from(raw, offset + i * SAMPLE.size) for i in range(count)]
        offset += need
        times = [p[3] for p in points]
        xs = [p[0] for p in points]
        ys = [p[1] for p in points]
        ps = [p[2] for p in points]
        strikes = {
            "kind": kind,
            "count": count,
            "delivered": delivered,
            "predicted": predicted,
            "duration": (times[-1] - times[0]) if count >= 2 else 0.0,
            "x": (min(xs), max(xs)),
            "y": (min(ys), max(ys)),
            "pressure": (min(ps), max(ps)),
        }
        strokes.append(strikes)

    if offset != len(raw):
        fail(f"лишние байты в конце: {len(raw) - offset}")
    if sum(s["count"] for s in strokes) != sample_count:
        fail("счётчик сэмплов в заголовке не совпал с суммой по штрихам")

    return width, height, strokes


def main():
    if len(sys.argv) != 2:
        fail("нужен ровно один аргумент — путь к дампу")

    path = sys.argv[1]
    width, height, strokes = read(path)
    if not strokes:
        fail("в дампе нет ни одного штриха")

    total_samples = sum(s["count"] for s in strokes)
    by_kind = {}
    for s in strokes:
        by_kind.setdefault(s["kind"], []).append(s)

    names = ", ".join(f"{KINDS.get(k, k)} {len(v)}" for k, v in sorted(by_kind.items()))
    print(f"R2: дамп {path}: версия {VERSION}, штрихов {len(strokes)} ({names}), "
          f"сэмплов {total_samples}, вид {width:.0f}x{height:.0f}")

    for kind, group in sorted(by_kind.items()):
        samples = sum(s["count"] for s in group)
        duration = sum(s["duration"] for s in group)
        delivered = sum(s["delivered"] for s in group)
        predicted = sum(s["predicted"] for s in group)
        if duration <= 0:
            fail(f"{KINDS.get(kind, kind)}: нулевая длительность, частоту не посчитать")
        x_lo = min(s["x"][0] for s in group)
        x_hi = max(s["x"][1] for s in group)
        y_lo = min(s["y"][0] for s in group)
        y_hi = max(s["y"][1] for s in group)
        p_lo = min(s["pressure"][0] for s in group)
        p_hi = max(s["pressure"][1] for s in group)
        print(f"R2: {KINDS.get(kind, kind)}: {len(group)} штрихов, {samples} сэмплов, "
              f"{duration:.2f} с, {samples / duration:.1f} сэмпл/с coalesced, "
              f"{delivered / duration:.1f} событий/с, {predicted / duration:.1f} predicted/с, "
              f"×{samples / delivered:.1f} сэмплов на событие")
        print(f"R2: {KINDS.get(kind, kind)}: область x {x_lo:.1f}…{x_hi:.1f}, y {y_lo:.1f}…{y_hi:.1f}, "
              f"давление {p_lo:.2f}…{p_hi:.2f}")

    kinds = {s["kind"] for s in strokes}
    if 0 not in kinds or 1 not in kinds:
        fail(f"нужны и перо, и палец; в дампе: {sorted(KINDS.get(k, k) for k in kinds)}")

    if any(s["kind"] == 1 and s["delivered"] >= s["count"] // 2 for s in strokes):
        print("R2: ВНИМАНИЕ: у пера coalesced почти не отличается от доставленных событий")

    print("R2: ПРИЁМКА ПРОЙДЕНА")


if __name__ == "__main__":
    main()
