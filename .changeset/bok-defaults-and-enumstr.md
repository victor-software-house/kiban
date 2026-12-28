---
"kiban-core": patch
"kiban-syntax": patch
"kiban-engine": patch
"kiban-arch": patch
"kiban-lsp-client": patch
"kiban-map": patch
"kiban": patch
---

Replace 10 hand-written string enum parsers with `bok::EnumStr`, compile declarative TOML defaults at compile time with `bok::Defaults` + `bok::With` (removing runtime `toml::from_str` / `LazyLock` overhead and hardcoded default tables across `kiban-core`, `kiban-syntax`, `kiban-arch`, and `kiban-map`), and narrow `bok` feature activation per crate.
