#!/bin/bash
# R13c: выдаёт ли система немедленный показ на звене сцены — один запуск, человек рисует пером.
#
# Приложение ставит полноэкранную `PKCanvasView` и пассивное звено сцены
# `UIUpdateLink(windowScene:)`. Человек рисует длинные кривые; каждая ячейка закрывается сама на
# 300-м кадре штриха. Если в пассивной ячейке A ни одного кадра с «покажем немедленно»,
# проба сама переключается на B (заявка на немедленный показ). Каждая строка пишется после
# коммита `CATransaction` и несёт два разных свидетеля: `наша_заявка` (наше состояние) и
# `перечитано` (ответ геттера; на этом iPadOS он отдаёт 0 всегда — см. runs/R13c-…).
#
# Скрипт: ставит Release-сборку, запускает с консолью, ждёт строку «R13c: конец» (потолок CEILING
# секунд), забирает r13c-probe.csv и session.log, снимает экран.
#
# usage: tools/r13c_probe.sh
#
# Артефакты: logs/r13c/{r13c-probe.csv,session.log,console.log,screen.png,failure.txt?}
#            и копия журнала в reports/r13c-probe.csv.
set -u

BUNDLE=dev.fastform.spike
DEVICE=${DEVICE:-00008122-000C184022DA801C}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DIR="$ROOT/logs/r13c"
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

# Экран мог погаснуть: проба его держит, но до запуска автоблокировка уже могла сработать,
# и тогда сцена неактивна — обновлений не будет вовсе.
xcrun devicectl device capture screenshot --device "$DEVICE" --destination /tmp/r13c-wake.png \
    >/dev/null 2>&1 || true

stop_app
sleep 3
echo "R13c: запуск, потолок $CEILING с; человеку рисовать пером в канве"
xcrun devicectl device process launch --device "$DEVICE" --activate --console \
    "$BUNDLE" -- -r13c-reset -r13c-probe > "$DIR/console.log" 2>&1 &
CONSOLE_PID=$!

START=$(date +%s)
FINISHED=0
while :; do
    sleep 3
    NOW=$(date +%s)
    if grep -q "R13c: конец" "$DIR/console.log" 2>/dev/null; then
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
echo "R13c: прошло ${ELAPSED} с, строка «конец»: $( [ "$FINISHED" = 1 ] && echo да || echo нет )"

xcrun devicectl device capture screenshot --device "$DEVICE" --destination "$DIR/screen.png" \
    >/dev/null 2>&1 || echo "R13c: снимок не снялся"
stop_app
kill "$CONSOLE_PID" >/dev/null 2>&1 || true

if pull r13c-probe.csv "$DIR/r13c-probe.csv"; then
    echo "R13c: r13c-probe.csv — строк $(($(wc -l < "$DIR/r13c-probe.csv") - 1))"
    cp "$DIR/r13c-probe.csv" "$ROOT/reports/r13c-probe.csv"
else
    echo "R13c: r13c-probe.csv не забрался"
fi
pull session.log "$DIR/session.log" || echo "R13c: session.log не забрался"

if [ "$FINISHED" != 1 ]; then
    {
        echo "R13c: строка «R13c: конец» не появилась за ${CEILING} с (прошло ${ELAPSED} с)"
        echo "последние строки консоли:"
        tail -20 "$DIR/console.log" 2>/dev/null || echo "консоли нет"
    } > "$DIR/failure.txt"
    echo "R13c: прогон не закончен — записан failure.txt"
    exit 1
fi

ls -l "$DIR"
