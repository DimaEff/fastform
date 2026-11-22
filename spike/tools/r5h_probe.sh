#!/bin/bash
# R5h: проба «только прогрев». Воспроизводит остановку R5g без человека и без живого ввода:
# приложение запускается с `-r5-warm-only <с>` и просто прогревается. Журнал сторожа
# (`R5h: …`) показывает по строке раз в 10 с, идёт ли тик дисплея, активна ли сцена и что
# с окном. В конце снимается экран: снимок отвечает, не висит ли на экране системное окно
# и не погас ли экран вовсе.
#
# usage: WAIT=280 tools/r5h_probe.sh <имя-варианта> <секунды-прогрева>
#   WAIT=280 tools/r5h_probe.sh r5h-warm-only 240
#
# Артефакты: logs/<имя-варианта>/{session.log,screen.png}.
set -u

VARIANT=${1:?нужно имя варианта}
SECONDS_WARM=${2:?нужно число секунд прогрева}

BUNDLE=dev.fastform.spike
DEVICE=${DEVICE:-00008122-000C184022DA801C}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT="$ROOT/logs/$VARIANT"
WAIT=${WAIT:-280}

echo "R5h: вариант $VARIANT, только прогрев ${SECONDS_WARM} с, ждём ${WAIT} с"

xcrun devicectl device capture screenshot --device "$DEVICE" --destination /tmp/r5h-wake.png \
    >/dev/null 2>&1 || true

pid=$(xcrun devicectl device info processes --device "$DEVICE" 2>/dev/null \
    | grep -i FastFormSpike | awk '{print $1; exit}')
if [ -n "${pid:-}" ]; then
    xcrun devicectl device process terminate --device "$DEVICE" --pid "$pid" >/dev/null 2>&1 || true
    sleep 2
fi

xcrun devicectl device process launch --device "$DEVICE" --terminate-existing "$BUNDLE" \
    -- -r5-reset -r5-warm-only "$SECONDS_WARM" >/dev/null || {
        echo "R5h: запуск не удался"; exit 1; }

sleep "$WAIT"

rm -rf "$OUT"
mkdir -p "$OUT"
# Снимок — до остановки приложения: он показывает, что было на экране в момент остановки.
xcrun devicectl device capture screenshot --device "$DEVICE" --destination "$OUT/screen.png" \
    >/dev/null 2>&1 || echo "R5h: снимок не снялся"

pid=$(xcrun devicectl device info processes --device "$DEVICE" 2>/dev/null \
    | grep -i FastFormSpike | awk '{print $1; exit}')
if [ -n "${pid:-}" ]; then
    xcrun devicectl device process terminate --device "$DEVICE" --pid "$pid" >/dev/null 2>&1 || true
    sleep 3
fi

xcrun devicectl device copy from --device "$DEVICE" \
    --domain-type appDataContainer --domain-identifier "$BUNDLE" \
    --source Documents/spike/session.log --destination "$OUT/session.log" >/dev/null 2>&1 || {
        echo "R5h: журнал не забрался"; exit 1; }

ls -l "$OUT"
