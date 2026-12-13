# T-0036 — ревью

Первое ревью потребовало записать crash-harness и boot-verify в manifest;
follow-up `bcbd98c` это закрыл. Остальные пункты — документация/hardening.
Отдельного re-review лога нет: закрытие Important подтверждено package review
на `86fa7d8` (`test-manifest check` ok, хеши запинены) и
`cargo test -p xtask --test store_gates`. Вердикт по машинным гейтам:
**Approved**; `cargo-public-api` snapshot остаётся задокументированным
tooling-отклонением.
