# T-0016 — ревью

Отдельного файла ревьюера нет; вердикт не выдумывается. Код коммита
`04f3c84` зелёный по `cargo nextest run -p fastform-conformance` и полному L2,
но задача остаётся в `review`: подписанных `.ffgeom` нет, `golden-cross` без
них падает fail-closed. Приёмка закрывается только человеческой подписью
(`GOLDEN_BLESS=human xtask golden bless`) и повторным
`mise run golden-cross`.
