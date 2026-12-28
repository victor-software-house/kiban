---
"kiban": minor
---

Add style-preserving import sorting and cycle-safe auto-import ranking.
Wire both into `kiban check`, `kiban fix`, and `kiban lsp` (`source.organizeImports`).
Expose all knobs in `.kiban/init.luau` and via `--organize-imports`, `--import-groups`, and `--import-sort`.
