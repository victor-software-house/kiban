//! Scope-Partitioned Parameterized Syntax Tree (SPST) tokens for clones.
//!
//! Splits names into five pools and runs op rules and noise guards.

mod syntax;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use blake3::Hasher;
use kiban_syntax::{Node, lang::Language};

pub use self::syntax::{
    compute_ast_shape, enclosing_decl_name, is_class_member_container, is_exported_node,
};
use self::syntax::{
    extract_binary_parts, is_binary_expr_syntax, is_callee_position, is_constructor_node,
    is_decl_name_position, is_delimiter_bytes, is_docstring_node, is_label_syntax,
    is_member_syntax, is_swift_bodyless_property, is_swift_zero_weight, is_type_syntax, node_bytes,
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

enum BinaryNormalization {
    Mirror(&'static [u8]),
    Canonical(&'static [u8]),
    Commutative,
}

fn classify_binary_op(op_str: &str, config: &DuplicateConfig) -> Option<BinaryNormalization> {
    config
        .relational_mirrors
        .iter()
        .find(|(_, mirror)| mirror == op_str)
        .map(|(canon, _)| BinaryNormalization::Mirror(canonical_op_bytes(canon)))
        .or_else(|| {
            config
                .relational_mirrors
                .iter()
                .find(|(canon, _)| canon == op_str)
                .map(|(canon, _)| BinaryNormalization::Canonical(canonical_op_bytes(canon)))
        })
        .or_else(|| {
            config
                .commutative_ops
                .iter()
                .any(|op| op == op_str)
                .then_some(BinaryNormalization::Commutative)
        })
}

fn emit_normalized_binary<'a>(
    node: Node<'_>,
    lang: Option<Language>,
    profile: &ProfileView<'_>,
    source: &'a [u8],
    config: &DuplicateConfig,
    enclosing_name: Option<&'a [u8]>,
    out: &mut Vec<SpstToken<'a>>,
) -> bool {
    let Some((left_node, op_node, right_node, op_raw, op_norm)) = extract_binary_parts(node)
        .and_then(|(l, op, r)| {
            let raw = node_bytes(op, source);
            let op_str = str::from_utf8(raw).ok()?;
            let norm = classify_binary_op(op_str, config)?;
            Some((l, op, r, raw, norm))
        })
    else {
        return false;
    };

    match op_norm {
        BinaryNormalization::Mirror(op_bytes) => {
            emit_relational_pair(
                right_node,
                left_node,
                op_bytes,
                lang,
                profile,
                source,
                config,
                enclosing_name,
                out,
            );
        }
        BinaryNormalization::Canonical(op_bytes) => {
            emit_relational_pair(
                left_node,
                right_node,
                op_bytes,
                lang,
                profile,
                source,
                config,
                enclosing_name,
                out,
            );
        }
        BinaryNormalization::Commutative => {
            let mut lhs = Vec::new();
            let mut rhs = Vec::new();
            collect_spst_tokens_view(
                left_node,
                lang,
                profile,
                source,
                config,
                enclosing_name,
                &mut lhs,
            );
            collect_spst_tokens_view(
                right_node,
                lang,
                profile,
                source,
                config,
                enclosing_name,
                &mut rhs,
            );
            let lhs_key = operand_order_key(&lhs);
            let rhs_key = operand_order_key(&rhs);
            let op_tok = SpstToken::Exact {
                syntax_id: op_node.kind_id(),
                raw: op_raw,
                weight: 1,
            };
            if rhs_key < lhs_key {
                out.extend(rhs);
                out.push(op_tok);
                out.extend(lhs);
            } else {
                out.extend(lhs);
                out.push(op_tok);
                out.extend(rhs);
            }
        }
    }
    true
}

fn canonical_op_bytes(op: &str) -> &'static [u8] {
    match op {
        "<" => b"<",
        "<=" => b"<=",
        ">" => b">",
        ">=" => b">=",
        _ => b"~",
    }
}

fn operand_order_key(tokens: &[SpstToken<'_>]) -> (usize, u64) {
    let mut h = Hasher::new();
    let mut weight = 0usize;
    for tok in tokens {
        weight += tok.weight();
        match *tok {
            SpstToken::Spaced { space, raw: _ } => {
                h.update(&[1u8, space.as_tag()]);
            }
            SpstToken::Literal(_) => {
                h.update(&[2u8]);
            }
            SpstToken::Exact {
                syntax_id,
                raw,
                weight: w,
            } if w > 0 => {
                h.update(&[3u8]);
                h.update(&syntax_id.to_le_bytes());
                h.update(raw);
            }
            SpstToken::Exact {
                syntax_id: _,
                raw: _,
                weight: _,
            } => {}
        }
    }
    let digest = h.finalize();
    let mut out = [0u8; 8];
    if let Some(head) = digest.as_bytes().get(..8) {
        out.copy_from_slice(head);
    }
    (weight, u64::from_le_bytes(out))
}

#[expect(
    clippy::too_many_arguments,
    reason = "forwards SPST walk state without allocating a wrapper struct"
)]
fn emit_relational_pair<'a>(
    first: Node<'_>,
    second: Node<'_>,
    op_bytes: &'static [u8],
    lang: Option<Language>,
    profile: &ProfileView<'_>,
    source: &'a [u8],
    config: &DuplicateConfig,
    enclosing_name: Option<&'a [u8]>,
    out: &mut Vec<SpstToken<'a>>,
) {
    collect_spst_tokens_view(first, lang, profile, source, config, enclosing_name, out);
    out.push(SpstToken::Exact {
        syntax_id: 0,
        raw: op_bytes,
        weight: 1,
    });
    collect_spst_tokens_view(second, lang, profile, source, config, enclosing_name, out);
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

/// Hashes tokens into a 128-bit BLAKE3 hex key in linear time.
#[must_use]
pub fn hash_spst_tokens(
    lang_key: &str,
    tokens: &[SpstToken<'_>],
    ident_mode: IdentifierMode,
    lit_mode: LiteralMode,
) -> String {
    let mut hasher = Hasher::new();
    hasher.update(lang_key.as_bytes());
    hasher.update(&[0u8]);

    let mut space_maps: [HashMap<&[u8], u32>; 5] = [
        HashMap::new(),
        HashMap::new(),
        HashMap::new(),
        HashMap::new(),
        HashMap::new(),
    ];
    let mut space_next = [0u32; 5];
    let mut lit_ids: HashMap<&[u8], u32> = HashMap::new();
    let mut next_lit = 0u32;

    for token in tokens {
        match *token {
            SpstToken::Spaced { space, raw } => match ident_mode {
                IdentifierMode::AlphaRename => {
                    let s_idx = space.as_index();
                    let id = if let (Some(map), Some(counter)) =
                        (space_maps.get_mut(s_idx), space_next.get_mut(s_idx))
                    {
                        *map.entry(raw).or_insert_with(|| {
                            let cur = *counter;
                            *counter = counter.saturating_add(1);
                            cur
                        })
                    } else {
                        0
                    };
                    hasher.update(&[10u8 + u8::try_from(s_idx).unwrap_or(0)]);
                    hasher.update(&id.to_le_bytes());
                }
                IdentifierMode::Exact => {
                    hasher.update(&[2u8]);
                    hasher.update(raw);
                    hasher.update(&[0u8]);
                }
            },
            SpstToken::Literal(raw) => match lit_mode {
                LiteralMode::Normalize => {
                    let id = *lit_ids.entry(raw).or_insert_with(|| {
                        let cur = next_lit;
                        next_lit = next_lit.saturating_add(1);
                        cur
                    });
                    hasher.update(&[3u8]);
                    hasher.update(&id.to_le_bytes());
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
                hasher.update(&[5u8]);
                hasher.update(&syntax_id.to_le_bytes());
                hasher.update(raw);
                hasher.update(&[0u8]);
            }
        }
    }

    let hex = hasher.finalize().to_hex();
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
    let hex = hash_spst_tokens(lang_key, tokens, ident_mode, lit_mode);
    u64::from_str_radix(hex.get(..16).unwrap_or("0"), 16).unwrap_or(0)
}

/// Counts code tokens while skipping zero-weight delimiters.
#[must_use]
pub fn weighted_token_len(tokens: &[SpstToken<'_>]) -> usize {
    tokens.iter().map(SpstToken::weight).sum()
}
