#!/usr/bin/env python3
"""R12: запустить команду и записать её время в файл.

Нужен, чтобы мерить сборку, не примешивая к времени запуск интерпретатора: интервал
берётся вокруг самого процесса сборки.

    python3 -I r12_time.py out.txt -- cargo build --release
"""

import subprocess
import sys
import time


def main(argv: list[str]) -> int:
    if len(argv) < 4 or argv[2] != "--":
        print("использование: r12_time.py <файл> -- <команда...>", file=sys.stderr)
        return 2
    out_path = argv[1]
    command = argv[3:]

    started = time.monotonic()
    result = subprocess.run(command)
    elapsed = time.monotonic() - started

    if result.returncode != 0:
        print(f"команда завершилась с кодом {result.returncode}", file=sys.stderr)
        return result.returncode

    with open(out_path, "w", encoding="utf-8") as out:
        out.write(f"{elapsed:.3f}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
