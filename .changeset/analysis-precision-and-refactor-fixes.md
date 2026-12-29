---
"kiban": patch
---

Tighten clone precision, graph checks, and helper extraction across Rust, TypeScript, Go, and dynamic grammars:

- Raise minified-file limits (`min_max_line_len = 200`, `min_avg_line_len = 160`, `max_whitespace_ratio = 0.10`) so dense source files stay scanned.
- Map `.js`, `.mjs`, `.cjs`, and `.jsx` files to the built-in TypeScript grammars.
- Check both ends and token weight on Tier-2 gapped clones (`stmt_weights`, cache v5).
- Run the Tier-3 uncertain band check and index multi-line Rust `let_declaration` chains.
- Skip barrel re-exports, raw-string line bloat, trivial `match` or `switch` tables, and cross-function top-level windows.
- Add `skip_node_kinds` plus default import skips and Python class or operator support for dynamic grammars.
- Track loop depth in `kiban refactor`, extract whole-function clones cleanly, and return one typed local output.
- Parse multi-line TypeScript imports via syntax trees and cluster `outlier-call` on guard tags.
- Skip inline Rust tests and Go library exports in dead-code checks, and filter non-database receivers in `paired-writes`.
- Surface single-stem clashes without duplicates in `map` and `preflight`, and align `luau-api --examples` with active options.
