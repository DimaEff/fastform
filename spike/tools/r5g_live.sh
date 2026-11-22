#!/bin/bash
# R5g: живая сессия R5 в схеме `guarded` — человек только рисует, приложение проходит 9 шагов
# (реплеи, прогрев, четыре живые ячейки, каждая начинается с первого касания пером).
#
# usage: tools/r5g_live.sh <имя-варианта> [доп. аргументы приложения …]
#   WAIT=600 tools/r5g_live.sh r5g-live
#
# Артефакты: logs/<имя-варианта>/{latency.csv,session.log,trace.csv,console.log}.
set -u

VARIANT=${1:?нужно имя варианта}
shift || true

BUNDLE=dev.fastform.spike
DEVICE=${DEVICE:-00008122-000C184022DA801C}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT="$ROOT/logs/$VARIANT"
WAIT=${WAIT:-600}

echo "R5g: вариант $VARIANT, сессия -r5-session, ждём ${WAIT} с"
echo "R5g: аргументы: $*"

# Разбудить устройство: с погасшим экраном запуск может не дойти до кадра.
xcrun devicectl device capture screenshot --device "$DEVICE" --destination /tmp/r5g-wake.png \
    >/dev/null 2>&1 || true

# Приложение могло остаться с прошлого запуска: launch по живому процессу только активирует его,
# и старые аргументы остаются в силе (R5, «Что не получилось»).
pid=$(xcrun devicectl device info processes --device "$DEVICE" 2>/dev/null \
    | grep -i FastFormSpike | awk '{print $1; exit}')
if [ -n "${pid:-}" ]; then
    xcrun devicectl device process terminate --device "$DEVICE" --pid "$pid" >/dev/null 2>&1 || true
    sleep 2
fi

# R5h: журнал снаружи, с временными метками. Свой журнал пишется без времени, и по нему не видно,
# с какой частотой шли строки — а именно это отличает «встал тик» от «встал процесс».
# `--console` отдаёт то же, что процесс пишет в `NSLog`, с временем на каждой строке.
mkdir -p "$OUT"
: > "$OUT/console.log"
xcrun devicectl device process launch --device "$DEVICE" --terminate-existing --console "$BUNDLE" \
    -- -r5-reset -r5-session "$@" > "$OUT/console.log" 2>&1 &
CONSOLE_PID=$!
sleep 3
if ! kill -0 "$CONSOLE_PID" 2>/dev/null && ! grep -q . "$OUT/console.log"; then
    # Поток консоли не поднялся — запускаем как раньше, но без машинного времени строк.
    echo "R5h: поток консоли не поднялся, запуск без него"
    xcrun devicectl device process launch --device "$DEVICE" --terminate-existing "$BUNDLE" \
        -- -r5-reset -r5-session "$@" >/dev/null || {
            echo "R5g: запуск не удался"; exit 1; }
fi

sleep "$WAIT"

# Приложение останавливается ДО копирования: на живом процессе файловый канал рвётся на файле
# больше мегабайта («peer closed the file service data channel»), и вариант терялся целиком.
pid=$(xcrun devicectl device info processes --device "$DEVICE" 2>/dev/null \
    | grep -i FastFormSpike | awk '{print $1; exit}')
if [ -n "${pid:-}" ]; then
    xcrun devicectl device process terminate --device "$DEVICE" --pid "$pid" >/dev/null 2>&1 || true
    sleep 3
fi
wait "$CONSOLE_PID" 2>/dev/null || true

missing=""
for name in latency.csv session.log trace.csv; do
    xcrun devicectl device copy from --device "$DEVICE" \
        --domain-type appDataContainer --domain-identifier "$BUNDLE" \
        --source "Documents/spike/$name" --destination "$OUT/$name" >/dev/null 2>&1 \
        || missing="$missing $name"
done
if [ -n "$missing" ]; then
    echo "R5g: не удалось забрать:$missing"
    exit 1
fi

ls -l "$OUT"
