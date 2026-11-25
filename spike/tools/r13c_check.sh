#!/bin/bash
# R13c: отрицательный контроль геттера `wantsImmediatePresentation` без человека.
#
# Ставит приложение с `-r13c-check -r13c-check-request`: звено сцены, заявка на немедленный
# показ выставляется сразу при старте, вместо штриха — свои обновления сцены (2 с). Журнал
# `r13c-check.csv` обязан показать `наша_заявка` = 1 и `перечитано` = 0 во всех строках: это и
# есть доказательство, что нулевая колонка живого журнала — свойство геттера, а не отсутствие
# заявки. В живые данные не входит.
#
# usage: tools/r13c_check.sh
#
# Артефакты: reports/r13c-check.csv, logs/r13c-check/check-console.log
#
# Живёт в своей папке, а не в logs/r13c: прогонщик `tools/r13c_probe.sh` сносит logs/r13c
# целиком (`rm -rf`), и консоль контроля прежнего прогона пропадала молча (нашла проверка V2).
set -u

BUNDLE=dev.fastform.spike
DEVICE=${DEVICE:-00008122-000C184022DA801C}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DIR="$ROOT/logs/r13c-check"
mkdir -p "$DIR" "$ROOT/reports"

pid=$(xcrun devicectl device info processes --device "$DEVICE" 2>/dev/null \
    | grep -i FastFormSpike | awk '{print $1; exit}')
if [ -n "${pid:-}" ]; then
    xcrun devicectl device process terminate --device "$DEVICE" --pid "$pid" \
        >/dev/null 2>&1 || true
    sleep 2
fi

echo "R13c: контроль геттера, ~3 с без человека"
(xcrun devicectl device process launch --device "$DEVICE" --activate --terminate-existing \
    --console "$BUNDLE" -- -r13c-check -r13c-check-request -r13c-reset \
    > "$DIR/check-console.log" 2>&1 &)
sleep 12

if xcrun devicectl device copy from --device "$DEVICE" \
    --domain-type appDataContainer --domain-identifier "$BUNDLE" \
    --source Documents/spike/r13c-check.csv --destination "$ROOT/reports/r13c-check.csv" \
    >/dev/null 2>&1; then
    echo "R13c: контроль — строк $(($(wc -l < "$ROOT/reports/r13c-check.csv") - 2))"
else
    echo "R13c: контрольный журнал не забрался"
    exit 1
fi
grep -a "R13c" "$DIR/check-console.log" || true
