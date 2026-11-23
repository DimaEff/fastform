#!/bin/bash
# R7: холодный старт и память — без человека.
#
# Этап 1: 10 запусков «с нуля» с `-r7-auto`: приложение само вставляет первый штрих и пишет
#   строку в r7-startup.csv (старт процесса → первый кадр → первый штрих).
# Этап 2: два запуска `-r7-memory N`: N штрихов по 64 сэмпла, footprint до и после.
#
# usage: tools/r7_startup.sh
#
# Артефакты: logs/r7-startup/{r7-startup.csv,session.log,screen.png},
#            logs/r7-memory/{r7-memory.csv,session.log,failure.txt?}
set -u

BUNDLE=dev.fastform.spike
DEVICE=${DEVICE:-00008122-000C184022DA801C}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
START_DIR="$ROOT/logs/r7-startup"
MEM_DIR="$ROOT/logs/r7-memory"
COLD_RUNS=${COLD_RUNS:-10}
COLD_WAIT=${COLD_WAIT:-5}
MEM_WAIT=${MEM_WAIT:-120}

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

launch() { # <аргументы приложения…>
    # `--terminate-existing` в этой паре с `--activate` оставлял приложение неактивным:
    # кадры рисовались и все до единого пропускались (`presentedTime` = 0), строка не писалась.
    # Отдельное завершение с паузой даёт нормальный старт (R7, первая попытка).
    stop_app
    xcrun devicectl device process launch --device "$DEVICE" --activate \
        "$BUNDLE" -- "$@" >/dev/null || { echo "R7: запуск не удался"; exit 1; }
}

# Экран мог погаснуть: с погасшим экраном запуск не доходит до кадра.
xcrun devicectl device capture screenshot --device "$DEVICE" --destination /tmp/r7-wake.png \
    >/dev/null 2>&1 || true

echo "R7: этап 1 — $COLD_RUNS холодных запусков"
rm -rf "$START_DIR"
mkdir -p "$START_DIR"
stop_app
sleep 3
for i in $(seq 1 "$COLD_RUNS"); do
    if [ "$i" = 1 ]; then
        launch -r7-reset -r7-auto
    else
        launch -r7-auto
    fi
    sleep "$COLD_WAIT"
    if [ "$i" = 1 ]; then
        xcrun devicectl device capture screenshot --device "$DEVICE" \
            --destination "$START_DIR/screen.png" >/dev/null 2>&1 \
            || echo "R7: снимок не снялся"
    fi
    stop_app
    sleep 3
done
pull r7-startup.csv "$START_DIR/r7-startup.csv" || {
    echo "R7: r7-startup.csv не забрался"; exit 1; }
pull session.log "$START_DIR/session.log" || echo "R7: session.log не забрался"
echo "R7: строк старта $(($(wc -l < "$START_DIR/r7-startup.csv") - 1))"
# Кадры, пропущенные компоновщиком до активации, — не ошибка; а вот «строк нет вовсе» означает,
# что приложение не дошло до кадра (системное окно поверх, экран погас) — это надо видеть сразу.
if [ "$(($(wc -l < "$START_DIR/r7-startup.csv") - 1))" -lt "$COLD_RUNS" ]; then
    {
        echo "строк старта меньше $COLD_RUNS: приложение не дошло до кадра"
        echo "последние строки журнала:"
        tail -20 "$START_DIR/session.log" 2>/dev/null || echo "журнала нет"
    } > "$START_DIR/failure.txt"
    echo "R7: строк меньше $COLD_RUNS — записан failure.txt"
fi

echo "R7: этап 2 — память 10 000 и 50 000 штрихов"
rm -rf "$MEM_DIR"
mkdir -p "$MEM_DIR"
stop_app
sleep 3
launch -r7-reset-memory -r7-memory 10000
sleep 60
stop_app
pull r7-memory.csv "$MEM_DIR/r7-memory.csv" || echo "R7: r7-memory.csv после 10k не забрался"
launch -r7-memory 50000
sleep "$MEM_WAIT"
stop_app
pull r7-memory.csv "$MEM_DIR/r7-memory.csv" || echo "R7: r7-memory.csv после 50k не забрался"
pull session.log "$MEM_DIR/session.log" || echo "R7: session.log памяти не забрался"

if ! grep -q "^2,50000," "$MEM_DIR/r7-memory.csv" 2>/dev/null; then
    {
        echo "50 000 штрихов: строки нет — приложение остановлено системой или не успело за ${MEM_WAIT} с"
        echo "последние строки журнала:"
        tail -20 "$MEM_DIR/session.log" 2>/dev/null || echo "журнала нет"
    } > "$MEM_DIR/failure.txt"
    echo "R7: 50k — отказ, записан failure.txt"
fi

ls -l "$START_DIR" "$MEM_DIR"
