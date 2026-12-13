# T-0037 — ревью

Пакет M3 находится в `status: review`. Свежее ревью V2 и подпись человека
ещё не получены; вердикт не выдумывается. Проверены только машинные гейты
пакета: `milestone_m3`, `tasks check`, `test-manifest check`,
`codegen --check`, `verify`, `verify-l2`, `test`, `ci`.

Открытые условия подписи: восемь решений §12.3, человеческий bless golden
`BootReport`, dev-ключ minisign, подтверждение отклонений
`purge_is_unsupported`/`restore_data`. До них M3 не может стать `signed`.
