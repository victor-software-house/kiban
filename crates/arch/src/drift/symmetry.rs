//! Cross-path symmetry rules: `AxisCoverage`, `n - 1` sibling drift, paired
//! writes, `prefix:*` cache invalidation, impl symmetry, and error cleanup.

mod peers;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_v2;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation, Span},
    plan::Severity,
};
use kiban_index::FileIndexEntry;
use kiban_syntax::{Node, Parser, lang::Language, path::is_test_path};

pub use self::peers::{
    RULE_ERROR_CLEANUP, RULE_IMPL_SYMMETRY, check_error_cleanup, check_impl_symmetry,
};
use super::{
    config::DriftConfig,
    footprints::{FunctionFootprint, ResourceCluster},
};

/// Rule ID for `(k - 1) / k` axis coverage omissions.
pub const RULE_AXIS_COVERAGE: &str = "arch/drift/axis-coverage";
/// Rule ID for `n - 1` sibling struct/option field omissions.
pub const RULE_SIBLING_DRIFT: &str = "arch/drift/sibling-omission";
/// Rule ID for paired table writes omitting a partner write.
pub const RULE_PAIRED_WRITES: &str = "arch/drift/paired-writes";
/// Rule ID for table writes omitting a paired `prefix:*` cache purge.
pub const RULE_CACHE_SYMMETRY: &str = "arch/drift/cache-symmetry";

pub(super) fn symmetry_diagnostic(
    rule_id: &str,
    path: &str,
    span: Span,
    severity: Severity,
    message: String,
    note: String,
    related: RelatedLocation,
) -> Diagnostic {
    Diagnostic::builder()
        .rule_id(rule_id)
        .path(path)
        .span(span)
        .severity(severity)
        .message(message)
        .note(note)
        .related(vec![related])
        .build()
}

pub(super) fn related_location(path: &str, span: Span, message: String) -> RelatedLocation {
    RelatedLocation {
        path: path.to_owned(),
        span,
        message,
    }
}

/// Checks `(k - 1) / k` guard-axis omissions across peer handlers sharing a
/// resource cluster.
#[must_use]
pub fn check_axis_coverage(
    clusters: &[ResourceCluster],
    footprints: &[FunctionFootprint],
    config: &DriftConfig,
) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    for cluster in clusters {
        let k = cluster.member_indices.len();
        if k < config.axis_min_peers {
            continue;
        }
        let mut axis_present: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for &idx in &cluster.member_indices {
            if let Some(fp) = footprints.get(idx) {
                for axis in &fp.axes {
                    axis_present.entry(axis.as_str()).or_default().push(idx);
                }
            }
        }
        for (axis, present) in axis_present {
            if present.len() + 1 != k {
                continue;
            }
            let present_set: BTreeSet<usize> = present.iter().copied().collect();
            let Some(&peer_idx) = present.first() else {
                continue;
            };
            let Some(peer) = footprints.get(peer_idx) else {
                continue;
            };
            for &idx in &cluster.member_indices {
                if present_set.contains(&idx) {
                    continue;
                }
                let Some(missing_fp) = footprints.get(idx) else {
                    continue;
                };
                diags.push(symmetry_diagnostic(
                    RULE_AXIS_COVERAGE,
                    &missing_fp.path,
                    missing_fp.span,
                    config.severity,
                    format!(
                        "`{}` touches `{}` but skips `{axis}` guard used by {}/{k} peers",
                        missing_fp.symbol,
                        cluster.tag,
                        present.len()
                    ),
                    format!(
                        "axis coverage ratio {}/{k}; peer `{}` in {}:{}",
                        present.len(),
                        peer.symbol,
                        peer.path,
                        peer.span.line
                    ),
                    related_location(
                        &peer.path,
                        peer.span,
                        format!("peer handler applying `{axis}`"),
                    ),
                ));
            }
        }
    }
    diags
}

/// Flags `n - 1` field omissions across sibling struct literals of the same
/// type from in-memory `(path, language, source)` tuples.
#[must_use]
pub fn check_sibling_drift_sources(
    sources: &[(&str, Language, &str)],
    config: &DriftConfig,
) -> Vec<Diagnostic> {
    let mut parser = Parser::new();
    let mut by_type: BTreeMap<String, Vec<StructInitSite>> = BTreeMap::new();

    for &(path, lang, source) in sources {
        if !config.include_tests && is_test_path(path) {
            continue;
        }
        let Some(grammar) = lang.try_grammar() else {
            continue;
        };
        if parser.set_language(&grammar).is_err() {
            continue;
        }
        let Some(tree) = parser.parse(source, None) else {
            continue;
        };
        collect_struct_inits(tree.root_node(), path, source.as_bytes(), &mut by_type);
    }

    evaluate_sibling_sites(by_type, config)
}

/// Flags `n - 1` field omissions across sibling struct literals of the same
/// type.
#[must_use]
pub fn check_sibling_drift(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    config: &DriftConfig,
) -> Vec<Diagnostic> {
    let mut parser = Parser::new();
    let mut by_type: BTreeMap<String, Vec<StructInitSite>> = BTreeMap::new();

    for entry in entries {
        if !config.include_tests && is_test_path(&entry.path) {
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
        collect_struct_inits(
            tree.root_node(),
            &entry.path,
            source.as_bytes(),
            &mut by_type,
        );
    }

    evaluate_sibling_sites(by_type, config)
}

fn evaluate_sibling_sites(
    by_type: BTreeMap<String, Vec<StructInitSite>>,
    config: &DriftConfig,
) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    for (type_name, sites) in by_type {
        let n = sites.len();
        if n < config.sibling_min_peers {
            continue;
        }
        let mut field_sites: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (idx, site) in sites.iter().enumerate() {
            for field in &site.fields {
                field_sites.entry(field.as_str()).or_default().push(idx);
            }
        }
        for (field, present) in field_sites {
            if present.len() + 1 != n {
                continue;
            }
            let present_set: BTreeSet<usize> = present.iter().copied().collect();
            let Some(&peer_idx) = present.first() else {
                continue;
            };
            let Some(peer) = sites.get(peer_idx) else {
                continue;
            };
            for (idx, site) in sites.iter().enumerate() {
                if present_set.contains(&idx) {
                    continue;
                }
                diags.push(symmetry_diagnostic(
                    RULE_SIBLING_DRIFT,
                    &site.path,
                    site.span,
                    config.severity,
                    format!(
                        "`{type_name}` literal omits `{field}` set by {}/{n} sibling literals",
                        present.len()
                    ),
                    format!("sibling literal in {}:{}", peer.path, peer.span.line),
                    related_location(&peer.path, peer.span, format!("sibling setting `{field}`")),
                ));
            }
        }
    }
    diags
}

/// Flags mutation handlers that write one table in a strongly paired write set
/// while omitting its partner table.
#[must_use]
pub fn check_paired_writes(
    footprints: &[FunctionFootprint],
    config: &DriftConfig,
) -> Vec<Diagnostic> {
    let mut table_writers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (idx, fp) in footprints.iter().enumerate() {
        for table in &fp.written_tables {
            table_writers.entry(table.as_str()).or_default().push(idx);
        }
    }

    let mut diags = Vec::new();
    let tables: Vec<&str> = table_writers.keys().copied().collect();
    for &t_a in &tables {
        let Some(writers_a) = table_writers.get(t_a) else {
            continue;
        };
        if writers_a.len() < config.axis_min_peers {
            continue;
        }
        for &t_b in &tables {
            if t_a == t_b {
                continue;
            }
            let both: Vec<usize> = writers_a
                .iter()
                .copied()
                .filter(|&idx| {
                    footprints
                        .get(idx)
                        .is_some_and(|fp| fp.written_tables.contains(t_b))
                })
                .collect();
            if both.len() + 1 != writers_a.len() {
                continue;
            }
            let both_set: BTreeSet<usize> = both.iter().copied().collect();
            let Some(&peer_idx) = both.first() else {
                continue;
            };
            let Some(peer) = footprints.get(peer_idx) else {
                continue;
            };
            for &idx in writers_a {
                if both_set.contains(&idx) {
                    continue;
                }
                let Some(fp) = footprints.get(idx) else {
                    continue;
                };
                diags.push(symmetry_diagnostic(
                    RULE_PAIRED_WRITES,
                    &fp.path,
                    fp.span,
                    config.severity,
                    format!(
                        "`{}` writes `{t_a}` without paired write to `{t_b}` ({}/{} peer writers)",
                        fp.symbol,
                        both.len(),
                        writers_a.len()
                    ),
                    format!(
                        "peer writer `{}` in {}:{}",
                        peer.symbol, peer.path, peer.span.line
                    ),
                    related_location(
                        &peer.path,
                        peer.span,
                        format!("peer updating both `{t_a}` and `{t_b}`"),
                    ),
                ));
            }
        }
    }
    diags
}

/// Flags table writers that skip segment-bounded `prefix:*` cache invalidation
/// performed by peer writers on the same table.
#[must_use]
pub fn check_cache_symmetry(
    footprints: &[FunctionFootprint],
    config: &DriftConfig,
) -> Vec<Diagnostic> {
    let mut table_writers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (idx, fp) in footprints.iter().enumerate() {
        for table in &fp.written_tables {
            table_writers.entry(table.as_str()).or_default().push(idx);
        }
    }

    let mut diags = Vec::new();
    for (table, writers) in table_writers {
        if writers.len() < 2 {
            continue;
        }
        let mut prefix_peers: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for &idx in &writers {
            if let Some(fp) = footprints.get(idx) {
                let prefixes: BTreeSet<String> = fp
                    .purged_caches
                    .iter()
                    .map(|tag| cache_segment_prefix(tag))
                    .collect();
                for prefix in prefixes {
                    prefix_peers.entry(prefix).or_default().push(idx);
                }
            }
        }

        for (prefix, purgers) in prefix_peers {
            if purgers.len() == writers.len() || purgers.is_empty() {
                continue;
            }
            // Require at least half (and when >=3 writers, n-1) of peers to
            // purge.
            let strong_norm = if writers.len() >= 3 {
                purgers.len() + 1 >= writers.len()
            } else {
                !purgers.is_empty()
            };
            if !strong_norm {
                continue;
            }
            let purger_set: BTreeSet<usize> = purgers.iter().copied().collect();
            let Some(&peer_idx) = purgers.first() else {
                continue;
            };
            let Some(peer) = footprints.get(peer_idx) else {
                continue;
            };
            for &idx in &writers {
                if purger_set.contains(&idx) {
                    continue;
                }
                let Some(fp) = footprints.get(idx) else {
                    continue;
                };
                diags.push(symmetry_diagnostic(
                    RULE_CACHE_SYMMETRY,
                    &fp.path,
                    fp.span,
                    config.severity,
                    format!(
                        "`{}` writes `{table}` without purging `{prefix}*` like {}/{} peer writers",
                        fp.symbol,
                        purgers.len(),
                        writers.len()
                    ),
                    format!(
                        "peer writer `{}` purges `{prefix}*` in {}:{}",
                        peer.symbol, peer.path, peer.span.line
                    ),
                    related_location(
                        &peer.path,
                        peer.span,
                        format!("peer writer purging `{prefix}*`"),
                    ),
                ));
            }
        }
    }
    diags
}

/// Normalizes `cache:user:123` or `cache:user:*` to segment-bounded
/// `cache:user:`.
#[must_use]
pub fn cache_segment_prefix(cache_tag: &str) -> String {
    let trimmed = cache_tag.trim_end_matches('*');
    if let Some((head, _)) = trimmed.rsplit_once(':')
        && head.contains(':')
    {
        return format!("{head}:");
    }
    if trimmed.ends_with(':') { trimmed.to_owned() } else { format!("{trimmed}:") }
}

struct StructInitSite {
    path: String,
    span: Span,
    fields: BTreeSet<String>,
}

fn collect_struct_inits(
    root: Node<'_>,
    path: &str,
    bytes: &[u8],
    out: &mut BTreeMap<String, Vec<StructInitSite>>,
) {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if matches!(node.kind(), "struct_expression" | "composite_literal")
            && let Some(type_node) = node
                .child_by_field_name("name")
                .or_else(|| node.child_by_field_name("type"))
            && let Some(type_name) = slice_text(type_node, bytes).map(|s| s.trim().to_owned())
            && let Some(fields) = collect_init_fields(node, bytes)
            && !fields.is_empty()
        {
            let s = node.start_position();
            let e = node.end_position();
            out.entry(type_name).or_default().push(StructInitSite {
                path: path.to_owned(),
                span: Span {
                    line: s.row + 1,
                    column: s.column + 1,
                    end_line: e.row + 1,
                    end_column: e.column + 1,
                    byte_start: node.start_byte(),
                    byte_end: node.end_byte(),
                },
                fields,
            });
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

/// Extracts direct field names set by `struct_node`.
///
/// Returns `None` when a Rust `struct_expression` carries a
/// `base_field_initializer` (`..base` / `..Default::default()`), because
/// omitted fields are inherited from the base value rather than dropped.
fn collect_init_fields(struct_node: Node<'_>, bytes: &[u8]) -> Option<BTreeSet<String>> {
    let body = struct_node.child_by_field_name("body").or_else(|| {
        let mut c = struct_node.walk();
        struct_node
            .named_children(&mut c)
            .find(|n| matches!(n.kind(), "field_initializer_list" | "literal_value"))
    })?;
    let mut fields = BTreeSet::new();
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        match child.kind() {
            "base_field_initializer" => return None,
            "field_initializer" | "keyed_element" => {
                if let Some(field_node) = child
                    .child_by_field_name("field")
                    .or_else(|| child.named_child(0))
                    && let Some(name) = slice_text(field_node, bytes)
                {
                    let clean = name.trim();
                    if !clean.is_empty() {
                        fields.insert(clean.to_owned());
                    }
                }
            }
            "shorthand_field_initializer" => {
                if let Some(name) = slice_text(child, bytes) {
                    let clean = name.trim();
                    if !clean.is_empty() {
                        fields.insert(clean.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    Some(fields)
}

fn slice_text<'a>(node: Node<'_>, bytes: &'a [u8]) -> Option<&'a str> {
    bytes
        .get(node.start_byte()..node.end_byte())
        .and_then(|s| str::from_utf8(s).ok())
}
