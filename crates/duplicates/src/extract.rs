//! Per-file syntax fragment hashing with BLAKE3.

use std::collections::{BTreeSet, HashMap};

use kiban_core::cache::DuplicateFragment;
use kiban_core::diagnostic::Span;
use kiban_syntax::lang::Language;
use kiban_syntax::rust_scope::has_test_attribute;
use kiban_syntax::{Node, Tree, node_line_count, node_span};

use crate::config::{DuplicateConfig, IdentifierMode, LiteralMode, TestScope};
use crate::profile::{LanguageProfile, profile_for};

const MAX_WINDOW_STMTS: usize = 12;
const MAX_CONTAINER_STMTS: usize = 256;

#[derive(Debug, Clone, Copy)]
enum RawToken<'a> {
    Ident(&'a [u8]),
    Literal(&'a [u8]),
    Exact(u16, &'a [u8]),
}

struct StatementTokens<'a> {
    span: Span,
    tokens: Vec<RawToken<'a>>,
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
    let Some(profile) = profile_for(lang) else {
        return Vec::new();
    };
    if config.test_scope == TestScope::SkipTests && is_test_path(rel_path) {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut seen_spans = BTreeSet::new();
    let mut ctx = ExtractCtx {
        lang,
        profile,
        source,
        config,
        seen_spans: &mut seen_spans,
        out: &mut out,
    };
    walk_node(tree.root_node(), &mut ctx);
    out
}

struct ExtractCtx<'a> {
    lang: Language,
    profile: &'static LanguageProfile,
    source: &'a [u8],
    config: &'a DuplicateConfig,
    seen_spans: &'a mut BTreeSet<(usize, usize)>,
    out: &'a mut Vec<DuplicateFragment>,
}

fn walk_node(node: Node<'_>, ctx: &mut ExtractCtx<'_>) {
    let kind = node.kind();
    if ctx.profile.is_comment(kind) || ctx.profile.is_skipped_subtree(kind) {
        return;
    }
    if ctx.lang == Language::Rust
        && ctx.config.test_scope == TestScope::SkipTests
        && is_rust_test_block(node, ctx.source)
    {
        return;
    }

    let lines = node_line_count(node);
    if lines >= ctx.config.warn_lines && ctx.profile.is_candidate_subtree(kind) {
        let mut tokens = Vec::new();
        collect_tokens(node, ctx.profile, ctx.source, &mut tokens);
        maybe_record(node_span(node), lines, &tokens, ctx);
    }

    if ctx.profile.is_statement_container(kind) {
        extract_statement_windows(node, ctx);
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_node(child, ctx);
    }
}

fn extract_statement_windows(container: Node<'_>, ctx: &mut ExtractCtx<'_>) {
    let mut stmts: Vec<StatementTokens<'_>> = Vec::new();
    let mut cursor = container.walk();
    for child in container.named_children(&mut cursor) {
        let kind = child.kind();
        if ctx.profile.is_comment(kind) || ctx.profile.is_skipped_subtree(kind) {
            continue;
        }
        if ctx.lang == Language::Rust
            && ctx.config.test_scope == TestScope::SkipTests
            && is_rust_test_block(child, ctx.source)
        {
            continue;
        }
        let mut tokens = Vec::new();
        collect_tokens(child, ctx.profile, ctx.source, &mut tokens);
        if tokens.is_empty() {
            continue;
        }
        stmts.push(StatementTokens {
            span: node_span(child),
            tokens,
        });
        if stmts.len() >= MAX_CONTAINER_STMTS {
            break;
        }
    }

    if stmts.len() < 2 {
        return;
    }

    let mut window_tokens = Vec::new();
    for start in 0..stmts.len() {
        window_tokens.clear();
        window_tokens.extend_from_slice(&stmts[start].tokens);
        let max_end = (start + MAX_WINDOW_STMTS).min(stmts.len());
        let mut recorded_warn = false;
        for end in (start + 1)..max_end {
            window_tokens.extend_from_slice(&stmts[end].tokens);
            let first = stmts[start].span;
            let last = stmts[end].span;
            let lines = last.end_line.saturating_sub(first.line) + 1;
            if lines < ctx.config.warn_lines || window_tokens.len() < ctx.config.warn_tokens {
                continue;
            }
            let crosses_error =
                lines >= ctx.config.error_lines || window_tokens.len() >= ctx.config.error_tokens;
            if !recorded_warn || crosses_error {
                let span = Span {
                    line: first.line,
                    column: first.column,
                    end_line: last.end_line,
                    end_column: last.end_column,
                    byte_start: first.byte_start,
                    byte_end: last.byte_end,
                };
                maybe_record(span, lines, &window_tokens, ctx);
                recorded_warn = true;
            }
            if crosses_error {
                break;
            }
        }
    }
}

fn maybe_record(span: Span, lines: usize, tokens: &[RawToken<'_>], ctx: &mut ExtractCtx<'_>) {
    if lines < ctx.config.warn_lines || tokens.len() < ctx.config.warn_tokens {
        return;
    }
    if !ctx.seen_spans.insert((span.byte_start, span.byte_end)) {
        return;
    }
    let digest = hash_normalized_tokens(
        ctx.lang.as_key(),
        tokens,
        ctx.config.identifier_mode,
        ctx.config.literal_mode,
    );
    ctx.out.push(DuplicateFragment {
        language: ctx.lang.as_key().to_owned(),
        digest,
        span,
        tokens: tokens.len(),
        lines,
    });
}

fn collect_tokens<'a>(
    node: Node<'_>,
    profile: &LanguageProfile,
    source: &'a [u8],
    out: &mut Vec<RawToken<'a>>,
) {
    let kind = node.kind();
    if profile.is_comment(kind) || profile.is_skipped_subtree(kind) {
        return;
    }
    if profile.is_literal(kind) {
        let slice = node_bytes(node, source);
        if !slice.is_empty() {
            out.push(RawToken::Literal(slice));
        }
        return;
    }
    if node.child_count() == 0 {
        let slice = node_bytes(node, source);
        if slice.is_empty() {
            return;
        }
        if profile.is_identifier(kind) {
            out.push(RawToken::Ident(slice));
        } else {
            out.push(RawToken::Exact(node.kind_id(), slice));
        }
        return;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_tokens(child, profile, source, out);
    }
}

fn hash_normalized_tokens(
    lang_key: &str,
    tokens: &[RawToken<'_>],
    ident_mode: IdentifierMode,
    lit_mode: LiteralMode,
) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(lang_key.as_bytes());
    hasher.update(&[0u8]);

    let mut ident_ids: HashMap<&[u8], u32> = HashMap::new();
    let mut lit_ids: HashMap<&[u8], u32> = HashMap::new();
    let mut next_ident = 0u32;
    let mut next_lit = 0u32;

    for token in tokens {
        match *token {
            RawToken::Ident(raw) => match ident_mode {
                IdentifierMode::AlphaRename => {
                    let id = *ident_ids.entry(raw).or_insert_with(|| {
                        let cur = next_ident;
                        next_ident = next_ident.saturating_add(1);
                        cur
                    });
                    hasher.update(&[1u8]);
                    hasher.update(&id.to_le_bytes());
                }
                IdentifierMode::Exact => {
                    hasher.update(&[2u8]);
                    hasher.update(raw);
                    hasher.update(&[0u8]);
                }
            },
            RawToken::Literal(raw) => match lit_mode {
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
            RawToken::Exact(kind_id, raw) => {
                hasher.update(&[5u8]);
                hasher.update(&kind_id.to_le_bytes());
                hasher.update(raw);
                hasher.update(&[0u8]);
            }
        }
    }

    let hex = hasher.finalize().to_hex();
    hex.as_str()[..32].to_owned()
}

fn node_bytes<'a>(node: Node<'_>, source: &'a [u8]) -> &'a [u8] {
    source
        .get(node.start_byte()..node.end_byte())
        .unwrap_or(&[])
}

fn is_rust_test_block(node: Node<'_>, source: &[u8]) -> bool {
    matches!(node.kind(), "mod_item" | "function_item") && has_test_attribute(node, source)
}

fn is_test_path(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    let leaf = lower.rsplit_once('/').map_or(lower.as_str(), |(_, f)| f);
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.starts_with("benches/")
        || lower.contains("/benches/")
        || lower.starts_with("examples/")
        || lower.contains("/examples/")
        || lower.starts_with("__tests__/")
        || lower.contains("/__tests__/")
        || leaf == "tests.rs"
        || leaf.ends_with("_test.go")
        || leaf.ends_with(".test.ts")
        || leaf.ends_with(".test.tsx")
        || leaf.ends_with(".spec.ts")
        || leaf.ends_with(".spec.tsx")
        || leaf.ends_with("tests.swift")
}
