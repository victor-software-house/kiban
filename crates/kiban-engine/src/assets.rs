//! Embedded static assets shipped inside `kiban`.

/// Embedded `@std` Luau type definitions for `luau-lsp`.
pub const STD_TYPES_LUAU: &str = include_str!("assets/std.d.luau");

/// Embedded JSON Schema for `.kiban/baseline.toml`.
pub const BASELINE_SCHEMA_JSON: &str = include_str!("assets/baseline.schema.json");
