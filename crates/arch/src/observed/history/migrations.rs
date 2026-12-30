//! Rule-based and diff-based migration guards using `kiban-index`.

mod diff;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use globset::{Glob, GlobMatcher};
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::{AuditLevel, MigrationGuardConfig, MigrationRule},
};
use kiban_index::FileIndexEntry;
use kiban_syntax::{Node, Parser};

pub use self::diff::tally_diff_replacements;
use self::diff::{contains_whole_ident, read_recent_patch_history};
use super::{MIGRATION_HEURISTIC_RULE_ID, MIGRATION_RULE_ID};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SiteFilter {
    CallsOnly,
    CallsAndImports,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SymbolSite {
    path: String,
    span: Span,
}

/// Runs migration rules and optional diff scans on indexed files.
#[must_use]
pub fn evaluate_migrations(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    config: &MigrationGuardConfig,
    unified_diff: Option<&str>,
    base_ref: Option<&str>,
) -> Vec<Diagnostic> {
    if !config.enabled || config.severity == AuditLevel::Ignore {
        return Vec::new();
    }

    let mut diagnostics = Vec::new();
    let mut declarative_sources = BTreeSet::new();

    for rule in &config.rules {
        declarative_sources.insert(rule.from.clone());
        diagnostics.extend(evaluate_declarative_rule(repo_root, entries, rule, config));
    }

    if config.heuristic_enabled {
        diagnostics.extend(evaluate_heuristic_migrations(
            repo_root,
            entries,
            config,
            unified_diff,
            base_ref,
            &declarative_sources,
        ));
    }

    diagnostics
}

fn evaluate_declarative_rule(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    rule: &MigrationRule,
    config: &MigrationGuardConfig,
) -> Vec<Diagnostic> {
    let scope_matcher = Glob::new(&rule.scope).ok().map(|g| g.compile_matcher());
    let sites = find_symbol_sites(
        repo_root,
        entries,
        &rule.from,
        scope_matcher.as_ref(),
        SiteFilter::CallsAndImports,
    );
    if sites.len() <= rule.allow_remaining {
        return Vec::new();
    }

    let total = sites.len();
    let limit = config.max_remaining_report.max(1);
    let shown = total.min(limit);
    let mut diagnostics = Vec::with_capacity(shown);

    for (idx, site) in sites.into_iter().take(limit).enumerate() {
        let mut note_parts = Vec::new();
        if let Some(reason) = &rule.reason
            && !reason.trim().is_empty()
        {
            note_parts.push(reason.trim().to_owned());
        }
        if total > limit && idx + 1 == shown {
            note_parts.push(format!(
                "showing {shown} of {total} remaining sites (max_remaining_report={limit})"
            ));
        }
        let note = (!note_parts.is_empty()).then(|| note_parts.join("; "));

        diagnostics.push(
            Diagnostic::builder()
                .rule_id(MIGRATION_RULE_ID)
                .path(site.path)
                .span(site.span)
                .severity(config.severity.to_severity())
                .message(format!(
                    "unfinished migration: replace `{}` with `{}` ({total} remaining, allow_remaining={})",
                    rule.from, rule.to, rule.allow_remaining
                ))
                .maybe_note(note)
                .build(),
        );
    }

    diagnostics
}

fn evaluate_heuristic_migrations(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    config: &MigrationGuardConfig,
    unified_diff: Option<&str>,
    base_ref: Option<&str>,
    declarative_sources: &BTreeSet<String>,
) -> Vec<Diagnostic> {
    let mut replacements: BTreeMap<(String, String), usize> = BTreeMap::new();

    if let Some(diff) = unified_diff {
        tally_diff_replacements(diff, &mut replacements);
    }

    let history_patch = read_recent_patch_history(
        repo_root,
        config.heuristic_window_commits,
        unified_diff.is_some().then_some(base_ref).flatten(),
    );
    if let Some(patch) = history_patch.as_deref() {
        tally_diff_replacements(patch, &mut replacements);
    }

    let mut diagnostics = Vec::new();
    let limit = config.max_remaining_report.max(1);

    for ((from, to), migrated_count) in replacements {
        if migrated_count < config.min_migrated_sites || declarative_sources.contains(&from) {
            continue;
        }
        let sites = find_symbol_sites(repo_root, entries, &from, None, SiteFilter::CallsOnly);
        if sites.is_empty() {
            continue;
        }
        let total = sites.len();
        let shown = total.min(limit);
        for (idx, site) in sites.into_iter().take(limit).enumerate() {
            let note = if total > limit && idx + 1 == shown {
                format!(
                    "migrate remaining `{from}` calls to `{to}` or add an explicit rule in history.migrations.rules; showing {shown} of {total} remaining sites"
                )
            } else {
                format!(
                    "migrate remaining `{from}` calls to `{to}` or add an explicit rule in history.migrations.rules"
                )
            };
            diagnostics.push(
                Diagnostic::builder()
                    .rule_id(MIGRATION_HEURISTIC_RULE_ID)
                    .path(site.path)
                    .span(site.span)
                    .severity(config.severity.to_severity())
                    .message(format!(
                        "possible unfinished migration: `{from}` replaced by `{to}` at {migrated_count} site(s), but `{from}` is still called here ({total} remaining)"
                    ))
                    .note(note)
                    .build(),
            );
        }
    }

    diagnostics
}

fn find_symbol_sites(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    symbol: &str,
    scope_matcher: Option<&GlobMatcher>,
    filter: SiteFilter,
) -> Vec<SymbolSite> {
    let mut parser = Parser::new();
    let mut sites = Vec::new();

    for entry in entries {
        if let Some(matcher) = scope_matcher
            && !matcher.is_match(&entry.path)
        {
            continue;
        }
        let indexed_ref = entry
            .references
            .binary_search_by(|r| r.as_str().cmp(symbol))
            .is_ok();
        let indexed_import = filter == SiteFilter::CallsAndImports
            && entry
                .imports
                .iter()
                .any(|imp| contains_whole_ident(imp, symbol));
        if !indexed_ref && !indexed_import {
            continue;
        }

        let Ok(source) = fs::read_to_string(repo_root.join(&entry.path)) else {
            continue;
        };
        let Some(grammar) = entry.lang.try_grammar() else {
            continue;
        };
        if parser.set_language(&grammar).is_err() {
            continue;
        }
        let Some(tree) = parser.parse(&source, None) else {
            continue;
        };
        collect_ast_sites(
            tree.root_node(),
            &entry.path,
            source.as_bytes(),
            symbol,
            filter,
            &mut sites,
        );
    }

    sites.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.span.line.cmp(&b.span.line))
            .then_with(|| a.span.column.cmp(&b.span.column))
    });
    sites.dedup_by(|a, b| {
        a.path == b.path && a.span.line == b.span.line && a.span.column == b.span.column
    });
    sites
}

fn collect_ast_sites(
    root: Node<'_>,
    path: &str,
    bytes: &[u8],
    symbol: &str,
    filter: SiteFilter,
    out: &mut Vec<SymbolSite>,
) {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let kind = node.kind();
        let mut descend = !is_comment_syntax(kind);

        if descend && is_call_syntax(kind) {
            if extract_callee_ident(node, bytes).as_deref() == Some(symbol) {
                out.push(SymbolSite {
                    path: path.to_owned(),
                    span: span_of(node),
                });
            }
        } else if descend
            && filter == SiteFilter::CallsAndImports
            && is_import_syntax(kind)
            && let Some(text) = slice_text(node, bytes)
            && contains_whole_ident(text, symbol)
        {
            out.push(SymbolSite {
                path: path.to_owned(),
                span: span_of(node),
            });
            descend = false;
        }

        if descend && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn extract_callee_ident(call_node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let target = match call_node.kind() {
        "method_call_expression" => call_node.child_by_field_name("name")?,
        "macro_invocation" => call_node.child_by_field_name("macro")?,
        _ => call_node
            .child_by_field_name("function")
            .or_else(|| call_node.named_child(0))?,
    };
    let raw = slice_text(target, bytes)?.trim().trim_end_matches('!');
    let tail = raw.rsplit(['.', ':']).next().unwrap_or(raw);
    let clean: String = tail
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!clean.is_empty()).then_some(clean)
}

fn is_comment_syntax(kind: &str) -> bool {
    matches!(
        kind,
        "comment" | "line_comment" | "block_comment" | "multiline_comment"
    )
}

fn is_call_syntax(kind: &str) -> bool {
    matches!(
        kind,
        "call_expression"
            | "function_call"
            | "method_call_expression"
            | "macro_invocation"
            | "call"
    )
}

fn is_import_syntax(kind: &str) -> bool {
    matches!(
        kind,
        "use_declaration" | "import_statement" | "import_declaration" | "extern_crate_declaration"
    )
}

fn slice_text<'a>(node: Node<'_>, bytes: &'a [u8]) -> Option<&'a str> {
    bytes
        .get(node.start_byte()..node.end_byte())
        .and_then(|s| str::from_utf8(s).ok())
}

fn span_of(node: Node<'_>) -> Span {
    let s = node.start_position();
    let e = node.end_position();
    Span {
        line: s.row + 1,
        column: s.column + 1,
        end_line: e.row + 1,
        end_column: e.column + 1,
        byte_start: node.start_byte(),
        byte_end: node.end_byte(),
    }
}
