# T-0015 — ревью

Отдельного файла ревьюера нет. Вердикт не выдумывается: коммит `25908ab`
зелёный по `cargo nextest run -p fastform-ffi`, `codegen --check`, C-smoke и
`unsafe`-гейту; диапазон M2 уходит на свежее ревью V2
(`plan/milestones/M2.md`, Task 8). Особое внимание — владение
`FfStroke` после `finish`, заимствованный `FfGeometryView` до мутации,
`BufferFull` без записи и `catch_unwind` на каждой `extern "C"`-функции.
