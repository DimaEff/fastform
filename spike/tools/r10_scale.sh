#!/bin/bash
# R10: масштаб документа — без человека.
#
# Один запуск `-r10-reset -r10-scale`: приложение само собирает документы 1k/10k/50k/1m, гоняет
# камеру по четырём фазам для четырёх вариантов отправки, затем длинный штрих по native и wasm.
# Скрипт ждёт строку «R10: конец» в консоли (потолок — CEILING секунд), потом забирает CSV.
#
# usage: tools/r10_scale.sh
#
# Артефакты: logs/r10/{r10-frames.csv,r10-docs.csv,r10-stroke.csv,session.log,console.log,
#                       screen.png,failure.txt?}
set -u

BUNDLE=dev.fastform.spike
DEVICE=${DEVICE:-00008122-000C184022DA801C}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DIR="$ROOT/logs/r10"
CEILING=${CEILING:-2400}

stop_app() {
    local pid
    pid=$(xcrun devicectl device info processes --device "$DEVICE" 2>/dev/null \
        | grep -i FastFormSpike | awk '{print $1; exit}')
    if [ -n "${pid:-}" ]; then
        xcrun devicectl device process terminate --device "$DEVICE" --pid "$pid" \
            >/dev/null 2>&1 || true
        sleep 2
    fi
}

pull() { # <файл на устройстве> <куда>
    xcrun devicectl device copy from --device "$DEVICE" \
        --domain-type appDataContainer --domain-identifier "$BUNDLE" \
        --source "Documents/spike/$1" --destination "$2" >/dev/null 2>&1
}

rm -rf "$DIR"
mkdir -p "$DIR"

# Экран мог погаснуть: с погасшим экраном кадры не показываются (`presentedTime` = 0), а прогон
# считает стоимость только по показанным кадрам.
xcrun devicectl device capture screenshot --device "$DEVICE" --destination /tmp/r10-wake.png \
    >/dev/null 2>&1 || true

stop_app
sleep 3
echo "R10: запуск, потолок $CEILING с"
xcrun devicectl device process launch --device "$DEVICE" --activate --console \
    "$BUNDLE" -- -r10-reset -r10-scale > "$DIR/console.log" 2>&1 &
CONSOLE_PID=$!

START=$(date +%s)
FINISHED=0
while :; do
    sleep 2
    NOW=$(date +%s)
    if grep -q "R10: конец" "$DIR/console.log" 2>/dev/null; then
        FINISHED=1
        break
    fi
    if ! kill -0 "$CONSOLE_PID" 2>/dev/null; then
        # Процесс живёт, а консоль отвалилась — ждём по времени, а не по строке.
        if ! xcrun devicectl device info processes --device "$DEVICE" 2>/dev/null \
            | grep -qi FastFormSpike; then
            break
        fi
    fi
    if [ $((NOW - START)) -ge "$CEILING" ]; then
        break
    fi
done
ELAPSED=$(( $(date +%s) - START ))
echo "R10: прошло ${ELAPSED} с, строка «конец»: $( [ "$FINISHED" = 1 ] && echo да || echo нет )"

xcrun devicectl device capture screenshot --device "$DEVICE" --destination "$DIR/screen.png" \
    >/dev/null 2>&1 || echo "R10: снимок не снялся"
stop_app
kill "$CONSOLE_PID" >/dev/null 2>&1 || true

for f in r10-frames.csv r10-docs.csv r10-stroke.csv; do
    if pull "$f" "$DIR/$f"; then
        echo "R10: $f — $(($(wc -l < "$DIR/$f") - 1)) строк"
    else
        echo "R10: $f не забрался"
    fi
done
pull session.log "$DIR/session.log" || echo "R10: session.log не забрался"

if [ "$FINISHED" != 1 ]; then
    {
        echo "R10: строка «R10: конец» не появилась за ${CEILING} с (прошло ${ELAPSED} с)"
        echo "последние строки консоли:"
        tail -20 "$DIR/console.log" 2>/dev/null || echo "консоли нет"
    } > "$DIR/failure.txt"
    echo "R10: прогон не закончен — записан failure.txt"
fi

ls -l "$DIR"
