//! Extracts clone blocks per file with linear prefix-sum windows.
//!
//! Builds Scope-Partitioned Parameterized Syntax Tree (SPST) tokens and extra
//! Tier-2 and Tier-3 fields.

use std::collections::BTreeSet;

use kiban_core::{cache::DuplicateFragment, diagnostic::Span};
use kiban_syntax::{
    Node, Tree, dynamic::LoadedDynamicGrammar, lang::Language, node_line_count, node_span,
    path::is_test_path, rust_scope::has_test_attribute,
};

use crate::{
    config::{DuplicateConfig, TestScope},
    profile::{ProfileView, profile_for},
    spst::{
        SpstToken, collect_spst_tokens_view, compute_ast_shape, enclosing_decl_name,
        hash_spst_tokens, hash_spst_u64, is_class_member_container, is_exported_node,
        weighted_token_len,
    },
};

struct StatementEntry<'a> {
    span: Span,
    weight: usize,
    tokens: Vec<SpstToken<'a>>,
    digest_u64: u64,
}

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

struct ExtractCtx<'a> {
    lang: Option<Language>,
    lang_key: &'a str,
    profile: &'a ProfileView<'a>,
    source: &'a [u8],
    config: &'a DuplicateConfig,
    seen_spans: &'a mut BTreeSet<(usize, usize)>,
    out: &'a mut Vec<DuplicateFragment>,
}

fn walk_node(node: Node<'_>, ctx: &mut ExtractCtx<'_>) {
    let kind = node.kind();
    let skip_rust_test = ctx.lang == Some(Language::Rust)
        && ctx.config.test_scope == TestScope::SkipTests
        && is_rust_test_block(node, ctx.source);
    if ctx.profile.is_comment(kind) || ctx.profile.is_skipped_subtree(kind) || skip_rust_test {
        return;
    }

    let lines = node_line_count(node);
    if lines >= ctx.config.warn_lines && ctx.profile.is_candidate_subtree(kind) {
        extract_candidate_unit(node, lines, ctx);
    }

    let skip_member_windows =
        ctx.config.noise_guards.skip_class_member_windows && is_class_member_container(kind);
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
    let stmt_hashes = collect_direct_stmt_hashes(node, ctx, enc_bytes);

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
    });
}

/// Extracts statement windows in `O(N)` using prefix sums with zero fixed
/// container-size or window-statement caps.
fn extract_statement_windows_prefix_sum(container: Node<'_>, ctx: &mut ExtractCtx<'_>) {
    let enc_bytes = enclosing_decl_name(container, ctx.source);
    let mut stmts: Vec<StatementEntry<'_>> = Vec::new();
    let mut cursor = container.walk();
    for child in container.named_children(&mut cursor) {
        let kind = child.kind();
        if ctx.profile.is_comment(kind) || ctx.profile.is_skipped_subtree(kind) {
            continue;
        }
        if ctx.lang == Some(Language::Rust)
            && ctx.config.test_scope == TestScope::SkipTests
            && is_rust_test_block(child, ctx.source)
        {
            continue;
        }
        let mut tokens = Vec::new();
        collect_spst_tokens_view(
            child,
            ctx.lang,
            ctx.profile,
            ctx.source,
            ctx.config,
            enc_bytes,
            &mut tokens,
        );
        let weight = weighted_token_len(&tokens);
        if weight == 0 {
            continue;
        }
        let digest_u64 = hash_spst_u64(
            ctx.lang_key,
            &tokens,
            ctx.config.identifier_mode,
            ctx.config.literal_mode,
        );
        stmts.push(StatementEntry {
            span: node_span(child),
            weight,
            tokens,
            digest_u64,
        });
    }

    if stmts.len() < 2 {
        return;
    }

    // Prefix sums over weighted tokens find the shortest end index for every
    // start in linear time. There is no fixed statement cap.
    let mut prefix_w: Vec<usize> = Vec::with_capacity(stmts.len() + 1);
    prefix_w.push(0);
    for stmt in &stmts {
        let prev = prefix_w.last().copied().unwrap_or(0);
        prefix_w.push(prev.saturating_add(stmt.weight));
    }

    let scope = enc_bytes.and_then(|b| str::from_utf8(b).ok().map(str::to_owned));
    let meta = ContainerMeta {
        scope: scope.as_deref(),
        visibility: if is_exported_node(container, ctx.source) {
            ExportVisibility::Exported
        } else {
            ExportVisibility::Private
        },
        ast_shape: compute_ast_shape(container),
    };

    emit_full_container_fragment(&stmts, &prefix_w, meta, ctx);
    emit_two_pointer_windows(&stmts, &prefix_w, meta, ctx);
}

#[derive(Clone, Copy)]
enum ExportVisibility {
    Exported,
    Private,
}

#[derive(Clone, Copy)]
struct ContainerMeta<'a> {
    scope: Option<&'a str>,
    visibility: ExportVisibility,
    ast_shape: u64,
}

const fn merge_span_range(mut first: Span, last: Span) -> Span {
    first.end_line = last.end_line;
    first.end_column = last.end_column;
    first.byte_end = last.byte_end;
    first
}

impl ContainerMeta<'_> {
    fn push_fragment(
        self,
        ctx: &mut ExtractCtx<'_>,
        span: Span,
        (tokens, lines): (usize, usize),
        digest: String,
        (subtree_hashes, stmt_hashes): (Vec<u64>, Vec<u64>),
    ) {
        ctx.out.push(DuplicateFragment {
            language: ctx.lang_key.to_owned(),
            digest,
            span,
            tokens,
            lines,
            tier: 1,
            scope: self.scope.map(str::to_owned),
            is_exported: matches!(self.visibility, ExportVisibility::Exported),
            ast_shape: self.ast_shape,
            subtree_hashes,
            stmt_hashes,
        });
    }
}

fn emit_full_container_fragment(
    stmts: &[StatementEntry<'_>],
    prefix_w: &[usize],
    meta: ContainerMeta<'_>,
    ctx: &mut ExtractCtx<'_>,
) {
    let Some((total_w, total_lines, full_span)) =
        stmts.first().zip(stmts.last()).and_then(|(first, last)| {
            let total_w = prefix_w.last().copied().unwrap_or(0);
            let total_lines = last.span.end_line.saturating_sub(first.span.line) + 1;
            let full_span = merge_span_range(first.span, last.span);
            (total_w >= ctx.config.warn_tokens
                && total_lines >= ctx.config.warn_lines
                && ctx
                    .seen_spans
                    .insert((full_span.byte_start, full_span.byte_end)))
            .then_some((total_w, total_lines, full_span))
        })
    else {
        return;
    };
    let mut all_toks = Vec::with_capacity(total_w);
    for stmt in stmts {
        all_toks.extend_from_slice(&stmt.tokens);
    }
    let digest = hash_spst_tokens(
        ctx.lang_key,
        &all_toks,
        ctx.config.identifier_mode,
        ctx.config.literal_mode,
    );
    let stmt_hashes: Vec<u64> = stmts.iter().map(|s| s.digest_u64).collect();
    let subtree_hashes = if ctx.config.tier3_enabled {
        let cap = ctx.config.max_unit_tokens;
        stmt_hashes.iter().take(cap).copied().collect()
    } else {
        Vec::new()
    };
    meta.push_fragment(
        ctx,
        full_span,
        (total_w, total_lines),
        digest,
        (subtree_hashes, stmt_hashes),
    );
}

fn emit_two_pointer_windows(
    stmts: &[StatementEntry<'_>],
    prefix_w: &[usize],
    meta: ContainerMeta<'_>,
    ctx: &mut ExtractCtx<'_>,
) {
    let mut right = 1usize;
    let mut window_toks = Vec::new();
    for start in 0..stmts.len() {
        let base_w = prefix_w.get(start).copied().unwrap_or(0);
        let Some(first_stmt) = stmts.get(start) else {
            continue;
        };
        if right <= start + 1 {
            right = start + 1;
        }
        while right < stmts.len() {
            let cur_w = prefix_w.get(right + 1).copied().unwrap_or(0) - base_w;
            let cur_lines = stmts.get(right).map_or(0, |s| {
                s.span.end_line.saturating_sub(first_stmt.span.line) + 1
            });
            if cur_w >= ctx.config.warn_tokens && cur_lines >= ctx.config.warn_lines {
                break;
            }
            right += 1;
        }
        if right >= stmts.len() {
            break;
        }

        let end_candidates = [right, (right + 4).min(stmts.len() - 1)];
        for end_idx in end_candidates {
            if end_idx <= start {
                continue;
            }
            let Some(last_stmt) = stmts.get(end_idx) else {
                continue;
            };
            let w = prefix_w.get(end_idx + 1).copied().unwrap_or(0) - base_w;
            let lines = last_stmt.span.end_line.saturating_sub(first_stmt.span.line) + 1;
            if w < ctx.config.warn_tokens || lines < ctx.config.warn_lines {
                continue;
            }
            let span = merge_span_range(first_stmt.span, last_stmt.span);
            if !ctx.seen_spans.insert((span.byte_start, span.byte_end)) {
                continue;
            }
            window_toks.clear();
            let mut stmt_hashes = Vec::with_capacity(end_idx - start + 1);
            if let Some(slice) = stmts.get(start..=end_idx) {
                for stmt in slice {
                    window_toks.extend_from_slice(&stmt.tokens);
                    stmt_hashes.push(stmt.digest_u64);
                }
            }
            let digest = hash_spst_tokens(
                ctx.lang_key,
                &window_toks,
                ctx.config.identifier_mode,
                ctx.config.literal_mode,
            );
            meta.push_fragment(ctx, span, (w, lines), digest, (Vec::new(), stmt_hashes));
        }
    }
}

fn collect_direct_stmt_hashes(
    node: Node<'_>,
    ctx: &ExtractCtx<'_>,
    enc_bytes: Option<&[u8]>,
) -> Vec<u64> {
    let body = node.child_by_field_name("body").unwrap_or(node);
    let mut hashes = Vec::new();
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        let kind = child.kind();
        if ctx.profile.is_comment(kind) || ctx.profile.is_skipped_subtree(kind) {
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
        if weighted_token_len(&toks) > 0 {
            hashes.push(hash_spst_u64(
                ctx.lang_key,
                &toks,
                ctx.config.identifier_mode,
                ctx.config.literal_mode,
            ));
        }
    }
    hashes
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
        let span_bytes = cur.end_byte().saturating_sub(cur.start_byte());
        if !ctx.profile.is_comment(kind) && !ctx.profile.is_skipped_subtree(kind) {
            let child_count = cur.named_child_count();
            if (1..=8).contains(&child_count) && span_bytes <= MAX_UNIT_SPAN_BYTES {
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
        }

        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return hashes;
            }
        }
    }
    hashes
}

fn is_rust_test_block(node: Node<'_>, source: &[u8]) -> bool {
    matches!(node.kind(), "mod_item" | "function_item") && has_test_attribute(node, source)
}
