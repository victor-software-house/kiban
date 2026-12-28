---
"kiban": patch
---

Add `kiban refactor extract-file` and lazy `kiban lsp` move actions.
It moves top-level items to new or existing files.
It splits imports, copies top headers, widens access, adds Rust `mod` lines, updates callers, and checks `kiban-arch` rules.
