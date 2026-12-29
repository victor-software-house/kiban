//! Compact 16-byte rule dispatch, bitset skips, bucket reuse, timings, and
//! sanity breakers.

#[cfg(test)]
mod tests;

use std::{cell::RefCell, collections::BTreeMap, process::abort, time::Instant};

use globset::GlobSet;
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    fs_path::parent_dir,
    plan::{SanityConfig, Severity},
};
use kiban_index::NodeKindsBitset;
use kiban_syntax::{Node, Tree, node_span};

/// Rule ID emitted when a syntax-error circuit breaker halts runaway hits.
pub const SANITY_BREAKER_RULE: &str = "kiban/sanity-breaker";

const KIND_BUCKETS: usize = 512;

/// Compact 16-byte rule wrapper kept small for fast cache hits.
#[derive(Debug)]
pub(crate) enum RuleEnum {
    /// Boxed rule that matches one Tree-sitter node kind without text filters.
    Declarative(Box<DeclarativeRulePayload>),
    /// Boxed rule with text pattern or allow-list filtering.
    Filtered(Box<DeclarativeRulePayload>),
}

impl RuleEnum {
    pub(crate) fn from_payload(payload: DeclarativeRulePayload) -> Self {
        if payload.pattern.is_none() && payload.allow.is_empty() {
            Self::Declarative(Box::new(payload))
        } else {
            Self::Filtered(Box::new(payload))
        }
    }

    pub(crate) fn as_declarative(&self) -> &DeclarativeRulePayload {
        match self {
            Self::Declarative(payload) | Self::Filtered(payload) => payload,
        }
    }
}

const _: () = assert!(
    size_of::<RuleEnum>() == 16,
    "RuleEnum must remain 16 bytes for cache-dense rule dispatch"
);

/// Shared diagnostic metadata emitted when a declarative rule matches.
#[derive(Debug)]
pub(crate) struct DiagnosticTemplate {
    rule_id: String,
    severity: Severity,
    message: String,
}

impl DiagnosticTemplate {
    pub(crate) const fn new(rule_id: String, severity: Severity, message: String) -> Self {
        Self {
            rule_id,
            severity,
            message,
        }
    }

    fn build(&self, path: &str, node: Node<'_>) -> Diagnostic {
        Diagnostic::builder()
            .rule_id(self.rule_id.clone())
            .path(path)
            .span(node_span(node))
            .severity(self.severity)
            .message(self.message.clone())
            .build()
    }
}

/// Heap-allocated payload for one declarative rule inside [`RuleEnum`].
#[derive(Debug)]
pub(crate) struct DeclarativeRulePayload {
    pub(crate) diagnostic: DiagnosticTemplate,
    pub(crate) files: Option<GlobSet>,
    pub(crate) selector: String,
    pub(crate) selector_kind_id: Option<u16>,
    pub(crate) pattern: Option<String>,
    pub(crate) allow: Vec<String>,
}

impl DeclarativeRulePayload {
    pub(crate) fn id(&self) -> &str {
        &self.diagnostic.rule_id
    }

    pub(crate) fn node_kinds_bitset(&self) -> NodeKindsBitset {
        let mut bits = NodeKindsBitset::default();
        if let Some(kind_id) = self.selector_kind_id {
            bits.insert(kind_id);
        }
        bits
    }

    pub(crate) fn matches_allow(&self, path: &str, text: &str) -> bool {
        self.allow.iter().any(|token| {
            !token.is_empty() && (path.contains(token.as_str()) || text.contains(token.as_str()))
        })
    }

    pub(crate) fn check_node(
        &self,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        out: &mut Vec<Diagnostic>,
    ) {
        if node.kind() != self.selector {
            return;
        }
        let text = node.utf8_text(source).ok();
        let pattern_ok = self
            .pattern
            .as_ref()
            .is_none_or(|needle| text.is_some_and(|raw| raw.contains(needle.as_str())));
        if pattern_ok && (self.allow.is_empty() || !self.matches_allow(path, text.unwrap_or(""))) {
            out.push(self.diagnostic.build(path, node));
        }
    }
}

struct RuleBuckets {
    by_node_id: Box<[Vec<usize>; KIND_BUCKETS]>,
    wildcard: Vec<usize>,
    dirty_slots: Vec<usize>,
}

impl RuleBuckets {
    fn new() -> Self {
        let vecs: Vec<Vec<usize>> = (0..KIND_BUCKETS).map(|_| Vec::new()).collect();
        let boxed: Box<[Vec<usize>]> = vecs.into_boxed_slice();
        let by_node_id: Box<[Vec<usize>; KIND_BUCKETS]> =
            boxed.try_into().unwrap_or_else(|_| abort());
        Self {
            by_node_id,
            wildcard: Vec::new(),
            dirty_slots: Vec::new(),
        }
    }

    fn reset(&mut self) {
        for slot_idx in self.dirty_slots.drain(..) {
            if let Some(slot) = self.by_node_id.get_mut(slot_idx) {
                slot.clear();
            }
        }
        self.wildcard.clear();
    }

    fn push_for_node_id(&mut self, node_id: u16, rule_idx: usize) {
        let idx = usize::from(node_id) % KIND_BUCKETS;
        if let Some(slot) = self.by_node_id.get_mut(idx) {
            if slot.is_empty() {
                self.dirty_slots.push(idx);
            }
            slot.push(rule_idx);
        }
    }
}

thread_local! {
    static RULE_BUCKETS: RefCell<RuleBuckets> = RefCell::new(RuleBuckets::new());
}

/// Runs `rules` over `tree` with file bitset skips and reused rule buckets.
///
/// Set `TIMINGS` to `true` to record rule times in microseconds.
/// When `TIMINGS` is `false`, timing calls compile away.
pub(crate) fn evaluate_rules_bucketed<const TIMINGS: bool>(
    rules: &[RuleEnum],
    path: &str,
    tree: &Tree,
    source: &[u8],
    file_kinds: &NodeKindsBitset,
) -> (Vec<Diagnostic>, BTreeMap<String, u64>) {
    let mut out = Vec::new();
    let mut timings = BTreeMap::new();
    if rules.is_empty() {
        return (out, timings);
    }

    RULE_BUCKETS.with(|cell| {
        let mut buckets = cell.borrow_mut();
        if !populate_rule_buckets(rules, path, file_kinds, &mut buckets) {
            return;
        }
        walk_with_buckets::<TIMINGS>(rules, path, tree, source, &buckets, &mut out, &mut timings);
    });

    #[cfg(debug_assertions)]
    assert_dispatch_parity(rules, path, tree, source, &out);

    (out, timings)
}

fn populate_rule_buckets(
    rules: &[RuleEnum],
    path: &str,
    file_kinds: &NodeKindsBitset,
    buckets: &mut RuleBuckets,
) -> bool {
    buckets.reset();
    let mut active_count = 0usize;
    for (idx, rule) in rules.iter().enumerate() {
        let payload = rule.as_declarative();
        if let Some(globs) = &payload.files
            && !globs.is_match(path)
        {
            continue;
        }
        let rule_bits = payload.node_kinds_bitset();
        if !rule_bits.is_empty() && !file_kinds.is_empty() && !file_kinds.intersects(&rule_bits) {
            continue;
        }
        active_count += 1;
        if let Some(node_id) = payload.selector_kind_id {
            buckets.push_for_node_id(node_id, idx);
        } else {
            buckets.wildcard.push(idx);
        }
    }
    active_count > 0
}

fn walk_with_buckets<const TIMINGS: bool>(
    rules: &[RuleEnum],
    path: &str,
    tree: &Tree,
    source: &[u8],
    buckets: &RuleBuckets,
    out: &mut Vec<Diagnostic>,
    timings: &mut BTreeMap<String, u64>,
) {
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        let bucket_idx = usize::from(node.kind_id()) % KIND_BUCKETS;
        if let Some(indices) = buckets.by_node_id.get(bucket_idx) {
            for &rule_idx in indices {
                if let Some(rule) = rules.get(rule_idx) {
                    run_one::<TIMINGS>(rule.as_declarative(), path, node, source, out, timings);
                }
            }
        }
        for &rule_idx in &buckets.wildcard {
            if let Some(rule) = rules.get(rule_idx) {
                run_one::<TIMINGS>(rule.as_declarative(), path, node, source, out, timings);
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

fn run_one<const TIMINGS: bool>(
    payload: &DeclarativeRulePayload,
    path: &str,
    node: Node<'_>,
    source: &[u8],
    out: &mut Vec<Diagnostic>,
    timings: &mut BTreeMap<String, u64>,
) {
    if TIMINGS {
        let start = Instant::now();
        payload.check_node(path, node, source, out);
        let micros = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX);
        *timings.entry(payload.id().to_owned()).or_insert(0) += micros;
    } else {
        payload.check_node(path, node, source, out);
    }
}

#[cfg(debug_assertions)]
fn assert_dispatch_parity(
    rules: &[RuleEnum],
    path: &str,
    tree: &Tree,
    source: &[u8],
    bucketed_out: &[Diagnostic],
) {
    let mut brute = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        for rule in rules {
            let payload = rule.as_declarative();
            if let Some(globs) = &payload.files
                && !globs.is_match(path)
            {
                continue;
            }
            payload.check_node(path, node, source, &mut brute);
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                assert_eq!(
                    bucketed_out,
                    brute.as_slice(),
                    "bucketed rule dispatch drifted from brute-force walk on {path}"
                );
                return;
            }
        }
    }
}

/// Computes the [`NodeKindsBitset`] for a parsed syntax tree in one pass.
#[must_use]
pub(crate) fn collect_tree_node_ids(tree: &Tree) -> NodeKindsBitset {
    let mut bits = NodeKindsBitset::default();
    let mut cursor = tree.walk();
    loop {
        bits.insert(cursor.node().kind_id());
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return bits;
            }
        }
    }
}

/// Caches `dir -> ConfigId` lookups for nested file override tables.
#[derive(Debug, Default)]
pub struct DirOverrideCache {
    rules: Vec<DirOverrideRule>,
    dir_to_config: BTreeMap<String, usize>,
}

/// One compiled directory override entry matching `files` minus
/// `exclude_files`.
#[derive(Debug)]
pub struct DirOverrideRule {
    /// Numeric configuration table ID returned when this rule matches.
    pub config_id: usize,
    /// Globs that activate this override.
    pub files: GlobSet,
    /// Optional globs that exempt paths from this override.
    pub exclude_files: Option<GlobSet>,
}

impl DirOverrideCache {
    /// Builds a cache from compiled directory override rules.
    #[must_use]
    pub const fn new(rules: Vec<DirOverrideRule>) -> Self {
        Self {
            rules,
            dir_to_config: BTreeMap::new(),
        }
    }

    /// Resolves the matching `ConfigId` (`0` for default) for `rel_path`,
    /// caching directory-level lookups on first visit.
    pub fn resolve(&mut self, rel_path: &str) -> usize {
        if self.rules.is_empty() {
            return 0;
        }
        let dir = parent_dir(rel_path);
        let cached = self.dir_to_config.get(dir).copied();
        cached.unwrap_or_else(|| {
            let sample = if dir.is_empty() { rel_path.to_owned() } else { format!("{dir}/_") };
            let mut chosen = 0usize;
            for rule in &self.rules {
                let matched = rule.files.is_match(rel_path) || rule.files.is_match(&sample);
                let excluded = rule
                    .exclude_files
                    .as_ref()
                    .is_some_and(|ex| ex.is_match(rel_path) || ex.is_match(&sample));
                if matched && !excluded {
                    chosen = rule.config_id;
                }
            }
            self.dir_to_config.insert(dir.to_owned(), chosen);
            chosen
        })
    }
}

/// Applies per-rule and per-file sanity circuit breakers on files with syntax
/// errors.
#[must_use]
pub(crate) fn apply_sanity_breakers(
    path: &str,
    tree: &Tree,
    config: SanityConfig,
    diagnostics: Vec<Diagnostic>,
) -> Vec<Diagnostic> {
    if !tree.root_node().has_error() {
        return diagnostics;
    }

    let mut per_rule: BTreeMap<String, usize> = BTreeMap::new();
    let mut tripped_rules: BTreeMap<String, usize> = BTreeMap::new();
    let mut kept = Vec::with_capacity(diagnostics.len());
    let mut total_kept = 0usize;
    let mut total_dropped = 0usize;

    for diag in diagnostics {
        if total_kept >= config.max_total_per_file {
            total_dropped += 1;
            continue;
        }
        let count = per_rule.entry(diag.rule_id.clone()).or_insert(0);
        if *count >= config.max_per_rule_per_file {
            *tripped_rules.entry(diag.rule_id).or_insert(0) += 1;
            continue;
        }
        *count += 1;
        total_kept += 1;
        kept.push(diag);
    }

    for (rule_id, dropped) in tripped_rules {
        kept.push(breaker_notice(
            path,
            format!(
                "sanity circuit breaker halted rule {rule_id:?} after {} hits on a file with syntax errors ({dropped} suppressed)",
                config.max_per_rule_per_file
            ),
        ));
    }
    if total_dropped > 0 {
        kept.push(breaker_notice(
            path,
            format!(
                "sanity circuit breaker halted file diagnostics after {} total hits on a file with syntax errors ({total_dropped} suppressed)",
                config.max_total_per_file
            ),
        ));
    }

    kept
}

fn breaker_notice(path: &str, message: String) -> Diagnostic {
    Diagnostic {
        rule_id: SANITY_BREAKER_RULE.to_owned(),
        path: path.to_owned(),
        span: Span {
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            byte_start: 0,
            byte_end: 0,
        },
        severity: Severity::Warn,
        message,
        note: Some(
            "Fix syntax errors or tune `sanity { max_per_rule_per_file, max_total_per_file }`."
                .to_owned(),
        ),
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}
