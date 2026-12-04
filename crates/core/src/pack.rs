//! Source trait for rule packs and generated `@std` pack tables.

#[rustfmt::skip]
mod generated;

use std::fmt::Debug;

pub use self::generated::{
    BUILTIN_PACKS, CODE_PACKS, LUAU_PACKS, MISE_PACKS, NIX_PACKS, OPENSPEC_PACKS, RUST_PACKS,
    SHELL_PACKS, WORKFLOW_PACKS,
};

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

impl PackSource for BuiltinPackSource {
    fn has_pack(&self, pack_ref: &str) -> bool {
        BUILTIN_PACKS.contains(&pack_ref)
    }
}
