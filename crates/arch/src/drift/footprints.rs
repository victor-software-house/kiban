//! Plane C resource tags (`table:*`, `cache:*`, `http:*`, `queue:*`, `fs:*`,
//! `effect:*`) and rarity-weighted peer clusters.

mod classify;
mod propagate;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use kiban_core::diagnostic::Span;
use kiban_index::FileIndexEntry;
use kiban_syntax::{
    Node, Parser,
    lang::{Language, LanguageId},
    path::is_test_path,
    rust_string::RustString,
};
use serde::{Deserialize, Serialize};

pub(crate) use self::propagate::{CallGuardNode, GuardNode, propagate_guard_tags};
use self::{
    classify::{classify_axes, classify_builtin_resources, classify_custom_resources},
    propagate::{extract_enclosing_trait, scan_error_paths},
};
use super::config::DriftConfig;

/// Resource side effects and guard axes observed inside one function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionFootprint {
    /// Repository-relative file path.
    pub path: String,
    /// Enclosing function or method name.
    pub symbol: String,
    /// 1-indexed start line.
    pub line: usize,
    /// Exact function span.
    pub span: Span,
    /// Resource tags touched (`table:orders`, `cache:user:*`, `queue:jobs`).
    pub resources: BTreeSet<String>,
    /// Guard axes present (`auth`, `logging`, `metrics`, `validation`, `retry`,
    /// `timeout`).
    pub axes: BTreeSet<String>,
    /// Table tags mutated by this function.
    pub written_tables: BTreeSet<String>,
    /// Cache tags invalidated by this function.
    pub purged_caches: BTreeSet<String>,
    /// Enclosing trait or interface name when this method implements one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impl_trait: Option<String>,
    /// Direct function/method calls observed inside this function body.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub direct_callees: BTreeSet<String>,
    /// True when the function handles or propagates an error path.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_error_path: bool,
    /// Cleanup actions observed inside error branches (`cleanup:rollback`,
    /// etc.).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub error_cleanup_actions: BTreeSet<String>,
}

/// Rarity-ranked peer group sharing a resource tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceCluster {
    /// Shared resource tag (for example `table:orders`).
    pub tag: String,
    /// Member indices into the footprints slice.
    pub member_indices: Vec<usize>,
    /// Rarity-weighted relevance score.
    pub score: f64,
}

/// Extracts function-level resource footprints across `entries` using syntax
/// trees so stray comments and unused string literals are skipped.
#[must_use]
pub fn extract_resource_footprints(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    config: &DriftConfig,
) -> Vec<FunctionFootprint> {
    let mut parser = Parser::new();
    let mut all_footprints = Vec::new();
    for entry in entries {
        if !config.include_tests && is_test_path(&entry.path) {
            continue;
        }
        let Ok(source) = fs::read_to_string(repo_root.join(&entry.path)) else {
            continue;
        };
        collect_source_footprints(
            &mut parser,
            &entry.path,
            &entry.lang,
            &source,
            config,
            &mut all_footprints,
        );
    }
    finalize_footprints(all_footprints, config)
}

/// Extracts and propagates function footprints from in-memory `(path, lang,
/// source)` tuples.
#[must_use]
pub fn extract_resource_footprints_from_sources(
    sources: &[(&str, Language, &str)],
    config: &DriftConfig,
) -> Vec<FunctionFootprint> {
    let mut parser = Parser::new();
    let mut all_footprints = Vec::new();
    for &(path, lang, source) in sources {
        if !config.include_tests && is_test_path(path) {
            continue;
        }
        collect_source_footprints(
            &mut parser,
            path,
            &LanguageId::Builtin(lang),
            source,
            config,
            &mut all_footprints,
        );
    }
    finalize_footprints(all_footprints, config)
}

impl GuardNode for FunctionFootprint {
    fn path(&self) -> &str {
        &self.path
    }

    fn symbol(&self) -> &str {
        &self.symbol
    }

    fn tags(&self) -> &BTreeSet<String> {
        &self.axes
    }

    fn tags_mut(&mut self) -> &mut BTreeSet<String> {
        &mut self.axes
    }

    fn callees(&self) -> &BTreeSet<String> {
        &self.direct_callees
    }
}

fn finalize_footprints(
    mut footprints: Vec<FunctionFootprint>,
    config: &DriftConfig,
) -> Vec<FunctionFootprint> {
    if config.transitive_guard_hops > 0 && !footprints.is_empty() {
        propagate_guard_tags(&mut footprints, config.transitive_guard_hops);
    }
    footprints.retain(|fp| {
        !fp.resources.is_empty()
            || !fp.axes.is_empty()
            || fp.impl_trait.is_some()
            || !fp.error_cleanup_actions.is_empty()
    });
    footprints
}

fn collect_source_footprints(
    parser: &mut Parser,
    path: &str,
    lang: &LanguageId,
    source: &str,
    config: &DriftConfig,
    out: &mut Vec<FunctionFootprint>,
) {
    let Some(tree) = lang
        .try_grammar()
        .filter(|grammar| parser.set_language(grammar).is_ok())
        .and_then(|_| parser.parse(source, None))
    else {
        return;
    };
    collect_fn_footprints(tree.root_node(), path, source.as_bytes(), config, out);
}

/// Groups functions by shared resource tag and scores each cluster using
/// `(rarity ^ 2) * cluster_size * breadth * file_factor * (1 + name_sim *
/// boost)`.
#[must_use]
pub fn cluster_resource_footprints(
    footprints: &[FunctionFootprint],
    config: &DriftConfig,
) -> Vec<ResourceCluster> {
    let mut by_tag: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, fp) in footprints.iter().enumerate() {
        for tag in &fp.resources {
            by_tag.entry(tag.clone()).or_default().push(idx);
        }
    }

    let total_fns = usize_to_f64(footprints.len().max(1));
    let mut clusters = Vec::new();
    for (tag, members) in by_tag {
        if members.len() < 2 {
            continue;
        }
        let cluster_size = usize_to_f64(members.len());
        let rarity = (total_fns / cluster_size).ln().max(0.1);
        let distinct_files: BTreeSet<&str> = members
            .iter()
            .filter_map(|&idx| footprints.get(idx).map(|fp| fp.path.as_str()))
            .collect();
        let file_factor = if distinct_files.len() > 1 { 1.25 } else { 1.0 };
        let avg_breadth = members
            .iter()
            .filter_map(|&idx| {
                footprints
                    .get(idx)
                    .map(|fp| usize_to_f64(fp.resources.len()))
            })
            .sum::<f64>()
            / cluster_size;
        let name_sim = avg_name_similarity(&members, footprints);
        let score = rarity
            * rarity
            * cluster_size
            * avg_breadth.max(1.0)
            * file_factor
            * name_sim.mul_add(config.name_similarity_boost, 1.0);

        clusters.push(ResourceCluster {
            tag,
            member_indices: members,
            score: (score * 100.0).round() / 100.0,
        });
    }
    clusters.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.tag.cmp(&b.tag)));
    clusters
}

fn collect_fn_footprints(
    root: Node<'_>,
    path: &str,
    bytes: &[u8],
    config: &DriftConfig,
    out: &mut Vec<FunctionFootprint>,
) {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if is_function_node(node.kind())
            && let Some(symbol) = function_name(node, bytes)
        {
            let impl_trait = extract_enclosing_trait(node, bytes);
            let (has_error_path, error_cleanup_actions) = scan_error_paths(node, bytes);
            let mut fp = FunctionFootprint {
                path: path.to_owned(),
                symbol,
                line: node.start_position().row + 1,
                span: span_of(node),
                resources: BTreeSet::new(),
                axes: BTreeSet::new(),
                written_tables: BTreeSet::new(),
                purged_caches: BTreeSet::new(),
                impl_trait,
                direct_callees: BTreeSet::new(),
                has_error_path,
                error_cleanup_actions,
            };
            scan_fn_calls(node, bytes, config, &mut fp);
            if !fp.resources.is_empty()
                || !fp.axes.is_empty()
                || !fp.direct_callees.is_empty()
                || fp.impl_trait.is_some()
                || !fp.error_cleanup_actions.is_empty()
            {
                out.push(fp);
            }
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

fn scan_fn_calls(
    fn_node: Node<'_>,
    bytes: &[u8],
    config: &DriftConfig,
    fp: &mut FunctionFootprint,
) {
    // Two-stage AST check: inspect only actual call expressions inside this
    // function.
    let mut cursor = fn_node.walk();
    loop {
        let node = cursor.node();
        if matches!(node.kind(), "call_expression" | "function_call")
            && let Some(call_text) = slice_text(node, bytes)
        {
            let callee = call_head_name(node, bytes).unwrap_or_default();
            if !callee.is_empty() {
                fp.direct_callees.insert(callee.clone());
            }
            let callee_lower = callee.to_ascii_lowercase();
            let receiver = call_receiver_name(node, bytes);
            let arg_lit = first_string_arg(node, bytes);
            classify_axes(&callee_lower, fp);
            classify_builtin_resources(
                &callee_lower,
                receiver.as_deref(),
                arg_lit.as_deref(),
                call_text,
                fp,
            );
            classify_custom_resources(&callee_lower, arg_lit.as_deref(), config, fp);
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

fn is_rust_byte_string(raw: &str) -> bool {
    raw.starts_with(r#"b""#) || raw.starts_with(r#"br""#) || raw.starts_with("br#")
}

fn unquote_arg_string(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let raw = slice_text(node, bytes)?.trim();
    (!is_rust_byte_string(raw))
        .then(|| {
            RustString::from_node(node, bytes).map_or_else(
                || {
                    let clean = raw.trim_matches(['"', '\'', '`']);
                    (!clean.is_empty()).then(|| clean.to_owned())
                },
                |parsed| (parsed.prefix != "b" && !parsed.body.is_empty()).then_some(parsed.body),
            )
        })
        .flatten()
}

fn first_string_arg(call_node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let root = call_node
        .child_by_field_name("arguments")
        .unwrap_or(call_node);
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let is_string_node = matches!(
            node.kind(),
            "string_literal" | "raw_string_literal" | "string" | "interpreted_string_literal"
        );
        if is_string_node {
            if let Some(text) = unquote_arg_string(node, bytes) {
                return Some(text);
            }
        } else if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return None;
            }
        }
    }
}

fn call_receiver_name(call_node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let target = call_node
        .child_by_field_name("function")
        .or_else(|| call_node.named_child(0))?;
    let recv_node = match target.kind() {
        "field_expression" => target.child_by_field_name("value")?,
        "member_expression" => target.child_by_field_name("object")?,
        "selector_expression" => target.child_by_field_name("operand")?,
        "scoped_identifier" => target.child_by_field_name("path")?,
        _ => return None,
    };
    let leaf = match recv_node.kind() {
        "field_expression" | "selector_expression" => {
            recv_node.child_by_field_name("field").unwrap_or(recv_node)
        }
        "member_expression" => recv_node
            .child_by_field_name("property")
            .unwrap_or(recv_node),
        "scoped_identifier" => recv_node.child_by_field_name("name").unwrap_or(recv_node),
        _ => recv_node,
    };
    let raw = slice_text(leaf, bytes)?.trim();
    let ident: String = raw
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!ident.is_empty()).then_some(ident)
}

pub(super) fn call_head_name(call_node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let target = call_node
        .child_by_field_name("function")
        .or_else(|| call_node.named_child(0))?;
    let raw = slice_text(target, bytes)?.trim();
    let tail = raw.rsplit(['.', ':']).next().unwrap_or(raw);
    let clean: String = tail
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!clean.is_empty()).then_some(clean)
}

fn is_function_node(kind: &str) -> bool {
    matches!(
        kind,
        "function_item"
            | "function_declaration"
            | "method_definition"
            | "method_declaration"
            | "function_definition"
    )
}

fn function_name(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let name_node = node.child_by_field_name("name")?;
    slice_text(name_node, bytes).map(|s| s.trim().to_owned())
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

fn avg_name_similarity(members: &[usize], footprints: &[FunctionFootprint]) -> f64 {
    if members.len() < 2 {
        return 0.0;
    }
    let tokens: Vec<BTreeSet<String>> = members
        .iter()
        .filter_map(|&idx| footprints.get(idx))
        .map(|fp| {
            fp.symbol
                .split('_')
                .filter(|p| !p.is_empty())
                .map(str::to_ascii_lowercase)
                .collect()
        })
        .collect();
    let mut sum = 0.0f64;
    let mut pairs = 0usize;
    for i in 0..tokens.len() {
        for j in (i + 1)..tokens.len() {
            if let (Some(a), Some(b)) = (tokens.get(i), tokens.get(j)) {
                let u = a.union(b).count();
                if u > 0 {
                    sum += usize_to_f64(a.intersection(b).count()) / usize_to_f64(u);
                }
                pairs += 1;
            }
        }
    }
    if pairs == 0 { 0.0 } else { sum / usize_to_f64(pairs) }
}

pub(super) fn slice_text<'a>(node: Node<'_>, bytes: &'a [u8]) -> Option<&'a str> {
    bytes
        .get(node.start_byte()..node.end_byte())
        .and_then(|s| str::from_utf8(s).ok())
}

fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}
