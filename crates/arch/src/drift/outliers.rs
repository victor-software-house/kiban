//! Outlier call-site grouping with weighted Jaccard distance.

mod extract;
mod tags;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use bok::Builder;
use kiban_core::{
    diagnostic::{Diagnostic, RelatedLocation, Span},
    plan::Severity,
};
use kiban_syntax::path::is_test_path;
use serde::{Deserialize, Serialize};

pub(crate) use self::extract::split_ident_words;
pub use self::extract::{
    FileCallSiteExtraction, extract_call_site_bags, extract_call_site_bags_for_config,
    extract_file_call_sites, finalize_extracted_call_bags,
};
#[cfg(test)]
use self::tags::collect_wrapper_tags_for_lang;
use super::config::DriftConfig;

/// Rule ID emitted for outlier call sites.
pub const RULE_OUTLIER_CALL: &str = "arch/drift/outlier-call";

/// Syntax context bag captured at one call site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallSiteBag {
    /// Callee symbol name.
    pub symbol: String,
    /// Repository-relative file path.
    pub path: String,
    /// 1-indexed line number.
    pub line: usize,
    /// Exact source span.
    pub span: Span,
    /// Multiset-collapsed context tags at this call site.
    pub tags: BTreeSet<String>,
}

/// One rare call site that skips a common repo guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Builder)]
pub struct OutlierFinding {
    /// Callee symbol name.
    pub symbol: String,
    /// Outlier file path.
    pub path: String,
    /// Outlier source span.
    pub span: Span,
    /// Dominant cluster size.
    pub dominant_count: usize,
    /// Total call sites inspected for this symbol.
    pub total_sites: usize,
    /// Wrapper or context tags present in the dominant group but absent here.
    pub missing_tags: Vec<String>,
    /// Representative peer call site from the dominant cluster.
    pub peer_path: String,
    /// Representative peer span.
    pub peer_span: Span,
}

impl OutlierFinding {
    /// Converts this outlier into a standard [`Diagnostic`].
    #[must_use]
    pub fn to_diagnostic(&self, severity: Severity) -> Diagnostic {
        let missing = if self.missing_tags.is_empty() {
            "dominant wrapper".to_owned()
        } else {
            self.missing_tags.join(", ")
        };
        Diagnostic::builder()
            .rule_id(RULE_OUTLIER_CALL)
            .path(self.path.as_str())
            .span(self.span)
            .severity(severity)
            .message(format!(
                "call to `{}` omits {} used by {}/{} peer callers",
                self.symbol, missing, self.dominant_count, self.total_sites
            ))
            .note(format!(
                "peer example in {}:{}",
                self.peer_path, self.peer_span.line
            ))
            .related(vec![related_location(
                &self.peer_path,
                self.peer_span,
                format!("dominant caller pattern for `{}`", self.symbol),
            )])
            .build()
    }
}

fn related_location(path: &str, span: Span, message: String) -> RelatedLocation {
    RelatedLocation {
        path: path.to_owned(),
        span,
        message,
    }
}

/// Computes inverse document frequency weights for tags across `bags`.
#[must_use]
pub fn compute_idf_weights(bags: &[CallSiteBag]) -> BTreeMap<String, f64> {
    let mut doc_freq: BTreeMap<String, usize> = BTreeMap::new();
    for bag in bags {
        for tag in &bag.tags {
            *doc_freq.entry(tag.clone()).or_insert(0) += 1;
        }
    }
    let total = usize_to_f64(bags.len());
    doc_freq
        .into_iter()
        .map(|(tag, df)| {
            let weight = ((total + 1.0) / (usize_to_f64(df) + 1.0)).ln() + 1.0;
            (tag, weight)
        })
        .collect()
}

/// Computes weighted Jaccard distance with fast size pruning.
///
/// Returns `None` when the size ratio shows the distance exceeds
/// `distance_threshold`.
#[must_use]
pub fn weighted_jaccard_distance(
    a: &BTreeSet<String>,
    b: &BTreeSet<String>,
    idf: &BTreeMap<String, f64>,
    distance_threshold: f64,
    epsilon: f64,
) -> Option<f64> {
    let min_sim = (1.0 - distance_threshold).clamp(0.0, 1.0);
    let c1 = usize_to_f64(a.len());
    let c2 = usize_to_f64(b.len());
    let max_c = c1.max(c2);
    if a.is_empty() && b.is_empty() {
        Some(0.0)
    } else if c1.min(c2) + epsilon < max_c * min_sim * 0.5 {
        // O(1) unweighted cardinality gate before scanning tags.
        None
    } else {
        let mut inter_w = 0.0f64;
        let mut union_w = 0.0f64;
        for tag in a.union(b) {
            let w = idf.get(tag).copied().unwrap_or(1.0);
            union_w += w;
            if a.contains(tag) && b.contains(tag) {
                inter_w += w;
            }
        }
        if union_w <= 0.0 {
            Some(0.0)
        } else {
            let dist = (1.0 - (inter_w / union_w)).clamp(0.0, 1.0);
            (dist <= distance_threshold + epsilon).then_some(dist)
        }
    }
}

/// Groups call sites per callee with complete-linkage Jaccard distance and
/// reports rare outliers when one group has at least `dominant_ratio`.
#[must_use]
pub fn detect_call_site_outliers(
    bags: &[CallSiteBag],
    config: &DriftConfig,
) -> Vec<OutlierFinding> {
    let ignored: BTreeSet<&str> = config.ignore_callees.iter().map(String::as_str).collect();
    let mut by_symbol: BTreeMap<&str, Vec<&CallSiteBag>> = BTreeMap::new();
    for bag in bags {
        if (!config.include_tests && is_test_path(&bag.path))
            || ignored.contains(bag.symbol.as_str())
        {
            continue;
        }
        by_symbol.entry(bag.symbol.as_str()).or_default().push(bag);
    }

    let mut findings = Vec::new();
    for (symbol, sites) in by_symbol {
        if sites.len() < config.min_sites {
            continue;
        }
        let owned: Vec<CallSiteBag> = sites
            .iter()
            .map(|&b| project_site_for_clustering(b, config))
            .collect();
        let idf = compute_idf_weights(&owned);
        let clusters = complete_linkage_cluster(&owned, &idf, config);

        let Some(dominant) = clusters.iter().max_by_key(|c| c.len()) else {
            continue;
        };
        let share = usize_to_f64(dominant.len()) / usize_to_f64(owned.len());
        if share < config.dominant_ratio || dominant.len() == owned.len() {
            continue;
        }

        let dominant_tags = majority_tags(dominant, &owned, config);
        let Some(&peer_idx) = dominant.first() else {
            continue;
        };
        let Some(peer) = owned.get(peer_idx) else {
            continue;
        };
        let dominant_set: BTreeSet<usize> = dominant.iter().copied().collect();

        for (idx, site) in owned.iter().enumerate() {
            if dominant_set.contains(&idx) {
                continue;
            }
            let missing_tags: Vec<String> = dominant_tags
                .iter()
                .filter(|tag| !site.tags.contains(*tag))
                .cloned()
                .collect();
            if missing_tags.is_empty() {
                continue;
            }
            findings.push(
                OutlierFinding::builder()
                    .symbol(symbol)
                    .path(site.path.as_str())
                    .span(site.span)
                    .dominant_count(dominant.len())
                    .total_sites(owned.len())
                    .missing_tags(missing_tags)
                    .peer_path(peer.path.as_str())
                    .peer_span(peer.span)
                    .build(),
            );
        }
    }
    findings.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.span.line.cmp(&b.span.line))
            .then_with(|| a.symbol.cmp(&b.symbol))
    });
    findings
}

fn project_site_for_clustering(bag: &CallSiteBag, config: &DriftConfig) -> CallSiteBag {
    let mut projected = bag.clone();
    if !config.include_usage_position {
        projected.tags.retain(|tag| is_reportable_tag(tag, config));
    }
    projected
}

const MAX_CLUSTER_BUCKETS: usize = 256;

fn complete_linkage_cluster(
    sites: &[CallSiteBag],
    idf: &BTreeMap<String, f64>,
    config: &DriftConfig,
) -> Vec<Vec<usize>> {
    let mut by_tags: BTreeMap<&BTreeSet<String>, Vec<usize>> = BTreeMap::new();
    for (idx, site) in sites.iter().enumerate() {
        by_tags.entry(&site.tags).or_default().push(idx);
    }
    let buckets: Vec<(&BTreeSet<String>, Vec<usize>)> = by_tags.into_iter().collect();
    if buckets.len() > MAX_CLUSTER_BUCKETS {
        return vec![(0..sites.len()).collect()];
    }

    let m = buckets.len();
    let mut dists = vec![vec![None; m]; m];
    for i in 0..m {
        if let Some(row) = dists.get_mut(i)
            && let Some(cell) = row.get_mut(i)
        {
            *cell = Some(0.0);
        }
        for j in (i + 1)..m {
            if let (Some((tags_a, _)), Some((tags_b, _))) = (buckets.get(i), buckets.get(j)) {
                let d = weighted_jaccard_distance(
                    tags_a,
                    tags_b,
                    idf,
                    config.distance_threshold,
                    config.cardinality_epsilon,
                );
                if let Some(row) = dists.get_mut(i)
                    && let Some(cell) = row.get_mut(j)
                {
                    *cell = d;
                }
                if let Some(row) = dists.get_mut(j)
                    && let Some(cell) = row.get_mut(i)
                {
                    *cell = d;
                }
            }
        }
    }

    let mut clusters: Vec<Vec<usize>> = (0..m).map(|idx| vec![idx]).collect();
    loop {
        let mut best_pair: Option<(usize, usize, f64)> = None;
        for i in 0..clusters.len() {
            for j in (i + 1)..clusters.len() {
                if let (Some(ci), Some(cj)) = (clusters.get(i), clusters.get(j))
                    && let Some(max_d) = complete_link_distance(ci, cj, &dists)
                    && max_d <= config.distance_threshold + config.cardinality_epsilon
                    && best_pair.is_none_or(|(_, _, prev)| max_d < prev)
                {
                    best_pair = Some((i, j, max_d));
                }
            }
        }
        let Some((i, j, _)) = best_pair else {
            break;
        };
        let merged = clusters.remove(j);
        if let Some(target) = clusters.get_mut(i) {
            target.extend(merged);
        }
    }

    clusters
        .into_iter()
        .map(|bucket_ids| {
            let mut members: Vec<usize> = bucket_ids
                .into_iter()
                .filter_map(|b| buckets.get(b))
                .flat_map(|(_, idxs)| idxs.iter().copied())
                .collect();
            members.sort_unstable();
            members
        })
        .collect()
}

fn complete_link_distance(ci: &[usize], cj: &[usize], dists: &[Vec<Option<f64>>]) -> Option<f64> {
    let mut max_d = 0.0f64;
    for &a in ci {
        for &b in cj {
            let d = dists.get(a)?.get(b)?.as_ref().copied()?;
            if d > max_d {
                max_d = d;
            }
        }
    }
    Some(max_d)
}

fn majority_tags(cluster: &[usize], sites: &[CallSiteBag], config: &DriftConfig) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for &idx in cluster {
        if let Some(site) = sites.get(idx) {
            for tag in &site.tags {
                *counts.entry(tag.as_str()).or_insert(0) += 1;
            }
        }
    }
    let threshold = (cluster.len() * 4).div_ceil(5);
    let mut out: Vec<String> = counts
        .into_iter()
        .filter(|(tag, count)| *count >= threshold && is_reportable_tag(tag, config))
        .map(|(tag, _)| tag.to_owned())
        .collect();
    out.sort();
    out
}

fn is_reportable_tag(tag: &str, config: &DriftConfig) -> bool {
    let is_safety_guard = tag.starts_with("WRAP:") || tag == "CONTEXT:try";
    let is_position_tag = tag.starts_with("USAGE:") || tag.starts_with("CONTEXT:");
    is_safety_guard || (config.include_usage_position && is_position_tag)
}

fn usize_to_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}
