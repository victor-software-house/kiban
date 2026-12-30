//! Builds code windows and skips short noise blocks.

use kiban_core::{cache::DuplicateFragment, diagnostic::Span};
use kiban_syntax::{Node, lang::Language, node_line_count, node_span};

use super::{ExtractCtx, is_rust_test_block};
use crate::{
    config::{DuplicateConfig, TestScope},
    profile::ProfileView,
    spst::{
        SpstToken, collect_spst_tokens_view, compute_ast_shape, enclosing_decl_name,
        hash_spst_tokens, hash_spst_u64, is_exported_node, is_structural_barrel_node,
        weighted_token_len,
    },
};

struct StatementEntry<'a> {
    span: Span,
    weight: usize,
    extra_literal_lines: usize,
    is_trivial_lookup_arm: bool,
    tokens: Vec<SpstToken<'a>>,
    digest_u64: u64,
}

struct WindowPrefixSums {
    weights: Vec<usize>,
    extra_lines: Vec<usize>,
    non_trivial: Vec<usize>,
}

impl WindowPrefixSums {
    fn build(stmts: &[StatementEntry<'_>]) -> Self {
        let cap = stmts.len() + 1;
        let mut weights = Vec::with_capacity(cap);
        let mut extra_lines = Vec::with_capacity(cap);
        let mut non_trivial = Vec::with_capacity(cap);
        weights.push(0usize);
        extra_lines.push(0usize);
        non_trivial.push(0usize);
        for stmt in stmts {
            let prev_w = weights.last().copied().unwrap_or(0);
            weights.push(prev_w.saturating_add(stmt.weight));
            let prev_extra = extra_lines.last().copied().unwrap_or(0);
            extra_lines.push(prev_extra.saturating_add(stmt.extra_literal_lines));
            let prev_nt = non_trivial.last().copied().unwrap_or(0);
            let inc = usize::from(!stmt.is_trivial_lookup_arm);
            non_trivial.push(prev_nt.saturating_add(inc));
        }
        Self {
            weights,
            extra_lines,
            non_trivial,
        }
    }

    fn total_weight(&self) -> usize {
        self.weights.last().copied().unwrap_or(0)
    }

    fn total_extra_lines(&self) -> usize {
        self.extra_lines.last().copied().unwrap_or(0)
    }

    fn weight_range(&self, start: usize, end_inclusive: usize) -> usize {
        self.weights
            .get(end_inclusive + 1)
            .copied()
            .unwrap_or(0)
            .saturating_sub(self.weights.get(start).copied().unwrap_or(0))
    }

    fn extra_lines_range(&self, start: usize, end_inclusive: usize) -> usize {
        self.extra_lines
            .get(end_inclusive + 1)
            .copied()
            .unwrap_or(0)
            .saturating_sub(self.extra_lines.get(start).copied().unwrap_or(0))
    }

    fn is_all_trivial(&self, start: usize, end_inclusive: usize) -> bool {
        self.non_trivial
            .get(end_inclusive + 1)
            .copied()
            .unwrap_or(0)
            == self.non_trivial.get(start).copied().unwrap_or(0)
    }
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
        (subtree_hashes, stmt_hashes, stmt_weights): (Vec<u64>, Vec<u64>, Vec<usize>),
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
            stmt_weights,
        });
    }
}

/// Computes the effective line span of `node`, subtracting internal newlines
/// inside literal nodes when `collapse_multiline_literals` is enabled.
pub(super) fn effective_line_count(
    node: Node<'_>,
    raw_lines: usize,
    profile: &ProfileView<'_>,
    config: &DuplicateConfig,
) -> usize {
    if config.noise_guards.collapse_multiline_literals {
        raw_lines
            .saturating_sub(extra_literal_lines(node, profile))
            .max(1)
    } else {
        raw_lines
    }
}

fn extra_literal_lines(node: Node<'_>, profile: &ProfileView<'_>) -> usize {
    let mut extra = 0usize;
    let mut cursor = node.walk();
    loop {
        let cur = cursor.node();
        let kind = cur.kind();
        let descend = if profile.is_literal(kind) {
            extra = extra.saturating_add(
                cur.end_position()
                    .row
                    .saturating_sub(cur.start_position().row),
            );
            false
        } else {
            !profile.is_comment(kind) && !profile.is_skipped_subtree(kind)
        };
        if descend && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return extra;
            }
        }
    }
}

fn is_trivial_lookup_arm(node: Node<'_>) -> bool {
    node_line_count(node) <= 2 && !contains_block_node(node)
}

fn contains_block_node(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    loop {
        if matches!(cursor.node().kind(), "block" | "statement_block") {
            return true;
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return false;
            }
        }
    }
}

fn is_top_level_declaration(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "function_item"
            | "function_declaration"
            | "function_definition"
            | "method_declaration"
            | "method_definition"
            | "class_definition"
            | "class_declaration"
            | "decorated_definition"
            | "struct_item"
            | "enum_item"
            | "trait_item"
            | "impl_item"
            | "type_declaration"
            | "interface_declaration"
    ) || (node.kind() == "export_statement" && node.child_by_field_name("declaration").is_some())
}

/// Extracts statement windows in `O(N)` using prefix sums with zero fixed
/// container-size or window-statement caps.
#[optimize(speed)]
pub(super) fn extract_statement_windows_prefix_sum(container: Node<'_>, ctx: &mut ExtractCtx<'_>) {
    let enc_bytes = enclosing_decl_name(container, ctx.source);
    let is_lookup_switch = ctx.config.noise_guards.skip_lookup_switch_windows
        && matches!(container.kind(), "match_block" | "switch_body");
    let skip_top_decls = ctx.config.noise_guards.skip_class_member_windows
        && matches!(
            container.kind(),
            "source_file" | "program" | "module" | "chunk" | "translation_unit"
        );
    let mut stmts: Vec<StatementEntry<'_>> = Vec::new();
    let mut cursor = container.walk();
    for child in container.named_children(&mut cursor) {
        let kind = child.kind();
        if ctx.profile.is_comment(kind)
            || ctx.profile.is_skipped_subtree(kind)
            || is_structural_barrel_node(child, ctx.lang)
            || (skip_top_decls && is_top_level_declaration(child))
        {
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
        let extra_lit = if ctx.config.noise_guards.collapse_multiline_literals {
            extra_literal_lines(child, ctx.profile)
        } else {
            0
        };
        stmts.push(StatementEntry {
            span: node_span(child),
            weight,
            extra_literal_lines: extra_lit,
            is_trivial_lookup_arm: is_lookup_switch && is_trivial_lookup_arm(child),
            tokens,
            digest_u64,
        });
    }

    if stmts.len() < 2 || (is_lookup_switch && stmts.iter().all(|s| s.is_trivial_lookup_arm)) {
        return;
    }

    // Prefix sums over weighted tokens find the shortest end index for every
    // start in linear time. There is no fixed statement cap.
    let prefix = WindowPrefixSums::build(&stmts);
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

    emit_full_container_fragment(&stmts, &prefix, meta, ctx);
    emit_two_pointer_windows(&stmts, &prefix, meta, ctx);
}

fn emit_full_container_fragment(
    stmts: &[StatementEntry<'_>],
    prefix: &WindowPrefixSums,
    meta: ContainerMeta<'_>,
    ctx: &mut ExtractCtx<'_>,
) {
    let Some((total_w, total_lines, full_span)) =
        stmts.first().zip(stmts.last()).and_then(|(first, last)| {
            let total_w = prefix.total_weight();
            let raw_lines = last.span.end_line.saturating_sub(first.span.line) + 1;
            let total_lines = raw_lines.saturating_sub(prefix.total_extra_lines()).max(1);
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
    let stmt_weights: Vec<usize> = stmts.iter().map(|s| s.weight).collect();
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
        (subtree_hashes, stmt_hashes, stmt_weights),
    );
}

#[optimize(speed)]
fn emit_two_pointer_windows(
    stmts: &[StatementEntry<'_>],
    prefix: &WindowPrefixSums,
    meta: ContainerMeta<'_>,
    ctx: &mut ExtractCtx<'_>,
) {
    let mut right = 1usize;
    let mut window_toks = Vec::new();
    for start in 0..stmts.len() {
        let Some(first_stmt) = stmts.get(start) else {
            continue;
        };
        if right <= start + 1 {
            right = start + 1;
        }
        while right < stmts.len() {
            let cur_w = prefix.weight_range(start, right);
            let raw_lines = stmts.get(right).map_or(0, |s| {
                s.span.end_line.saturating_sub(first_stmt.span.line) + 1
            });
            let cur_lines = raw_lines
                .saturating_sub(prefix.extra_lines_range(start, right))
                .max(1);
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
            if end_idx <= start || prefix.is_all_trivial(start, end_idx) {
                continue;
            }
            let Some(last_stmt) = stmts.get(end_idx) else {
                continue;
            };
            let w = prefix.weight_range(start, end_idx);
            let raw_lines = last_stmt.span.end_line.saturating_sub(first_stmt.span.line) + 1;
            let lines = raw_lines
                .saturating_sub(prefix.extra_lines_range(start, end_idx))
                .max(1);
            if w < ctx.config.warn_tokens || lines < ctx.config.warn_lines {
                continue;
            }
            let span = merge_span_range(first_stmt.span, last_stmt.span);
            if !ctx.seen_spans.insert((span.byte_start, span.byte_end)) {
                continue;
            }
            window_toks.clear();
            let count = end_idx - start + 1;
            let mut stmt_hashes = Vec::with_capacity(count);
            let mut stmt_weights = Vec::with_capacity(count);
            if let Some(slice) = stmts.get(start..=end_idx) {
                for stmt in slice {
                    window_toks.extend_from_slice(&stmt.tokens);
                    stmt_hashes.push(stmt.digest_u64);
                    stmt_weights.push(stmt.weight);
                }
            }
            let digest = hash_spst_tokens(
                ctx.lang_key,
                &window_toks,
                ctx.config.identifier_mode,
                ctx.config.literal_mode,
            );
            meta.push_fragment(
                ctx,
                span,
                (w, lines),
                digest,
                (Vec::new(), stmt_hashes, stmt_weights),
            );
        }
    }
}
