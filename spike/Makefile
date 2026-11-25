# Все команды фазы S — здесь, чтобы агент не вспоминал флаги xcodebuild (plan/52 §7).
# TEAM и DEVICE задаются явно: угадывать их нельзя, ошибка стоит сессии.
SHELL := /bin/bash
export PATH := $(HOME)/.cargo/bin:$(PATH)

WS      := ws
APP     := app
SCHEME  := FastFormSpike
BUNDLE  := dev.fastform.spike
DD      := $(APP)/build
# R10: сборка Release для прогона масштаба. По умолчанию Debug — прошлые цели не меняются.
CONFIG ?= Debug
APP_PATH := $(DD)/Build/Products/$(CONFIG)-iphoneos/FastFormSpike.app

TEAM   ?=
DEVICE ?=

.PHONY: help lib wasm-module test wasm project build signed install run devices logs latency dump presentation frames pauses r6 r4 r4-stats r4-selftest r6-order r6-pair r11 pair-stats immediate immediate-stats live warm-probe prediction-stats tip tip-stats r5l r7 r10 ink-lag flash-lag side-lag order-lag r12 r12-build r13 r13b r13c r4b r11b clean

help:
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | sed 's/:.*## /\t— /'

lib: ## staticlib под устройство (aarch64-apple-ios)
	cd $(WS) && cargo build --release --quiet --target aarch64-apple-ios -p fastform-spike-ffi

wasm-module: ## R5: wasm-модуль в бандл приложения (тот же, что мерил R3)
	cd $(WS) && cargo build --release --quiet --target wasm32-unknown-unknown -p fastform-wasm
	@mkdir -p $(APP)/Resources
	cp $(WS)/target/wasm32-unknown-unknown/release/fastform_wasm.wasm $(APP)/Resources/fastform_wasm.wasm
	@echo "wasm-модуль в бандле: $$(wc -c < $(APP)/Resources/fastform_wasm.wasm) байт"

test: ## тесты API и FFI на хосте
	cd $(WS) && cargo test --quiet

golden: ## R8: побайтовое совпадение геометрии на aarch64, x86_64 и wasm32
	cd $(WS) && cargo build --release --quiet -p golden --target aarch64-apple-darwin
	cd $(WS) && cargo build --release --quiet -p golden --target x86_64-apple-darwin
	cd $(WS) && cargo build --release --quiet -p golden --target wasm32-wasip1
	cd $(WS) && ./target/aarch64-apple-darwin/release/golden > /tmp/ff-golden-arm.txt
	cd $(WS) && ./target/x86_64-apple-darwin/release/golden > /tmp/ff-golden-x86.txt
	cd $(WS) && wasmtime run target/wasm32-wasip1/release/golden.wasm > /tmp/ff-golden-wasm.txt
	@test "$$(grep -c 'fnv1a=' /tmp/ff-golden-arm.txt)" = "4" || { echo "golden: вывод пустой или неполный — diff ниже ничего бы не поймал"; exit 1; }
	@test "$$(grep -c 'vertices=0' /tmp/ff-golden-arm.txt)" = "1" || { echo "golden: кейс вне домена не отвергнут"; exit 1; }
	@diff /tmp/ff-golden-arm.txt /tmp/ff-golden-x86.txt
	@diff /tmp/ff-golden-arm.txt /tmp/ff-golden-wasm.txt
	@echo "D1-D3: геометрия совпала побайтово на aarch64 / x86_64 / wasm32"
	@cat /tmp/ff-golden-arm.txt

wasm: ## R3: wasm-модуль и замер стоимости границы против static (дамп R2, wasmi)
	cd $(WS) && cargo build --release --quiet --target wasm32-unknown-unknown -p fastform-wasm
	cd $(WS) && cargo run --release --quiet -p bench --bin bench -- ../dumps/s02.f32dump \
		target/wasm32-unknown-unknown/release/fastform_wasm.wasm ../reports/wasm.csv

project: wasm-module lib ## сгенерировать FastFormSpike.xcodeproj из project.yml
	cd $(APP) && xcodegen generate

build: project ## компиляция без подписи: проверяет, что код собирается
	cd $(APP) && xcodebuild -project $(SCHEME).xcodeproj -scheme $(SCHEME) \
		-configuration $(CONFIG) -destination 'generic/platform=iOS' \
		-derivedDataPath build CODE_SIGNING_ALLOWED=NO build -quiet

signed: project ## сборка с подписью; требует TEAM (DEVICE — чтобы профиль включал устройство)
	@test -n "$(TEAM)" || { echo "нужен TEAM: Xcode → Settings → Accounts → Team ID"; exit 1; }
	cd $(APP) && dest=$$(if [ -n "$(DEVICE)" ]; then echo "platform=iOS,id=$(DEVICE)"; \
		else echo "generic/platform=iOS"; fi); \
		xcodebuild -project $(SCHEME).xcodeproj -scheme $(SCHEME) \
		-configuration $(CONFIG) -destination "$$dest" \
		-derivedDataPath build DEVELOPMENT_TEAM=$(TEAM) -allowProvisioningUpdates build -quiet

install: signed ## установить на устройство; требует DEVICE
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	xcrun devicectl device install app --device $(DEVICE) $(APP_PATH)

run: install ## установить и запустить
	xcrun devicectl device process launch --device $(DEVICE) --console $(BUNDLE)

devices: ## список подключённых устройств
	xcrun devicectl list devices

logs: ## забрать Documents/spike с устройства в spike/logs
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	rm -rf logs && mkdir -p logs
	xcrun devicectl device copy from --device $(DEVICE) \
		--domain-type appDataContainer --domain-identifier $(BUNDLE) \
		--source Documents/spike --destination logs || true

latency: ## R5: забрать latency.csv с устройства и напечатать сводку с вердиктами
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@mkdir -p reports
	xcrun devicectl device copy from --device $(DEVICE) \
		--domain-type appDataContainer --domain-identifier $(BUNDLE) \
		--source Documents/spike/latency.csv --destination reports/latency.csv
	python3 -I tools/latency_stats.py reports/latency.csv

presentation: ## R5b: один вариант прогона реплеев без человека, VARIANT=<имя> [ARGS="-r5-frame tick"]
	@test -n "$(VARIANT)" || { echo "нужен VARIANT: имя папки в logs/"; exit 1; }
	DEVICE=$(DEVICE) tools/r5b_variant.sh $(VARIANT) $(ARGS)

frames: ## R5b: гистограмма ожидания буфера по кадрам, VARIANT=<имя>
	python3 -I tools/frame_trace.py logs/$(VARIANT)/session.log

pauses: ## R5c: задержка после паузы ввода против остальных, CSV=<файл>
	@test -n "$(CSV)" || { echo "нужен CSV: reports/latency-rhythm-recorded.csv"; exit 1; }
	python3 -I tools/pause_latency.py $(CSV)

r6: ## R6: запустить приложение в режиме съёмки, TX=off|on (нужен DEVICE)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@xcrun devicectl device capture screenshot --device $(DEVICE) \
		--destination /tmp/r6-wake.png >/dev/null 2>&1 || true
	xcrun devicectl device process launch --device $(DEVICE) --terminate-existing $(BUNDLE) \
		-- -r6-camera -r6-tx $(or $(TX),off)
	@echo "R6: на экране «R6 · $(if $(filter on,$(or $(TX),off)),транзакция,обычная презентация)»"

r6-order: ## R6b: двойной кадр — пары кадров без человека (DEVICE, ROUTE=alternate|normal|tx)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	xcrun devicectl device process launch --device $(DEVICE) --terminate-existing $(BUNDLE) \
		-- -r6-order $(if $(filter normal tx,$(ROUTE)),-r6-order-path $(ROUTE),)
	@echo "R6b: на экране «R6 · двойной кадр», путь: $(or $(ROUTE),чередуется)"

ink-lag: ## R6: задержка чернил по видео, VIDEOS="media/r6/a.MOV media/r6/b.MOV"
	@test -n "$(VIDEOS)" || { echo "нужен VIDEOS: media/r6/guard.MOV media/r6/tx.MOV"; exit 1; }
	python3 -I tools/ink_lag.py $(VIDEOS) --csv reports/r6-ink-lag.csv

flash-lag: ## R6: задержка по стимулу-вспышке, VIDEOS="media/r6/a.MOV media/r6/b.MOV"
	@test -n "$(VIDEOS)" || { echo "нужен VIDEOS: media/r6/a.MOV media/r6/b.MOV"; exit 1; }
	python3 -I tools/ink_lag.py --flash $(VIDEOS) --csv reports/r6-flash-lag.csv

side-lag: ## R6: задержка по съёмке сбоку, VIDEOS="media/r6/a.MOV media/r6/b.MOV"
	@test -n "$(VIDEOS)" || { echo "нужен VIDEOS: media/r6/a.MOV media/r6/b.MOV"; exit 1; }
	python3 -I tools/ink_lag.py --side $(VIDEOS) --csv reports/r6-side-lag.csv

r4: ## R4: две полосы, наши против PencilKit (DEVICE, TOP=ours|pencil [DELAY=16.7 INJECT=1 DEMO=1])
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@test -n "$(TOP)" || { echo "нужен TOP: ours — наши сверху, pencil — PencilKit сверху"; exit 1; }
	xcrun devicectl device process launch --device $(DEVICE) --terminate-existing $(BUNDLE) \
		-- -r4-compare -r4-pencil-band $(if $(filter ours,$(TOP)),bottom,top) \
		$(if $(DELAY),-r4-delay-ms $(DELAY),) $(if $(INJECT),-r4-inject,) \
		$(if $(DEMO),-r4-demo-ink,)
	@echo "R4: сверху $(if $(filter ours,$(TOP)),наши,PencilKit), снизу $(if $(filter ours,$(TOP)),PencilKit,наши)$(if $(DELAY), · задержка $(DELAY) мс,)$(if $(INJECT), · реплей,)$(if $(DEMO), · демо-дорожка,)"

r4-stats: ## R4: разница путей по клипам A/B/C и контроль по C (A=… B=… C=… D=…)
	python3 -I tools/r4_bands.py \
		--a $(or $(A),media/r4/a.MOV) --b $(or $(B),media/r4/b.MOV) \
		--control $(or $(C),media/r4/c.MOV) --inject $(or $(D),media/r4/d.MOV) \
		--csv reports/r4-bands.csv

r4-selftest: ## R4: самопроверка прибора на синтетике с известными задержками
	python3 -I tools/r4_bands.py --selftest

r6-pair: ## R6b: две половины полосы, верх — транзакционный слой, низ — обычный (DEVICE, BOTH=1 — контроль)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	xcrun devicectl device process launch --device $(DEVICE) --terminate-existing $(BUNDLE) \
		-- -r6-pair $(if $(BOTH),-r6-pair-both,) $(ARGS)
	@echo "R6b: на экране две половины полосы, путь верха: $(if $(BOTH),обычный (контроль),транзакционный)"

immediate: ## R5d: прогон реплеев в заданной схеме, VARIANT=<имя> ARGS="-r5-immediate"
	@test -n "$(VARIANT)" || { echo "нужен VARIANT: имя папки в logs/"; exit 1; }
	DEVICE=$(DEVICE) tools/r5b_variant.sh $(VARIANT) $(ARGS)

immediate-stats: ## R5d: базовая схема против немедленного показа, BASE=logs/a IMMEDIATE=logs/b
	@test -n "$(BASE)" -a -n "$(IMMEDIATE)" || { echo "нужны BASE и IMMEDIATE: папки в logs/"; exit 1; }
	@mkdir -p reports
	python3 -I tools/immediate_stats.py --base $(BASE) --immediate $(IMMEDIATE) \
		--csv reports/r5d-immediate.csv

warm-probe: ## R5h: проба «только прогрев» — воспроизвести остановку R5g без человека, VARIANT=… WARM=240
	@test -n "$(VARIANT)" || { echo "нужен VARIANT: имя папки в logs/"; exit 1; }
	DEVICE=$(DEVICE) WAIT=$(if $(WAIT),$(WAIT),280) tools/r5h_probe.sh $(VARIANT) $(if $(WARM),$(WARM),240)

live: ## R5g: живая сессия в guarded (человек рисует), VARIANT=<имя папки в logs/>
	@test -n "$(VARIANT)" || { echo "нужен VARIANT: имя папки в logs/"; exit 1; }
	DEVICE=$(DEVICE) WAIT=$(if $(WAIT),$(WAIT),600) tools/r5g_live.sh $(VARIANT) $(ARGS)

prediction-stats: ## R5g/F3: ошибка предсказания касаний, TRACE=logs/r5g-live/trace.csv
	@test -n "$(TRACE)" || { echo "нужен TRACE: путь к trace.csv"; exit 1; }
	@mkdir -p reports
	python3 -I tools/prediction_stats.py $(TRACE) --csv reports/f3-prediction.csv

tip: ## R5i/R5j/R5k: сессия кончика (человек рисует один раз), VARIANT=… [PREDICT=alternate|cycle3|cycle4]
	@test -n "$(VARIANT)" || { echo "нужен VARIANT: имя папки в logs/"; exit 1; }
	DEVICE=$(DEVICE) WAIT=$(if $(WAIT),$(WAIT),300) \
		PREDICT=$(if $(PREDICT),$(PREDICT),alternate) tools/r5i_tip.sh $(VARIANT) $(ARGS)

tip-stats: ## R5j/R5k: промах кончика и «резинка», TIP=logs/r5j-tip/tip.csv [R5I=1|R5K=1]
	@test -n "$(TIP)" || { echo "нужен TIP: путь к tip.csv"; exit 1; }
	@mkdir -p reports
	python3 -I tools/tip_stats.py $(TIP) --trace $(if $(TRACE),$(TRACE),$(dir $(TIP))trace.csv) \
		$(if $(R5I),--r5i) $(if $(R5K),--cycle4) \
		--csv reports/tip-$(if $(R5I),r5i,$(if $(R5K),r5k,r5j)).csv \
		$(if $(R5I),,--per-stroke reports/tip-$(if $(R5K),r5k,r5j)-per-stroke.csv)

r5l: ## R5l: предел ускорения офлайн на записи R5k (приёмка: самопроверка, прибор, правило)
	@mkdir -p reports
	python3 -I tools/r5l_limit.py --selftest --csv reports/r5l-selftest.csv
	python3 -I tools/r5l_limit.py --trace logs/r5k-tip/trace.csv --tip logs/r5k-tip/tip.csv \
		--out-tip reports/tip-r5l-variant.csv --csv reports/r5l-instrument.csv
	python3 -I tools/tip_stats.py reports/tip-r5l-variant.csv --trace logs/r5k-tip/trace.csv \
		--cycle4 --csv reports/tip-r5l.csv --per-stroke reports/tip-r5l-per-stroke.csv
	python3 -I tools/r5l_limit.py --check-summary reports/tip-r5l.csv

r7: ## R7: холодный старт, первый штрих, память 10k/50k, wasm-инстанс (DEVICE, TEAM)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@test -n "$(TEAM)" || { echo "нужен TEAM: Xcode → Settings → Accounts → Team ID"; exit 1; }
	@mkdir -p reports
	$(MAKE) install TEAM=$(TEAM) DEVICE=$(DEVICE)
	cd $(WS) && cargo run --release --quiet -p bench --bin wasm-size -- \
		../app/Resources/fastform_wasm.wasm ../reports/r7-wasm-instance.csv
	DEVICE=$(DEVICE) tools/r7_startup.sh
	python3 -I tools/startup_stats.py

r10: ## R10: масштаб документа 1k/10k/50k и 1M точек, камера, варианты A–D (DEVICE, TEAM)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@test -n "$(TEAM)" || { echo "нужен TEAM: Xcode → Settings → Accounts → Team ID"; exit 1; }
	@mkdir -p reports
	$(MAKE) install TEAM=$(TEAM) DEVICE=$(DEVICE) CONFIG=Release
	DEVICE=$(DEVICE) tools/r10_scale.sh

r11: ## R11: две схемы кадра на одном вводе — A, B, A (DEVICE, TEAM)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@test -n "$(TEAM)" || { echo "нужен TEAM: Xcode → Settings → Accounts → Team ID"; exit 1; }
	@mkdir -p reports
	$(MAKE) install TEAM=$(TEAM) DEVICE=$(DEVICE) CONFIG=Release
	DEVICE=$(DEVICE) tools/r11_sched.sh
	python3 -I tools/r11_stats.py
	python3 -I tools/r11_selftest.py

r11b: ## R11b: две правки P1 по отдельности — A, b1, b2, A (DEVICE, TEAM)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@test -n "$(TEAM)" || { echo "нужен TEAM: Xcode → Settings → Accounts → Team ID"; exit 1; }
	@mkdir -p reports logs/r11b
	$(MAKE) install TEAM=$(TEAM) DEVICE=$(DEVICE) CONFIG=Release
	DEVICE=$(DEVICE) TAG=r11b SUITE=-r11b-suite tools/r11_sched.sh
	cp logs/r11b/latency.csv reports/r11b-latency.csv
	cp logs/r11b/r11-frames.csv reports/r11b-frames.csv
	python3 -I tools/r11b_stats.py
	python3 -I tools/r11b_selftest.py

r12: ## R12: граница C ABI и wasm-bindgen + сборка композиции 30 плагинов (хост)
	@mkdir -p reports logs/r12
	tools/r12_borders.sh
	tools/r12_build.sh
	python3 -I tools/r12_stats.py
	python3 -I tools/r12_selftest.py

r12-build: ## R12: только сборка композиции 30 плагинов (W7)
	tools/r12_build.sh

r13: ## R13: немедленный показ на канве PencilKit — человек рисует пером (DEVICE, TEAM)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@test -n "$(TEAM)" || { echo "нужен TEAM: Xcode → Settings → Accounts → Team ID"; exit 1; }
	@mkdir -p reports
	$(MAKE) install TEAM=$(TEAM) DEVICE=$(DEVICE) CONFIG=Release
	DEVICE=$(DEVICE) tools/r13_probe.sh
	python3 -I tools/r13_stats.py
	python3 -I tools/r13_selftest.py

r13b: ## R13b: немедленный показ на звене сцены — человек рисует пером (DEVICE, TEAM)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@test -n "$(TEAM)" || { echo "нужен TEAM: Xcode → Settings → Accounts → Team ID"; exit 1; }
	@mkdir -p reports
	$(MAKE) install TEAM=$(TEAM) DEVICE=$(DEVICE) CONFIG=Release
	DEVICE=$(DEVICE) tools/r13b_probe.sh
	python3 -I tools/r13b_stats.py
	python3 -I tools/r13b_selftest.py

r13c: ## R13c: звено сцены, заявка отделена от перечитывания (DEVICE, TEAM)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@test -n "$(TEAM)" || { echo "нужен TEAM: Xcode → Settings → Accounts → Team ID"; exit 1; }
	@mkdir -p reports
	$(MAKE) install TEAM=$(TEAM) DEVICE=$(DEVICE) CONFIG=Release
	DEVICE=$(DEVICE) tools/r13c_check.sh
	DEVICE=$(DEVICE) tools/r13c_probe.sh
	python3 -I tools/r13c_stats.py
	python3 -I tools/r13c_selftest.py

r4b: ## R4b: режим сравнения на живой руке, две ячейки (DEVICE, TEAM)
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@test -n "$(TEAM)" || { echo "нужен TEAM: Xcode → Settings → Accounts → Team ID"; exit 1; }
	@mkdir -p reports
	$(MAKE) install TEAM=$(TEAM) DEVICE=$(DEVICE) CONFIG=Release
	DEVICE=$(DEVICE) tools/r4b_probe.sh
	python3 -I tools/r4b_stats.py logs/r4b/session.log --csv reports/r4b-latency.csv
	python3 -I tools/r4b_selftest.py

pair-stats: ## R6b: путь показа по времени двух половин, LOG=logs/r6b/session.log

	@test -n "$(LOG)" || { echo "нужен LOG: logs/r6b/session.log"; exit 1; }
	python3 -I tools/pair_stats.py $(LOG) --csv reports/r6b-pair.csv

order-lag: ## R6b: двойной кадр — разница путей без человека, VIDEOS=media/r6b/order.MOV
	@test -n "$(VIDEOS)" || { echo "нужен VIDEOS: media/r6b/order.MOV"; exit 1; }
	@mkdir -p reports
	python3 -I tools/order_lag.py $(VIDEOS) --csv reports/r6b-order.csv

dump: ## R2: забрать дамп ввода с устройства и напечатать сводку
	@test -n "$(DEVICE)" || { echo "нужен DEVICE: make devices"; exit 1; }
	@mkdir -p dumps
	xcrun devicectl device copy from --device $(DEVICE) \
		--domain-type appDataContainer --domain-identifier $(BUNDLE) \
		--source Documents/spike/s02.f32dump --destination dumps/s02.f32dump
	python3 -I tools/dump_stats.py dumps/s02.f32dump

clean:
	rm -rf $(APP)/build $(APP)/$(SCHEME).xcodeproj
