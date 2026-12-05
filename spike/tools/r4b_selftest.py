#!/usr/bin/env python3
"""R4b: самопроверка приёмки `r4b_stats.py` на синтетических журналах.

Строит журнал, который приёмка обязана принять, и журналы с порчами, которые она обязана
отклонить с кодом 1 и словом «ОТКАЗ». Ничего с устройства не читает.

usage: python3 -I tools/r4b_selftest.py
"""
import os
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
STATS = os.path.join(ROOT, "tools", "r4b_stats.py")

MARK_A = "R4d: ячейка A — 25 штрихов, предсказание выключено"
MARK_B = "R4d: ячейка B — предсказание кончика включено"
MARK_END = "R4d: конец — ячейка B, 25 штрихов, предсказание кончика включено"

FRAMES_PER_STROKE = 20


def row(index, cell, stroke, delta, delta_tip=None):
    """Одна строка кадра в формате приложения (11 полей после «кадр»)."""
    if delta_tip is None:
        delta_tip = delta - 10 if cell == "B" else delta
    content = 1000.0 + index * 0.016
    presented = content + delta / 1000
    return (f"R4: presented кадр {index} штрих 1 сэмплов 10 "
            f"t_content={content:.6f} t_presented={presented:.6f} Δ={delta:.2f} "
            f"ячейка={cell} штрих_ячейки={stroke} t_tip={content:.6f} Δ_tip={delta_tip:.2f}")


def stroke_line(number):
    return f"R4: штрих {number}, сэмплов 10, t0 999.900000…1000.000000"


def build(frames=FRAMES_PER_STROKE, strokes_a=25, strokes_b=25,
          skip_stroke=None, extra_a_after_b=False, bad_delta_rows=0,
          low_frames_cell=None):
    lines = ["R4: полоса PencilKit top, задержка нашей полосы 0.0 мс, из дампа: нет, "
             "ячейки A/B: да"]
    index = 0
    for cell, count in (("A", strokes_a), ("B", strokes_b)):
        per = frames
        if low_frames_cell == cell:
            per = 5
        for stroke in range(1, count + 1):
            if skip_stroke == (cell, stroke):
                continue
            for _ in range(per):
                index += 1
                delta = 30.0 + (index % 5)
                lines.append(row(index, cell, stroke, delta))
            lines.append(stroke_line(stroke))
        if cell == "A":
            lines.append(MARK_A)
            lines.append(MARK_B)
    if extra_a_after_b:
        # Маркеры на местах, но кадр ячейки A пришёл после кадров B.
        lines.append(row(index + 1, "A", 25, 31.0))
    for i in range(bad_delta_rows):
        index += 1
        lines.append(row(index, "B", 25, 2000.0 + i))
    lines.append(MARK_END)
    return "\n".join(lines) + "\n"


def run(path):
    result = subprocess.run([sys.executable, "-I", STATS, path],
                            capture_output=True, text=True)
    return result.returncode, result.stdout + result.stderr


def main():
    checks = 0
    failures = 0

    def expect(name, text, code):
        nonlocal checks, failures
        checks += 1
        path = os.path.join(directory, f"case-{checks}.log")
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(text)
        got, output = run(path)
        if got != code or (code == 1 and "ОТКАЗ" not in output):
            failures += 1
            print(f"ПРОВАЛ: {name}: ожидался код {code}, получен {got}")
            print(output.strip()[:600])

    directory = tempfile.mkdtemp(prefix="r4b-selftest-")

    expect("годный журнал", build(), 0)
    expect("журнал с кадрами без времени",
           build().replace(MARK_B, "R4: presented кадр 0 штрих 0 — времени нет\n" + MARK_B), 0)
    expect("пропавший маркер A", build().replace(MARK_A + "\n", ""), 1)
    expect("маркер B дважды", build().replace(MARK_B, MARK_B + "\n" + MARK_B), 1)
    expect("маркер конца дважды", build().replace(MARK_END, MARK_END + "\n" + MARK_END), 1)
    swapped = build().replace(MARK_A + "\n", "@@").replace(MARK_B, MARK_A).replace("@@", MARK_B)
    expect("маркеры переставлены", swapped, 1)
    expect("в ячейке A 24 штриха", build(strokes_a=24), 1)
    expect("в ячейке B 26 штрихов", build(strokes_b=26), 1)
    expect("пропущен штрих 13 в B", build(skip_stroke=("B", 13)), 1)
    expect("строка A после B", build(extra_a_after_b=True), 1)
    expect("кадров меньше 200", build(low_frames_cell="B"), 1)
    expect("задержка вне диапазона", build(bad_delta_rows=40), 1)
    good = build()
    first_a = next(line for line in good.splitlines() if "ячейка=A" in line)
    expect("в A кончик не совпал с доставленным",
           good.replace(first_a, first_a.split("Δ_tip=")[0] + "Δ_tip=99.00"), 1)
    first_b = next(line for line in good.splitlines() if "ячейка=B" in line)
    base = first_b.split("Δ_tip=")[0]
    delta = float(base.split("Δ=")[1].split()[0])
    expect("в B кончик позади доставленного",
           good.replace(first_b, base + f"Δ_tip={delta + 5:.2f}"), 1)

    # Кадр после подъёма пера на 25-м штрихе помечен 26-м — именно так записал живой прогон
    # 2026-12-05 до правки приложения (`App.swift`, номер штриха за потолком 25).
    last_b = [line for line in good.splitlines() if "ячейка=B" in line][-1]
    expect("кадр 25-го штриха помечен 26-м",
           good.replace(last_b, last_b.replace("штрих_ячейки=25", "штрих_ячейки=26")), 1)

    # Номер кадра не растёт: меняем местами две соседние строки A.
    lines = good.splitlines()
    a_positions = [i for i, line in enumerate(lines) if "ячейка=A" in line]
    lines[a_positions[3]], lines[a_positions[4]] = lines[a_positions[4]], lines[a_positions[3]]
    expect("номера кадров не растут", "\n".join(lines) + "\n", 1)

    print(f"проверок {checks}, провалов {failures}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
