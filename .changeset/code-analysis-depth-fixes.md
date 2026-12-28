---
patch:
  - kiban
  - kiban-arch
  - kiban-duplicates
  - kiban-map
  - kiban-engine
---

Improve clone groups, drift alerts, and preflight caller impact:

- Merge overlapping spans inside each file for Tier-2 and Tier-3 clones before counting hits.
- Skip test files, usage-only tags, and common stdlib calls in `arch/drift/outlier-call` by default, with overrides in `.kiban/init.luau`.
- Skip Rust `..base` struct updates and handle shorthand fields in `arch/drift/sibling-omission`.
- Scope `kiban preflight` caller impact by language, export state, and symbol spread.
- Keep `rust/no-passthrough-wrapper` active on module paths such as `std::str::from_utf8` while skipping bare primitive types.
