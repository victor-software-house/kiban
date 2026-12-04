//! Source trait for rule packs and built-in `@std` names.

use std::fmt::Debug;

/// Read-only source of named rule packs (built-in `@std` or external store).
pub trait PackSource: Debug + Send + Sync {
    /// Returns true when `@<namespace>/<pack>` is available from this source.
    fn has_pack(&self, pack_ref: &str) -> bool;

    /// Returns optional Luau declaration text bundled with `pack_ref`.
    fn luau_defs(&self, _pack_ref: &str) -> Option<&'static str> {
        None
    }
}

/// Built-in `@std` pack source embedded in `kiban`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BuiltinPackSource;

const BUILTIN_PACKS: &[&str] = &[
    "@std/core",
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
    "core",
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
