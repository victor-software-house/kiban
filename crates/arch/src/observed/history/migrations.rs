//! Rule-based and diff-based migration guards using `kiban-index`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::{Command, Stdio},
};

use globset::{Glob, GlobMatcher};
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    plan::{AuditLevel, MigrationGuardConfig, MigrationRule},
};
use kiban_index::FileIndexEntry;
use kiban_syntax::{Node, Parser};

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

        diagnostics.push(Diagnostic {
            rule_id: MIGRATION_RULE_ID.to_owned(),
            path: site.path,
            span: site.span,
            severity: config.severity.to_severity(),
            message: format!(
                "unfinished migration: replace `{}` with `{}` ({total} remaining, allow_remaining={})",
                rule.from, rule.to, rule.allow_remaining
            ),
            note,
            fix: None,
            related: Vec::new(),
        });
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
            diagnostics.push(Diagnostic {
                rule_id: MIGRATION_HEURISTIC_RULE_ID.to_owned(),
                path: site.path,
                span: site.span,
                severity: config.severity.to_severity(),
                message: format!(
                    "possible unfinished migration: `{from}` replaced by `{to}` at {migrated_count} site(s), but `{from}` is still called here ({total} remaining)"
                ),
                note: Some(note),
                fix: None,
                related: Vec::new(),
            });
        }
    }

    diagnostics
}

/// Counts `(old_call, new_call)` swaps across hunks in a unified diff.
pub fn tally_diff_replacements(diff: &str, counts: &mut BTreeMap<(String, String), usize>) {
    let mut removed: Vec<String> = Vec::new();
    let mut added: Vec<String> = Vec::new();

    for line in diff.lines() {
        if line.starts_with("@@ ") || line.starts_with("diff --git ") {
            flush_hunk_replacements(&mut removed, &mut added, counts);
            continue;
        }
        if line.starts_with("--- ") || line.starts_with("+++ ") {
            continue;
        }
        if let Some(body) = line.strip_prefix('-') {
            removed.extend(extract_line_callees(body));
        } else if let Some(body) = line.strip_prefix('+') {
            added.extend(extract_line_callees(body));
        }
    }
    flush_hunk_replacements(&mut removed, &mut added, counts);
}

fn flush_hunk_replacements(
    removed: &mut Vec<String>,
    added: &mut Vec<String>,
    counts: &mut BTreeMap<(String, String), usize>,
) {
    if removed.is_empty() || added.is_empty() {
        removed.clear();
        added.clear();
        return;
    }

    let (net_removed, net_added) = subtract_common_calls(removed, added);
    record_net_replacements(net_removed, net_added, counts);
}

fn subtract_common_calls(
    removed: &mut Vec<String>,
    added: &mut Vec<String>,
) -> (Vec<String>, Vec<String>) {
    let mut rem_bag: BTreeMap<String, usize> = BTreeMap::new();
    for name in removed.iter() {
        *rem_bag.entry(name.clone()).or_default() += 1;
    }
    let mut add_bag: BTreeMap<String, usize> = BTreeMap::new();
    for name in added.iter() {
        *add_bag.entry(name.clone()).or_default() += 1;
    }

    let mut net_removed = Vec::new();
    for name in removed.drain(..) {
        if let Some(add_cnt) = add_bag.get_mut(&name)
            && *add_cnt > 0
        {
            *add_cnt -= 1;
            continue;
        }
        net_removed.push(name);
    }

    let mut net_added = Vec::new();
    for name in added.drain(..) {
        if let Some(rem_cnt) = rem_bag.get_mut(&name)
            && *rem_cnt > 0
        {
            *rem_cnt -= 1;
            continue;
        }
        net_added.push(name);
    }

    (net_removed, net_added)
}

fn record_net_replacements(
    net_removed: Vec<String>,
    net_added: Vec<String>,
    counts: &mut BTreeMap<(String, String), usize>,
) {
    if net_removed.is_empty() || net_added.is_empty() {
        return;
    }

    if net_removed.len() == net_added.len() {
        for (old_name, new_name) in net_removed.into_iter().zip(net_added) {
            if old_name != new_name {
                *counts.entry((old_name, new_name)).or_default() += 1;
            }
        }
    } else {
        let unique_rem: BTreeSet<&str> = net_removed.iter().map(String::as_str).collect();
        let unique_add: BTreeSet<&str> = net_added.iter().map(String::as_str).collect();
        if unique_rem.len() == 1
            && unique_add.len() == 1
            && let (Some(&old_name), Some(&new_name)) =
                (unique_rem.iter().next(), unique_add.iter().next())
            && old_name != new_name
        {
            let paired = net_removed.len().min(net_added.len());
            *counts
                .entry((old_name.to_owned(), new_name.to_owned()))
                .or_default() += paired;
        }
    }
}

fn extract_line_callees(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.starts_with("--")
        || trimmed.starts_with('#')
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
    {
        return Vec::new();
    }

    let bytes = line.as_bytes();
    let mut out = Vec::new();

    for (idx, &byte) in bytes.iter().enumerate() {
        if byte != b'(' {
            continue;
        }
        let mut end = idx;
        while end > 0 && bytes.get(end - 1).is_some_and(u8::is_ascii_whitespace) {
            end -= 1;
        }
        if end > 0 && bytes.get(end - 1) == Some(&b'!') {
            end -= 1;
        }
        let mut start = end;
        while start > 0 && bytes.get(start - 1).is_some_and(|&b| is_ident_byte(b)) {
            start -= 1;
        }
        if start == end {
            continue;
        }
        let Some(ident) = line.get(start..end) else {
            continue;
        };
        if ident.len() < 2
            || ident.bytes().next().is_some_and(|b| b.is_ascii_digit())
            || is_non_call_keyword(ident)
        {
            continue;
        }
        let prefix = line.get(..start).unwrap_or("").trim_end();
        if is_decl_prefix(prefix) {
            continue;
        }
        out.push(ident.to_owned());
    }

    out
}

fn is_decl_prefix(prefix: &str) -> bool {
    let last_word = prefix
        .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()
        .unwrap_or("");
    matches!(last_word, "fn" | "function" | "def" | "func")
}

fn is_non_call_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "if" | "for"
            | "while"
            | "match"
            | "switch"
            | "catch"
            | "return"
            | "sizeof"
            | "typeof"
            | "where"
            | "Some"
            | "Ok"
            | "Err"
            | "pub"
    )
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

fn read_recent_patch_history(
    repo_root: &Path,
    window_commits: usize,
    start_ref: Option<&str>,
) -> Option<String> {
    if window_commits == 0 {
        return None;
    }
    let mut cmd = Command::new("git");
    cmd.current_dir(repo_root).args([
        "log",
        "--no-merges",
        "-p",
        "--unified=0",
        "-n",
        &window_commits.to_string(),
    ]);
    if let Some(git_ref) = start_ref
        && !git_ref.is_empty()
        && !git_ref.starts_with('-')
    {
        cmd.arg(git_ref);
    }
    let out = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn contains_whole_ident(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let mut offset = 0usize;
    while let Some(rel) = haystack.get(offset..).and_then(|s| s.find(needle)) {
        let start = offset + rel;
        let end = start + needle.len();
        let left_ok = start == 0 || bytes.get(start - 1).is_none_or(|&b| !is_ident_byte(b));
        let right_ok = end == bytes.len() || bytes.get(end).is_none_or(|&b| !is_ident_byte(b));
        if left_ok && right_ok {
            return true;
        }
        offset = end;
    }
    false
}

const fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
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
