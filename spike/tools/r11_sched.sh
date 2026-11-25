#!/bin/bash
# R11: две схемы кадра в одном прогоне — без человека.
#
# Один запуск `-r11-reset -r11-suite`: приложение строит расписание ввода из дампа R2 (первое
# событие штриха — один сэмпл, дальше пачки по четыре, времена из дампа), проигрывает его трижды
# по 1000 событий — схема A, схема B, снова A — и закрывается строкой «R11: конец».
#
# Скрипт: кладёт дамп в контейнер (если его там нет), ставит Release-сборку, запускает с консолью,
# ждёт строку конца (потолок CEILING секунд), забирает latency.csv и r11-frames.csv.
#
# usage: tools/r11_sched.sh
#
# Артефакты: logs/r11/{latency.csv,r11-frames.csv,session.log,console.log,screen.png,failure.txt?}
set -u

BUNDLE=dev.fastform.spike
DEVICE=${DEVICE:-00008122-000C184022DA801C}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
# R11b идёт тем же скриптом: меняются только аргументы запуска и папка артефактов, чтобы
# числа R11 не смешались с числами R11b и не перезаписались.
TAG=${TAG:-r11}
SUITE=${SUITE:--r11-suite}
DIR="$ROOT/logs/$TAG"
CEILING=${CEILING:-1200}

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

# Дамп нужен в контейнере: расписание строится из него. Копия идёт каждый раз — файл маленький,
# а «дамп не тот» не должно быть причиной молчаливого отказа.
xcrun devicectl device copy to --device "$DEVICE" \
    --domain-type appDataContainer --domain-identifier "$BUNDLE" \
    --source "$ROOT/dumps/s02.f32dump" --destination Documents/spike/s02.f32dump \
    >/dev/null 2>&1 || echo "R11: дамп не скопировался — если его нет в контейнере, прогон не начнётся"

# Экран мог погаснуть: без показа `presentedTime` придёт нулём, и задержку не измерить.
xcrun devicectl device capture screenshot --device "$DEVICE" --destination /tmp/r11-wake.png \
    >/dev/null 2>&1 || true

stop_app
sleep 3
echo "R11: запуск, потолок $CEILING с"
xcrun devicectl device process launch --device "$DEVICE" --activate --console \
    "$BUNDLE" -- -r11-reset "$SUITE" > "$DIR/console.log" 2>&1 &
CONSOLE_PID=$!

START=$(date +%s)
FINISHED=0
while :; do
    sleep 2
    NOW=$(date +%s)
    if grep -q "R11: конец" "$DIR/console.log" 2>/dev/null; then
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
echo "R11: прошло ${ELAPSED} с, строка «конец»: $( [ "$FINISHED" = 1 ] && echo да || echo нет )"

xcrun devicectl device capture screenshot --device "$DEVICE" --destination "$DIR/screen.png" \
    >/dev/null 2>&1 || echo "R11: снимок не снялся"
stop_app
kill "$CONSOLE_PID" >/dev/null 2>&1 || true

for f in latency.csv r11-frames.csv; do
    if pull "$f" "$DIR/$f"; then
        echo "R11: $f — $(($(wc -l < "$DIR/$f") - 1)) строк"
    else
        echo "R11: $f не забрался"
    fi
done
pull session.log "$DIR/session.log" || echo "R11: session.log не забрался"

if [ "$FINISHED" != 1 ]; then
    {
        echo "R11: строка «R11: конец» не появилась за ${CEILING} с (прошло ${ELAPSED} с)"
        echo "последние строки консоли:"
        tail -20 "$DIR/console.log" 2>/dev/null || echo "консоли нет"
    } > "$DIR/failure.txt"
    echo "R11: прогон не закончен — записан failure.txt"
fi

ls -l "$DIR"
