//! Extracts clone blocks per file with linear prefix-sum windows.
//!
//! Builds Scope-Partitioned Parameterized Syntax Tree (SPST) tokens and extra
//! Tier-2 and Tier-3 fields.

#[cfg(test)]
mod tests;
mod windows;

use std::collections::BTreeSet;

use kiban_core::cache::DuplicateFragment;
use kiban_syntax::{
    Node, Tree, dynamic::LoadedDynamicGrammar, lang::Language, node_line_count, node_span,
    path::is_test_path, rust_scope::has_test_attribute,
};

use self::windows::{effective_line_count, extract_statement_windows_prefix_sum};
use crate::{
    config::{DuplicateConfig, TestScope},
    profile::{ProfileView, profile_for},
    spst::{
        collect_spst_tokens_view, compute_ast_shape, enclosing_decl_name, hash_spst_tokens,
        hash_spst_u64, is_class_member_container_node, is_exported_node, is_structural_barrel_node,
        weighted_token_len,
    },
};

/// Extracts cacheable normalized clone fragments from one parsed source file.
#[must_use]
pub fn extract_fragments(
    rel_path: &str,
    lang: Language,
    tree: &Tree,
    source: &[u8],
    config: &DuplicateConfig,
) -> Vec<DuplicateFragment> {
    let skip_file = (lang == Language::Swift
        && config.noise_guards.skip_swift_interfaces
        && rel_path.ends_with(".swiftinterface"))
        || (config.test_scope == TestScope::SkipTests && is_test_path(rel_path));

    let mut out = Vec::new();
    if !skip_file && let Some(profile) = profile_for(lang) {
        let view = profile.as_view();
        let mut seen_spans = BTreeSet::new();
        let mut ctx = ExtractCtx {
            lang: Some(lang),
            lang_key: lang.as_str(),
            profile: &view,
            source,
            config,
            seen_spans: &mut seen_spans,
            out: &mut out,
        };
        walk_node(tree.root_node(), &mut ctx);
    }
    out
}

/// Extracts clone fragments from one source file parsed by a dynamic grammar.
#[must_use]
pub fn extract_fragments_for_dynamic(
    rel_path: &str,
    grammar: &LoadedDynamicGrammar,
    tree: &Tree,
    source: &[u8],
    config: &DuplicateConfig,
) -> Vec<DuplicateFragment> {
    if config.test_scope == TestScope::SkipTests && is_test_path(rel_path) {
        return Vec::new();
    }
    let view = ProfileView::for_dynamic(grammar);
    let mut out = Vec::new();
    let mut seen_spans = BTreeSet::new();
    let mut ctx = ExtractCtx {
        lang: None,
        lang_key: grammar.id.as_str(),
        profile: &view,
        source,
        config,
        seen_spans: &mut seen_spans,
        out: &mut out,
    };
    walk_node(tree.root_node(), &mut ctx);
    out
}

pub(super) struct ExtractCtx<'a> {
    pub(super) lang: Option<Language>,
    pub(super) lang_key: &'a str,
    pub(super) profile: &'a ProfileView<'a>,
    pub(super) source: &'a [u8],
    pub(super) config: &'a DuplicateConfig,
    pub(super) seen_spans: &'a mut BTreeSet<(usize, usize)>,
    pub(super) out: &'a mut Vec<DuplicateFragment>,
}

fn walk_node(node: Node<'_>, ctx: &mut ExtractCtx<'_>) {
    let kind = node.kind();
    let skip_rust_test = ctx.lang == Some(Language::Rust)
        && ctx.config.test_scope == TestScope::SkipTests
        && is_rust_test_block(node, ctx.source);
    if ctx.profile.is_comment(kind)
        || ctx.profile.is_skipped_subtree(kind)
        || is_structural_barrel_node(node, ctx.lang)
        || skip_rust_test
    {
        return;
    }

    let raw_lines = node_line_count(node);
    if raw_lines >= ctx.config.warn_lines && ctx.profile.is_candidate_subtree(kind) {
        let lines = effective_line_count(node, raw_lines, ctx.profile, ctx.config);
        if lines >= ctx.config.warn_lines {
            extract_candidate_unit(node, lines, ctx);
        }
    }

    let skip_member_windows =
        ctx.config.noise_guards.skip_class_member_windows && is_class_member_container_node(node);
    if ctx.profile.is_statement_container(kind) && !skip_member_windows {
        extract_statement_windows_prefix_sum(node, ctx);
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_node(child, ctx);
    }
}

fn extract_candidate_unit(node: Node<'_>, lines: usize, ctx: &mut ExtractCtx<'_>) {
    let enc_bytes = enclosing_decl_name(node, ctx.source);
    let mut tokens = Vec::new();
    collect_spst_tokens_view(
        node,
        ctx.lang,
        ctx.profile,
        ctx.source,
        ctx.config,
        enc_bytes,
        &mut tokens,
    );
    let weight = weighted_token_len(&tokens);
    let span = node_span(node);
    if weight < ctx.config.warn_tokens || !ctx.seen_spans.insert((span.byte_start, span.byte_end)) {
        return;
    }
    let digest = hash_spst_tokens(
        ctx.lang_key,
        &tokens,
        ctx.config.identifier_mode,
        ctx.config.literal_mode,
    );
    let scope = enc_bytes.and_then(|b| str::from_utf8(b).ok().map(str::to_owned));
    let is_exported = is_exported_node(node, ctx.source);
    let ast_shape = compute_ast_shape(node);
    let subtree_hashes = if ctx.config.tier3_enabled {
        collect_unit_multiset(node, ctx, enc_bytes)
    } else {
        Vec::new()
    };
    let (stmt_hashes, stmt_weights) = collect_direct_stmt_hashes(node, ctx, enc_bytes);

    ctx.out.push(DuplicateFragment {
        language: ctx.lang_key.to_owned(),
        digest,
        span,
        tokens: weight,
        lines,
        tier: 1,
        scope,
        is_exported,
        ast_shape,
        subtree_hashes,
        stmt_hashes,
        stmt_weights,
    });
}

fn collect_direct_stmt_hashes(
    node: Node<'_>,
    ctx: &ExtractCtx<'_>,
    enc_bytes: Option<&[u8]>,
) -> (Vec<u64>, Vec<usize>) {
    let body = node.child_by_field_name("body").unwrap_or(node);
    let mut hashes = Vec::new();
    let mut weights = Vec::new();
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        let kind = child.kind();
        if ctx.profile.is_comment(kind)
            || ctx.profile.is_skipped_subtree(kind)
            || is_structural_barrel_node(child, ctx.lang)
        {
            continue;
        }
        let mut toks = Vec::new();
        collect_spst_tokens_view(
            child,
            ctx.lang,
            ctx.profile,
            ctx.source,
            ctx.config,
            enc_bytes,
            &mut toks,
        );
        let weight = weighted_token_len(&toks);
        if weight > 0 {
            hashes.push(hash_spst_u64(
                ctx.lang_key,
                &toks,
                ctx.config.identifier_mode,
                ctx.config.literal_mode,
            ));
            weights.push(weight);
        }
    }
    (hashes, weights)
}

fn collect_unit_multiset(
    node: Node<'_>,
    ctx: &ExtractCtx<'_>,
    enc_bytes: Option<&[u8]>,
) -> Vec<u64> {
    const MAX_UNIT_SPAN_BYTES: usize = 512;
    let cap = ctx.config.max_unit_tokens;
    let mut hashes = Vec::new();
    let mut toks = Vec::new();
    let mut cursor = node.walk();
    loop {
        if hashes.len() >= cap {
            break;
        }
        let cur = cursor.node();
        let kind = cur.kind();
        let skipped = ctx.profile.is_comment(kind)
            || ctx.profile.is_skipped_subtree(kind)
            || is_structural_barrel_node(cur, ctx.lang);
        if !skipped {
            let span_bytes = cur.end_byte().saturating_sub(cur.start_byte());
            let child_count = cur.named_child_count();
            if !ctx.profile.is_statement_container(kind)
                && (1..=8).contains(&child_count)
                && span_bytes <= MAX_UNIT_SPAN_BYTES
            {
                toks.clear();
                collect_spst_tokens_view(
                    cur,
                    ctx.lang,
                    ctx.profile,
                    ctx.source,
                    ctx.config,
                    enc_bytes,
                    &mut toks,
                );
                let w = weighted_token_len(&toks);
                if (2..=32).contains(&w) {
                    hashes.push(hash_spst_u64(
                        ctx.lang_key,
                        &toks,
                        ctx.config.identifier_mode,
                        ctx.config.literal_mode,
                    ));
                }
            }
            if cursor.goto_first_child() {
                continue;
            }
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return hashes;
            }
        }
    }
    hashes
}

pub(super) fn is_rust_test_block(node: Node<'_>, source: &[u8]) -> bool {
    matches!(node.kind(), "mod_item" | "function_item") && has_test_attribute(node, source)
}
