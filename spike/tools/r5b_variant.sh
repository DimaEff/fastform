#!/bin/bash
# R5b: один вариант прогона реплеев на устройстве — запуск, ожидание сессии, забор артефактов.
# Человек не нужен: сессия `-r5-replay-suite` проходит сама.
#
# usage: tools/r5b_variant.sh <имя-варианта> [доп. аргументы приложения …]
#   tools/r5b_variant.sh demand -r5-frame demand
#
# Ждёт столько, сколько нужно сессии: 4 реплея по ~17 с плюс прогрев (`-r5-warm`, по умолчанию 180 с).
# Для длинных сессий (R5c: ячейки в ритме дампа идут по 100+ с) — добавочное ожидание:
#   WAIT_EXTRA=700 tools/r5b_variant.sh rhythm-180 -r5-rhythm recorded -r5-events 3508
# Артефакты: logs/<имя-варианта>/latency.csv, logs/<имя-варианта>/session.log.
set -u

VARIANT=${1:?нужно имя варианта}
shift || true

BUNDLE=dev.fastform.spike
DEVICE=${DEVICE:-00008122-000C184022DA801C}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT="$ROOT/logs/$VARIANT"

warm=180
for ((i = 1; i <= $#; i++)); do
    if [ "${!i}" = "-r5-warm" ]; then
        j=$((i + 1)); warm=${!j}
    fi
done
# 4 ячейки по 1000 событий на 60 Гц ≈ 4×17 с, плюс прогрев и по 5 с запаса на ячейку.
wait_s=$((warm + 120 + ${WAIT_EXTRA:-0}))

echo "R5b: вариант $VARIANT, прогрев ${warm} с, ждём ${wait_s} с"
echo "R5b: аргументы: $*"

# Разбудить устройство: с погасшим экраном запуск приложения может не дойти до кадра.
xcrun devicectl device capture screenshot --device "$DEVICE" --destination /tmp/r5b-wake.png \
    >/dev/null 2>&1 || true

# Приложение могло остаться с прошлого варианта: launch по уже запущенному процессу только
# активирует его, и старые аргументы остаются в силе (R5, «Что не получилось»).
pid=$(xcrun devicectl device info processes --device "$DEVICE" 2>/dev/null \
    | grep -i FastFormSpike | awk '{print $1; exit}')
if [ -n "${pid:-}" ]; then
    xcrun devicectl device process terminate --device "$DEVICE" --pid "$pid" >/dev/null 2>&1 || true
    sleep 2
fi

# `-r5-reset` чистит CSV и журнал на устройстве, чтобы вариант не смешивался с предыдущим.
xcrun devicectl device process launch --device "$DEVICE" --terminate-existing "$BUNDLE" \
    -- -r5-reset -r5-replay-suite "$@" >/dev/null || {
        echo "R5b: запуск не удался"; exit 1; }

sleep "$wait_s"

# Приложение останавливается ДО копирования: на живом процессе файловый канал рвётся на файле
# больше мегабайта («peer closed the file service data channel»), и вариант терялся целиком.
pid=$(xcrun devicectl device info processes --device "$DEVICE" 2>/dev/null \
    | grep -i FastFormSpike | awk '{print $1; exit}')
if [ -n "${pid:-}" ]; then
    xcrun devicectl device process terminate --device "$DEVICE" --pid "$pid" >/dev/null 2>&1 || true
    sleep 3
fi

rm -rf "$OUT"
mkdir -p "$OUT"
partial=0
for name in latency.csv session.log; do
    xcrun devicectl device copy from --device "$DEVICE" \
        --domain-type appDataContainer --domain-identifier "$BUNDLE" \
        --source "Documents/spike/$name" --destination "$OUT/$name" >/dev/null 2>&1 || partial=1
done
if [ "$partial" = 1 ]; then
    echo "R5b: не удалось забрать файлы"; exit 1
fi

ls -l "$OUT"
