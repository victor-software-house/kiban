---
patch:
  - kiban
  - kiban-arch
  - kiban-duplicates
  - kiban-map
  - kiban-engine
---

Improve clone clustering, intent-drift precision, and preflight blast-radius accuracy:

- Collapse overlapping same-file AST spans per Tier-2/Tier-3 clone cluster before counting occurrences and emitting diagnostics.
- Skip test files, pure expression-position tags, and configurable generic stdlib callees (`ignore_callees`, `include_tests`, `include_usage_position`) in `arch/drift/outlier-call` by default, with full `.kiban/init.luau` overrides.
- Skip Rust `..base` / `..Default::default()` struct update literals and recognize shorthand field initializers in `arch/drift/sibling-omission`.
- Scope `kiban preflight` blast-radius reverse edges by language family, symbol visibility, and definer ambiguity.
- Scope the primitive-type exemption in `rust/no-passthrough-wrapper` to primitive type paths so module paths like `std::str::from_utf8` remain flagged.
