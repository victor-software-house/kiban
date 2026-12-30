//! Scope-Partitioned Parameterized Syntax Tree (SPST) tokens for clones.
//!
//! Splits names into five pools and runs op rules and noise guards.

mod binary;
mod syntax;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use blake3::{Hash, Hasher};
use kiban_syntax::{Node, lang::Language};

pub use self::syntax::{
    compute_ast_shape, enclosing_decl_name, is_class_member_container,
    is_class_member_container_node, is_exported_node, is_structural_barrel_node,
};
use self::{
    binary::emit_normalized_binary,
    syntax::{
        is_binary_expr_syntax, is_callee_position, is_constructor_node, is_decl_name_position,
        is_delimiter_bytes, is_docstring_node, is_label_syntax, is_member_syntax,
        is_swift_bodyless_property, is_swift_zero_weight, is_type_syntax, node_bytes,
    },
};
use crate::{
    config::{DuplicateConfig, IdentifierMode, LiteralMode},
    profile::{LanguageProfile, ProfileView},
};

/// Five lexical pools used in SPST mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LexicalSpace {
    /// Local names and args.
    Local = 0,
    /// Struct fields and member names.
    Member = 1,
    /// Loop, jump, and call labels.
    Label = 2,
    /// Type names and type args.
    TypeName = 3,
    /// Self calls to the outer name.
    SelfName = 4,
}

impl LexicalSpace {
    const fn as_index(self) -> usize {
        match self {
            Self::Local => 0,
            Self::Member => 1,
            Self::Label => 2,
            Self::TypeName => 3,
            Self::SelfName => 4,
        }
    }

    const fn as_tag(self) -> u8 {
        match self {
            Self::Local => 0,
            Self::Member => 1,
            Self::Label => 2,
            Self::TypeName => 3,
            Self::SelfName => 4,
        }
    }
}

/// One leaf token from an SPST walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpstToken<'a> {
    /// Name placed in one of five pools.
    Spaced {
        /// Pool for this name.
        space: LexicalSpace,
        /// Raw UTF-8 bytes.
        raw: &'a [u8],
    },
    /// Literal leaf such as text, number, or bool.
    Literal(&'a [u8]),
    /// Exact keyword, op, callee, or syntax leaf.
    Exact {
        /// Syntax kind ID.
        syntax_id: u16,
        /// Raw UTF-8 bytes.
        raw: &'a [u8],
        /// Zero weight for guarded delimiters.
        weight: u8,
    },
}

impl SpstToken<'_> {
    /// Token weight (`0` for delimiters, `1` for code tokens).
    #[must_use]
    pub const fn weight(&self) -> usize {
        match self {
            Self::Exact {
                weight: 0,
                syntax_id: _,
                raw: _,
            } => 0,
            Self::Spaced { space: _, raw: _ }
            | Self::Literal(_)
            | Self::Exact {
                weight: _,
                syntax_id: _,
                raw: _,
            } => 1,
        }
    }
}

/// Walks `node` and appends SPST tokens with op rules and noise guards.
pub fn collect_spst_tokens<'a>(
    node: Node<'_>,
    lang: Language,
    profile: &'static LanguageProfile,
    source: &'a [u8],
    config: &DuplicateConfig,
    enclosing_name: Option<&'a [u8]>,
    out: &mut Vec<SpstToken<'a>>,
) {
    let view = profile.as_view();
    collect_spst_tokens_view(node, Some(lang), &view, source, config, enclosing_name, out);
}

const INLINE_NAME_SLOTS: usize = 8;

enum IdTable<'a> {
    Inline {
        entries: [&'a [u8]; INLINE_NAME_SLOTS],
        len: usize,
    },
    Overflow(HashMap<&'a [u8], u32>),
}

impl<'a> IdTable<'a> {
    const fn new() -> Self {
        Self::Inline {
            entries: [b""; INLINE_NAME_SLOTS],
            len: 0,
        }
    }

    fn intern(&mut self, raw: &'a [u8]) -> u32 {
        match self {
            Self::Inline { entries, len } => {
                match entries
                    .get(..*len)
                    .and_then(|active| active.iter().position(|entry| *entry == raw))
                {
                    Some(pos) => u32::try_from(pos).unwrap_or(0),
                    None => match entries.get_mut(*len) {
                        Some(slot) => {
                            *slot = raw;
                            let id = u32::try_from(*len).unwrap_or(0);
                            *len += 1;
                            id
                        }
                        None => {
                            let mut map = HashMap::with_capacity(INLINE_NAME_SLOTS * 2);
                            for (idx, &entry) in entries.iter().enumerate() {
                                map.insert(entry, u32::try_from(idx).unwrap_or(0));
                            }
                            let id = u32::try_from(INLINE_NAME_SLOTS).unwrap_or(0);
                            map.insert(raw, id);
                            *self = Self::Overflow(map);
                            id
                        }
                    },
                }
            }
            Self::Overflow(map) => {
                let next = u32::try_from(map.len()).unwrap_or(u32::MAX);
                *map.entry(raw).or_insert(next)
            }
        }
    }
}

#[optimize(speed)]
pub(crate) fn collect_spst_tokens_view<'a>(
    node: Node<'_>,
    lang: Option<Language>,
    profile: &ProfileView<'_>,
    source: &'a [u8],
    config: &DuplicateConfig,
    enclosing_name: Option<&'a [u8]>,
    out: &mut Vec<SpstToken<'a>>,
) {
    let kind = node.kind();
    if should_skip_spst_node(node, lang, profile, source, config)
        || (is_binary_expr_syntax(kind)
            && emit_normalized_binary(node, lang, profile, source, config, enclosing_name, out))
    {
        return;
    }

    match (
        lang == Some(Language::Swift) && kind == "parameter",
        profile.is_literal(kind),
        node.child_count() == 0,
    ) {
        (true, _, _) => {
            emit_swift_parameter(node, lang, profile, source, config, enclosing_name, out);
        }
        (false, true, _) => {
            let slice = node_bytes(node, source);
            if !slice.is_empty() {
                out.push(SpstToken::Literal(slice));
            }
        }
        (false, false, true) => {
            emit_leaf_token(node, lang, profile, source, config, enclosing_name, out);
        }
        (false, false, false) => {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                collect_spst_tokens_view(child, lang, profile, source, config, enclosing_name, out);
            }
        }
    }
}

fn should_skip_spst_node(
    node: Node<'_>,
    lang: Option<Language>,
    profile: &ProfileView<'_>,
    source: &[u8],
    config: &DuplicateConfig,
) -> bool {
    let kind = node.kind();
    profile.is_comment(kind)
        || profile.is_skipped_subtree(kind)
        || is_structural_barrel_node(node, lang)
        || (config.noise_guards.skip_docstrings && is_docstring_node(node, source))
        || (config.noise_guards.skip_constructors && is_constructor_node(node, source))
        || (lang == Some(Language::Swift)
            && config.noise_guards.skip_swift_stored_props
            && is_swift_bodyless_property(node))
}

fn emit_leaf_token<'a>(
    node: Node<'_>,
    lang: Option<Language>,
    profile: &ProfileView<'_>,
    source: &'a [u8],
    config: &DuplicateConfig,
    enclosing_name: Option<&'a [u8]>,
    out: &mut Vec<SpstToken<'a>>,
) {
    let slice = node_bytes(node, source);
    if slice.is_empty() {
        return;
    }
    let kind = node.kind();
    let token = if config.noise_guards.zero_weight_delimiters
        && (is_delimiter_bytes(slice)
            || profile.is_delimiter_node(kind)
            || (lang == Some(Language::Swift) && is_swift_zero_weight(kind)))
    {
        SpstToken::Exact {
            syntax_id: node.kind_id(),
            raw: slice,
            weight: 0,
        }
    } else {
        classify_identifier_space(node, profile, slice, config, enclosing_name).map_or_else(
            || SpstToken::Exact {
                syntax_id: node.kind_id(),
                raw: slice,
                weight: 1,
            },
            |space| SpstToken::Spaced { space, raw: slice },
        )
    };
    out.push(token);
}

fn classify_identifier_space(
    node: Node<'_>,
    profile: &ProfileView<'_>,
    raw: &[u8],
    config: &DuplicateConfig,
    enclosing_name: Option<&[u8]>,
) -> Option<LexicalSpace> {
    let kind = node.kind();
    match (
        is_type_syntax(kind),
        is_label_syntax(kind),
        is_member_syntax(node, kind),
    ) {
        (true, _, _) => config.spaces.type_names.then_some(LexicalSpace::TypeName),
        (false, true, _) => config.spaces.label.then_some(LexicalSpace::Label),
        (false, false, true) => (!(is_callee_position(node) && config.preserve_callees)
            && config.spaces.member)
            .then_some(LexicalSpace::Member),
        (false, false, false) => profile
            .is_identifier(kind)
            .then(|| classify_plain_identifier(node, raw, config, enclosing_name))
            .flatten(),
    }
}

fn classify_plain_identifier(
    node: Node<'_>,
    raw: &[u8],
    config: &DuplicateConfig,
    enclosing_name: Option<&[u8]>,
) -> Option<LexicalSpace> {
    let matches_enclosing =
        config.spaces.self_name && enclosing_name.is_some_and(|enc| !enc.is_empty() && enc == raw);
    let is_callee = is_callee_position(node);
    match (matches_enclosing, is_callee) {
        (true, callee) if callee || is_decl_name_position(node) => Some(LexicalSpace::SelfName),
        (false, true) if config.preserve_callees => None,
        (true | false, true | false) => config.spaces.locals.then_some(LexicalSpace::Local),
    }
}

fn emit_swift_parameter<'a>(
    node: Node<'_>,
    lang: Option<Language>,
    profile: &ProfileView<'_>,
    source: &'a [u8],
    config: &DuplicateConfig,
    enclosing_name: Option<&'a [u8]>,
    out: &mut Vec<SpstToken<'a>>,
) {
    let mut ident_children = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "simple_identifier" {
            ident_children.push(child);
        }
    }

    let external_id = ident_children.first().map(Node::id);
    let internal_id = ident_children.get(1).map(Node::id);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if Some(child.id()) == external_id && internal_id.is_some() {
            // External argument label stays an Exact selector.
            let raw = node_bytes(child, source);
            if !raw.is_empty() {
                out.push(SpstToken::Exact {
                    syntax_id: child.kind_id(),
                    raw,
                    weight: 1,
                });
            }
        } else if Some(child.id()) == internal_id {
            // Internal parameter name maps to Value.
            let raw = node_bytes(child, source);
            if !raw.is_empty() {
                if config.spaces.locals {
                    out.push(SpstToken::Spaced {
                        space: LexicalSpace::Local,
                        raw,
                    });
                } else {
                    out.push(SpstToken::Exact {
                        syntax_id: child.kind_id(),
                        raw,
                        weight: 1,
                    });
                }
            }
        } else {
            collect_spst_tokens_view(child, lang, profile, source, config, enclosing_name, out);
        }
    }
}

#[optimize(speed)]
fn hash_spst_raw(
    lang_key: &str,
    tokens: &[SpstToken<'_>],
    ident_mode: IdentifierMode,
    lit_mode: LiteralMode,
) -> Hash {
    let mut hasher = Hasher::new();
    hasher.update(lang_key.as_bytes());
    hasher.update(&[0u8]);

    let mut space_tables = [
        IdTable::new(),
        IdTable::new(),
        IdTable::new(),
        IdTable::new(),
        IdTable::new(),
    ];
    let mut lit_table = IdTable::new();

    for token in tokens {
        match *token {
            SpstToken::Spaced { space, raw } => match ident_mode {
                IdentifierMode::AlphaRename => {
                    let s_idx = space.as_index();
                    let id = space_tables
                        .get_mut(s_idx)
                        .map_or(0, |table| table.intern(raw));
                    let [b0, b1, b2, b3] = id.to_le_bytes();
                    hasher.update(&[10u8 + space.as_tag(), b0, b1, b2, b3]);
                }
                IdentifierMode::Exact => {
                    hasher.update(&[2u8]);
                    hasher.update(raw);
                    hasher.update(&[0u8]);
                }
            },
            SpstToken::Literal(raw) => match lit_mode {
                LiteralMode::Normalize => {
                    let [b0, b1, b2, b3] = lit_table.intern(raw).to_le_bytes();
                    hasher.update(&[3u8, b0, b1, b2, b3]);
                }
                LiteralMode::Exact => {
                    hasher.update(&[4u8]);
                    hasher.update(raw);
                    hasher.update(&[0u8]);
                }
            },
            SpstToken::Exact {
                syntax_id,
                raw,
                weight,
            } => {
                if weight == 0 {
                    continue;
                }
                let [s0, s1] = syntax_id.to_le_bytes();
                hasher.update(&[5u8, s0, s1]);
                hasher.update(raw);
                hasher.update(&[0u8]);
            }
        }
    }

    hasher.finalize()
}

/// Hashes tokens into a 128-bit BLAKE3 hex key in linear time.
#[must_use]
pub fn hash_spst_tokens(
    lang_key: &str,
    tokens: &[SpstToken<'_>],
    ident_mode: IdentifierMode,
    lit_mode: LiteralMode,
) -> String {
    let hex = hash_spst_raw(lang_key, tokens, ident_mode, lit_mode).to_hex();
    hex.as_str().get(..32).unwrap_or(hex.as_str()).to_owned()
}

/// Computes a 64-bit SPST hash for statement chains and Tier-3 leaves.
#[must_use]
pub fn hash_spst_u64(
    lang_key: &str,
    tokens: &[SpstToken<'_>],
    ident_mode: IdentifierMode,
    lit_mode: LiteralMode,
) -> u64 {
    let hash = hash_spst_raw(lang_key, tokens, ident_mode, lit_mode);
    let prefix = hash
        .as_bytes()
        .first_chunk::<8>()
        .copied()
        .unwrap_or([0; 8]);
    u64::from_be_bytes(prefix)
}

/// Counts code tokens while skipping zero-weight delimiters.
#[must_use]
pub fn weighted_token_len(tokens: &[SpstToken<'_>]) -> usize {
    tokens.iter().map(SpstToken::weight).sum()
}
