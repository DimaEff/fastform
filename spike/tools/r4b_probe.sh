#!/bin/bash
# R4b: режим сравнения на живой руке — наша задержка числом, без камеры.
#
# Приложение ставит две полосы («наши» и PencilKit) и запускается с `-r4d`: человек рисует
# пером в полосе «наши» 25 штрихов, ячейка закрывается сама (полосы очищаются, предсказание
# кончика включается), затем ещё 25. Каждый кадр нашей полосы пишет в журнал пару
# «сэмпл → presentedTime» и время кончика; PencilKit не трогается.
#
# Скрипт: запускает установленную Release-сборку с консолью, ждёт строку «R4d: конец»
# (потолок CEILING секунд), забирает session.log, снимает экран.
#
# usage: DEVICE=… tools/r4b_probe.sh        (установка — `make install CONFIG=Release`)
#
# Артефакты: logs/r4b/{session.log,console.log,screen.png,failure.txt?}
set -u

BUNDLE=dev.fastform.spike
DEVICE=${DEVICE:-00008122-000C184022DA801C}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DIR="$ROOT/logs/r4b"
CEILING=${CEILING:-900}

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
mkdir -p "$DIR" "$ROOT/reports"

# Экран мог погаснуть до запуска: приложение держит его само, но после автоблокировки
# первый кадр сцены приходит не сразу.
xcrun devicectl device capture screenshot --device "$DEVICE" --destination /tmp/r4b-wake.png \
    >/dev/null 2>&1 || true

stop_app
sleep 3
echo "R4b: запуск, потолок $CEILING с; человеку рисовать пером в полосе «наши»"
# Журнал приложения дописывается между запусками: без -r5-reset маркеры R4d прошлой
# сессии остаются в session.log, и приёмка видит каждый маркер дважды (живой прогон
# 2026-12-05). -r5-reset чистит журнал на старте — сессия считается с чистого листа.
xcrun devicectl device process launch --device "$DEVICE" --activate --console \
    "$BUNDLE" -- -r4-compare -r4d -r5-reset > "$DIR/console.log" 2>&1 &
CONSOLE_PID=$!

START=$(date +%s)
FINISHED=0
while :; do
    sleep 3
    NOW=$(date +%s)
    if grep -q "R4d: конец" "$DIR/console.log" 2>/dev/null; then
        FINISHED=1
        break
    fi
    if ! kill -0 "$CONSOLE_PID" 2>/dev/null; then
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
echo "R4b: прошло ${ELAPSED} с, строка «конец»: $( [ "$FINISHED" = 1 ] && echo да || echo нет )"

xcrun devicectl device capture screenshot --device "$DEVICE" --destination "$DIR/screen.png" \
    >/dev/null 2>&1 || echo "R4b: снимок не снялся"
stop_app
kill "$CONSOLE_PID" >/dev/null 2>&1 || true

pull session.log "$DIR/session.log" || echo "R4b: session.log не забрался"

if [ "$FINISHED" != 1 ]; then
    {
        echo "R4d: конец не появился за ${CEILING} с (прошло ${ELAPSED} с)"
        echo "последние строки консоли:"
        tail -20 "$DIR/console.log" 2>/dev/null || echo "консоли нет"
    } > "$DIR/failure.txt"
    echo "R4b: прогон не закончен — записан failure.txt"
    exit 1
fi

ls -l "$DIR"
