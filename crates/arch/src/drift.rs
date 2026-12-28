//! Intent-drift checks: outlier call sites, resource tags, and symmetry rules.

pub mod config;
pub mod footprints;
pub mod outliers;
pub mod symmetry;

use std::{borrow::Cow, path::Path};

use kiban_core::diagnostic::Diagnostic;
use kiban_index::FileIndexEntry;
use kiban_syntax::path::is_test_path;
use serde::{Deserialize, Serialize};

pub use self::{
    config::{CustomResourceRule, DriftConfig},
    footprints::{
        FunctionFootprint, ResourceCluster, cluster_resource_footprints,
        extract_resource_footprints,
    },
    outliers::{
        CallSiteBag, OutlierFinding, compute_idf_weights, detect_call_site_outliers,
        extract_call_site_bags,
    },
    symmetry::{
        check_axis_coverage, check_cache_symmetry, check_paired_writes, check_sibling_drift,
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
    let scoped: Cow<'_, [FileIndexEntry]> = if config.include_tests {
        Cow::Borrowed(entries)
    } else {
        Cow::Owned(
            entries
                .iter()
                .filter(|entry| !is_test_path(&entry.path))
                .cloned()
                .collect(),
        )
    };
    let active_entries = scoped.as_ref();
    let bags = extract_call_site_bags(repo_root, active_entries);
    let outliers = detect_call_site_outliers(&bags, config);

    let footprints = extract_resource_footprints(repo_root, active_entries, config);
    let resource_clusters = cluster_resource_footprints(&footprints, config);

    let mut diagnostics = Vec::new();
    for outlier in &outliers {
        diagnostics.push(outlier.to_diagnostic(config.severity));
    }
    diagnostics.extend(check_axis_coverage(&resource_clusters, &footprints, config));
    diagnostics.extend(check_sibling_drift(repo_root, active_entries, config));
    diagnostics.extend(check_paired_writes(&footprints, config));
    diagnostics.extend(check_cache_symmetry(&footprints, config));

    DriftReport {
        outliers,
        resource_clusters,
        diagnostics,
    }
}
