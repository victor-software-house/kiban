//! Plane C resource tags (`table:*`, `cache:*`, `http:*`, `queue:*`, `fs:*`,
//! `effect:*`) and rarity-weighted peer clusters.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use kiban_core::diagnostic::Span;
use kiban_index::FileIndexEntry;
use kiban_syntax::{Node, Parser, path::is_test_path};
use serde::{Deserialize, Serialize};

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
    let mut footprints = Vec::new();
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
        collect_fn_footprints(
            tree.root_node(),
            &entry.path,
            source.as_bytes(),
            config,
            &mut footprints,
        );
    }
    footprints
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
            let mut fp = FunctionFootprint {
                path: path.to_owned(),
                symbol,
                line: node.start_position().row + 1,
                span: span_of(node),
                resources: BTreeSet::new(),
                axes: BTreeSet::new(),
                written_tables: BTreeSet::new(),
                purged_caches: BTreeSet::new(),
            };
            scan_fn_calls(node, bytes, config, &mut fp);
            if !fp.resources.is_empty() || !fp.axes.is_empty() {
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
            let callee_lower = callee.to_ascii_lowercase();
            let arg_lit = first_string_arg(node, bytes);
            classify_axes(&callee_lower, fp);
            classify_builtin_resources(&callee_lower, arg_lit.as_deref(), call_text, fp);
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

fn classify_axes(callee: &str, fp: &mut FunctionFootprint) {
    if callee.contains("auth") || callee.contains("perm") || callee.contains("verify_token") {
        fp.axes.insert("auth".to_owned());
    }
    if callee.contains("log") || callee.contains("trace") || callee.contains("audit") {
        fp.axes.insert("logging".to_owned());
    }
    if callee.contains("metric") || callee.contains("counter") || callee.contains("observe") {
        fp.axes.insert("metrics".to_owned());
    }
    if callee.contains("validate") || callee.contains("sanitize") || callee.contains("check_input")
    {
        fp.axes.insert("validation".to_owned());
    }
    if callee.contains("retry") || callee.contains("backoff") {
        fp.axes.insert("retry".to_owned());
    }
    if callee.contains("timeout") || callee.contains("deadline") {
        fp.axes.insert("timeout".to_owned());
    }
}

fn classify_builtin_resources(
    callee: &str,
    arg_lit: Option<&str>,
    call_text: &str,
    fp: &mut FunctionFootprint,
) {
    let key = arg_lit.map(normalize_key).filter(|s| !s.is_empty());

    // Database table reads/writes (`table:*`).
    let is_db_call = matches!(
        callee,
        "query" | "execute" | "insert" | "update" | "delete" | "save" | "upsert" | "table" | "from"
    ) || callee.contains("sql")
        || callee.contains("db_");
    if is_db_call && let Some(table_name) = extract_sql_table(call_text).or_else(|| key.clone()) {
        let tag = format!("table:{table_name}");
        fp.resources.insert(tag.clone());
        let lower_call = call_text.to_ascii_lowercase();
        if matches!(callee, "insert" | "update" | "delete" | "save" | "upsert")
            || lower_call.contains("insert into ")
            || lower_call.contains("update ")
            || lower_call.contains("delete from ")
        {
            fp.written_tables.insert(tag);
        }
    }

    // Cache reads/writes/purges (`cache:*`).
    if callee.contains("cache")
        || callee.contains("redis")
        || matches!(callee, "invalidate" | "purge" | "evict")
    {
        let cache_key = key.clone().unwrap_or_else(|| "default".to_owned());
        let tag = format!("cache:{cache_key}");
        fp.resources.insert(tag.clone());
        if callee.contains("invalidate")
            || callee.contains("purge")
            || callee.contains("evict")
            || callee.contains("del")
        {
            fp.purged_caches.insert(tag);
        }
    }

    // HTTP endpoints (`http:*`).
    if (callee.contains("http") || callee.contains("fetch") || callee.contains("request"))
        && let Some(k) = &key
    {
        fp.resources.insert(format!("http:{k}"));
    }

    // Queues / topics (`queue:*`).
    if (callee.contains("queue") || callee.contains("publish") || callee.contains("enqueue"))
        && let Some(k) = &key
    {
        fp.resources.insert(format!("queue:{k}"));
    }

    // Filesystem (`fs:*`).
    if (callee.contains("read_file") || callee.contains("write_file") || callee.contains("fs_"))
        && let Some(k) = &key
    {
        fp.resources.insert(format!("fs:{k}"));
    }
}

fn classify_custom_resources(
    callee: &str,
    arg_lit: Option<&str>,
    config: &DriftConfig,
    fp: &mut FunctionFootprint,
) {
    for rule in &config.custom_resources {
        let matched = rule
            .call_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(callee));
        if !matched {
            continue;
        }
        let suffix = arg_lit
            .map(normalize_key)
            .filter(|s| !s.is_empty())
            .or_else(|| rule.default_name.clone())
            .unwrap_or_else(|| callee.to_owned());
        let prefix = if rule.tag_prefix.ends_with(':') {
            rule.tag_prefix.clone()
        } else {
            format!("{}:", rule.tag_prefix)
        };
        fp.resources.insert(format!("{prefix}{suffix}"));
    }
}

fn extract_sql_table(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for kw in ["insert into ", "update ", "delete from ", "from "] {
        if let Some(pos) = lower.find(kw) {
            let rest = lower.get(pos + kw.len()..)?;
            let name: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn first_string_arg(call_node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let mut cursor = call_node.walk();
    loop {
        let node = cursor.node();
        if matches!(
            node.kind(),
            "string_literal" | "string" | "interpreted_string_literal" | "string_content"
        ) && let Some(raw) = slice_text(node, bytes)
        {
            let clean = raw.trim().trim_matches(['"', '\'', '`']);
            if !clean.is_empty() {
                return Some(clean.to_owned());
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return None;
            }
        }
    }
}

fn call_head_name(call_node: Node<'_>, bytes: &[u8]) -> Option<String> {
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

fn normalize_key(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '*' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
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

fn slice_text<'a>(node: Node<'_>, bytes: &'a [u8]) -> Option<&'a str> {
    bytes
        .get(node.start_byte()..node.end_byte())
        .and_then(|s| str::from_utf8(s).ok())
}

fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}
