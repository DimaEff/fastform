# T-0008 — ревью

Источник: `.superpowers/sdd/56-m1-contract/task-6-review.txt`.

Вердикт по `dd2252f`: CHANGES REQUIRED — 1 Critical, 5 Important, 4 Minor.
Critical 1 (policy digest посчитан по грязному дереву) — исторический
артефакт коммита, на tip зелёный. Important 2 (`config_hash` не canonical
CBOR), 3 (нет CDDL), 4 (неканонический lock + тавтологичный тест) и 5
(правила манифеста) закрыты `f3673bf`/`2e3927a`; Important 6
(регистрозависимая валидация конфига) принят переносом в M2 и записан в
`M1.md`. Minor 7/8/10 закрыты `f3673bf`; Minor 9 — переносом.
