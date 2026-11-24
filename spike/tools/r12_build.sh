#!/bin/bash
# R12: сборка композиции из ядра и 30 плагинов (W7).
#
# Один раз начисто и три раза инкрементально, каждый раз правится тело другого плагина.
# Пишет reports/r12-build.csv: прогон, вид сборки, изменённый плагин, секунды.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT=$(pwd)
mkdir -p reports logs/r12

LOG=logs/r12/build.log
exec > >(tee "$LOG") 2>&1

CSV=reports/r12-build.csv
printf 'прогон,вид_сборки,изменённый_плагин,секунды\n' > "$CSV"

TIME_FILE=$(mktemp)
trap 'rm -f "$TIME_FILE"' EXIT

# Меняет константу в теле плагина на +0.5 от текущей: правка гарантированно есть, даже если
# скрипт запускают второй раз подряд на уже изменённом дереве.
edit_plugin() {
    local number=$1
    python3 -I - "$number" <<'PY'
import re
import sys

number = sys.argv[1]
path = f"compose/plugin{number}/src/lib.rs"
text = open(path, encoding="utf-8").read()
match = re.search(r"x \+ (\d+\.\d+)", text)
if not match:
    raise SystemExit(f"в {path} не нашлось ровно одного тела")
value = float(match.group(1)) + 0.5
text = text[: match.start(1)] + f"{value}" + text[match.end(1) :]
open(path, "w", encoding="utf-8").write(text)
PY
}

# Возвращает исходное тело `x + N.0`, чтобы прогон не оставлял за собой правок.
restore_plugin() {
    local number=$1
    local value=$2
    python3 -I - "$number" "$value" <<'PY'
import re
import sys

number, value = sys.argv[1], sys.argv[2]
path = f"compose/plugin{number}/src/lib.rs"
text = open(path, encoding="utf-8").read()
text, count = re.subn(r"x \+ \d+\.\d+", f"x + {value}", text)
if count != 1:
    raise SystemExit(f"в {path} не нашлось ровно одного тела: {count}")
open(path, "w", encoding="utf-8").write(text)
PY
}

echo "== чистая сборка =="
cargo clean --manifest-path compose/Cargo.toml
python3 -I tools/r12_time.py "$TIME_FILE" -- \
    cargo build --manifest-path compose/Cargo.toml --release
CLEAN=$(cat "$TIME_FILE")
printf 'чистая,чистая,,%s\n' "$CLEAN" >> "$CSV"
echo "чистая сборка: ${CLEAN} с"

for round in 1 2 3; do
    plugin=$(printf '%02d' $((round * 7)))
    echo
    echo "== инкрементальная сборка $round: plugin${plugin} =="
    edit_plugin "$plugin"
    python3 -I tools/r12_time.py "$TIME_FILE" -- \
        cargo build --manifest-path compose/Cargo.toml --release
    SECONDS_SPENT=$(cat "$TIME_FILE")
    printf 'инкрементальная %s,инкрементальная,plugin%s,%s\n' "$round" "$plugin" "$SECONDS_SPENT" >> "$CSV"
    echo "инкрементальная $round: ${SECONDS_SPENT} с"
done

echo
echo "== возврат тел плагинов =="
for round in 1 2 3; do
    plugin=$(printf '%02d' $((round * 7)))
    restore_plugin "$plugin" "$((10#$plugin)).0"
done
cargo build --manifest-path compose/Cargo.toml --release >/dev/null
echo "тела плагинов возвращены, сборка после возврата: код 0"

echo
column -s, -t < "$CSV" || cat "$CSV"
