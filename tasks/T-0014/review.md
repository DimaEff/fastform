# T-0014 — ревью

Отдельного файла ревьюера нет. Вердикт не выдумывается: коммиты
`6106c43`/`acdd976`/`decea3b`/`a310edf` зелёные по тестам кисти и гейтам
`imports`/`forbidden_api`/`clippy`; диапазон M2 уходит на свежее ревью V2
(`plan/milestones/M2.md`, Task 8). Особое внимание — батч-инвариантность
(`batch_split_does_not_change_a_byte`), отсутствие аллокаций в `push` и
tuple-вариант `BrushError::Internal(1)`.
