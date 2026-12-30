//! Intent-drift checks: outlier call sites, resource tags, and symmetry rules.

pub mod config;
pub mod footprints;
pub mod outliers;
pub mod symmetry;

use std::{mem, path::Path};

use kiban_core::diagnostic::Diagnostic;
use kiban_index::FileIndexEntry;
use kiban_syntax::Node;
use serde::{Deserialize, Serialize};

pub use self::{
    config::{CustomResourceRule, DriftConfig},
    footprints::{
        FunctionFootprint, ResourceCluster, cluster_resource_footprints,
        extract_resource_footprints, extract_resource_footprints_from_sources,
    },
    outliers::{
        CallSiteBag, FileCallSiteExtraction, OutlierFinding, compute_idf_weights,
        detect_call_site_outliers, extract_call_site_bags, extract_call_site_bags_for_config,
        extract_file_call_sites, finalize_extracted_call_bags,
    },
    symmetry::{
        RULE_ERROR_CLEANUP, RULE_IMPL_SYMMETRY, check_axis_coverage, check_cache_symmetry,
        check_error_cleanup, check_impl_symmetry, check_paired_writes, check_sibling_drift,
    },
};

/// Summary returned by [`analyze_intent_drift`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DriftReport {
    /// Outlier call-site alerts.
    pub outliers: Vec<OutlierFinding>,
    /// Rarity-ranked shared resource groups.
    pub resource_clusters: Vec<ResourceCluster>,
    /// All drift diagnostics ready for CLI, LSP, and MCP surfaces.
    pub diagnostics: Vec<Diagnostic>,
}

/// Runs call-site outlier, resource tag, and symmetry drift checks across
/// `entries`.
#[must_use]
pub fn analyze_intent_drift(
    repo_root: &Path,
    entries: &[FileIndexEntry],
    config: &DriftConfig,
) -> DriftReport {
    if !config.enabled {
        return DriftReport::default();
    }
    let bags = extract_call_site_bags_for_config(repo_root, entries, config);
    let outliers = detect_call_site_outliers(&bags, config);

    let footprints = extract_resource_footprints(repo_root, entries, config);
    let resource_clusters = cluster_resource_footprints(&footprints, config);

    let mut diagnostics = Vec::new();
    for outlier in &outliers {
        diagnostics.push(outlier.to_diagnostic(config.severity));
    }
    diagnostics.extend(check_axis_coverage(&resource_clusters, &footprints, config));
    diagnostics.extend(check_impl_symmetry(&footprints, config));
    diagnostics.extend(check_error_cleanup(&resource_clusters, &footprints, config));
    diagnostics.extend(check_sibling_drift(repo_root, entries, config));
    diagnostics.extend(check_paired_writes(&footprints, config));
    diagnostics.extend(check_cache_symmetry(&footprints, config));

    DriftReport {
        outliers,
        resource_clusters,
        diagnostics,
    }
}

pub(in crate::drift) fn slice_text<'a>(node: Node<'_>, bytes: &'a [u8]) -> Option<&'a str> {
    bytes
        .get(node.start_byte()..node.end_byte())
        .and_then(|s| str::from_utf8(s).ok())
}

pub(in crate::drift) fn call_head_name(call_node: Node<'_>, bytes: &[u8]) -> Option<String> {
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

pub(in crate::drift) fn split_ident_words(ident: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut prev_lower_or_digit = false;
    for ch in ident.chars() {
        if !ch.is_ascii_alphanumeric() {
            if !current.is_empty() {
                words.push(mem::take(&mut current));
            }
            prev_lower_or_digit = false;
            continue;
        }
        if prev_lower_or_digit && ch.is_ascii_uppercase() && !current.is_empty() {
            words.push(mem::take(&mut current));
        }
        prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        current.push(ch.to_ascii_lowercase());
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}
