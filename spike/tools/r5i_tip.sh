#!/bin/bash
# R5i/R5j: короткая сессия кончика — реплей (разогрев и проверка прибора) и одна живая ячейка,
# в которой виды кончика чередуются по штрихам. Человек рисует один раз.
#
# usage: tools/r5i_tip.sh <имя-варианта> [доп. аргументы приложения …]
#   WAIT=300 tools/r5i_tip.sh r5i-tip                     # R5i: PREDICT=alternate
#   WAIT=300 PREDICT=cycle3 tools/r5i_tip.sh r5j-tip      # R5j: real → sys → own
#
# Артефакты: logs/<имя-варианта>/{latency.csv,session.log,trace.csv,tip.csv,console.log}.
set -u

VARIANT=${1:?нужно имя варианта}
shift || true

BUNDLE=dev.fastform.spike
DEVICE=${DEVICE:-00008122-000C184022DA801C}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT="$ROOT/logs/$VARIANT"
# Реплей ~15 с, затем живая ячейка: ожидание касания (человек у экрана), до 60 с рисования,
# закрытие кадрами, запас. 300 с хватает с двойным запасом.
WAIT=${WAIT:-300}
PREDICT=${PREDICT:-alternate}

echo "R5i: вариант $VARIANT, сессия -r5-session-tip -r5-predict $PREDICT, ждём ${WAIT} с"
echo "R5i: аргументы: $*"

# Разбудить устройство: с погасшим экраном запуск может не дойти до кадра.
xcrun devicectl device capture screenshot --device "$DEVICE" --destination /tmp/r5i-wake.png \
    >/dev/null 2>&1 || true

# Приложение могло остаться с прошлого запуска: launch по живому процессу только активирует его,
# и старые аргументы остаются в силе (R5, «Что не получилось»).
pid=$(xcrun devicectl device info processes --device "$DEVICE" 2>/dev/null \
    | grep -i FastFormSpike | awk '{print $1; exit}')
if [ -n "${pid:-}" ]; then
    xcrun devicectl device process terminate --device "$DEVICE" --pid "$pid" >/dev/null 2>&1 || true
    sleep 2
fi

# Журнал снаружи, с временными метками: свой журнал пишется без времени, и по нему не видно,
# с какой частотой шли строки — а именно это отличает «встал тик» от «встал процесс» (R5h).
mkdir -p "$OUT"
: > "$OUT/console.log"
xcrun devicectl device process launch --device "$DEVICE" --terminate-existing --console "$BUNDLE" \
    -- -r5-reset -r5-session-tip -r5-predict "$PREDICT" "$@" > "$OUT/console.log" 2>&1 &
CONSOLE_PID=$!
sleep 3
if ! kill -0 "$CONSOLE_PID" 2>/dev/null && ! grep -q . "$OUT/console.log"; then
    echo "R5h: поток консоли не поднялся, запуск без него"
    xcrun devicectl device process launch --device "$DEVICE" --terminate-existing "$BUNDLE" \
        -- -r5-reset -r5-session-tip -r5-predict "$PREDICT" "$@" >/dev/null || {
            echo "R5i: запуск не удался"; exit 1; }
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
for name in latency.csv session.log trace.csv tip.csv; do
    xcrun devicectl device copy from --device "$DEVICE" \
        --domain-type appDataContainer --domain-identifier "$BUNDLE" \
        --source "Documents/spike/$name" --destination "$OUT/$name" >/dev/null 2>&1 \
        || missing="$missing $name"
done
if [ -n "$missing" ]; then
    echo "R5i: не удалось забрать:$missing"
    exit 1
fi

ls -l "$OUT"
