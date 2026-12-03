//! Named rule pack source boundary and built-in `@std` registry.

use std::fmt::Debug;

/// Read-only source of named rule packs (built-in `@std` or external store).
pub trait PackSource: Debug + Send + Sync {
    /// Returns true when `@<namespace>/<pack>` is available from this source.
    fn has_pack(&self, pack_ref: &str) -> bool;
}

/// Built-in `@std` pack source embedded in `kiban`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BuiltinPackSource;

const BUILTIN_PACKS: &[&str] = &[
    "@std/rust",
    "@std/rust-workspace",
    "@std/rust-crate",
    "@std/shell",
    "@std/nix",
    "@std/workflows",
    "@std/mise",
    "@std/openspec",
    "@std/hooks",
    "@std/luau",
    "@std/bun",
    "@std/swift",
    "@std/go",
    "rust",
    "rust-workspace",
    "rust-crate",
    "shell",
    "nix",
    "workflows",
    "mise",
    "openspec",
    "hooks",
    "luau",
    "bun",
    "swift",
    "go",
];

impl PackSource for BuiltinPackSource {
    fn has_pack(&self, pack_ref: &str) -> bool {
        BUILTIN_PACKS.contains(&pack_ref)
    }
}
