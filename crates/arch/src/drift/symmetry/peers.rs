//! Peer checks for trait impl guards (`arch/drift/impl-symmetry`) and error
//! cleanup (`arch/drift/error-cleanup`).

use std::collections::{BTreeMap, BTreeSet};

use kiban_core::diagnostic::Diagnostic;

use super::{related_location, symmetry_diagnostic};
use crate::drift::{
    config::DriftConfig,
    footprints::{FunctionFootprint, ResourceCluster},
};

/// Rule ID for missing guard axes across sibling trait or interface impls.
pub const RULE_IMPL_SYMMETRY: &str = "arch/drift/impl-symmetry";
/// Rule ID for missing cleanup or rollback calls on error paths.
pub const RULE_ERROR_CLEANUP: &str = "arch/drift/error-cleanup";

/// Flags `(k - 1) / k` guard omissions across peers implementing the same
/// trait or interface method.
#[must_use]
pub fn check_impl_symmetry(
    footprints: &[FunctionFootprint],
    config: &DriftConfig,
) -> Vec<Diagnostic> {
    if config.impl_symmetry_min_peers == 0 {
        return Vec::new();
    }
    let mut by_trait_method: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (idx, fp) in footprints.iter().enumerate() {
        for trait_name in &fp.impl_traits {
            by_trait_method
                .entry((trait_name.as_str(), fp.symbol.as_str()))
                .or_default()
                .push(idx);
        }
    }

    let mut seen: BTreeSet<(usize, String)> = BTreeSet::new();
    let mut diags = Vec::new();
    for ((trait_name, method), members) in by_trait_method {
        let k = members.len();
        if k < config.impl_symmetry_min_peers {
            continue;
        }
        let mut axis_present: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for &idx in &members {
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
            let Some(peer) = present.first().and_then(|&i| footprints.get(i)) else {
                continue;
            };
            for &idx in &members {
                if present_set.contains(&idx) {
                    continue;
                }
                let Some(missing_fp) = footprints.get(idx) else {
                    continue;
                };
                if !seen.insert((idx, axis.to_owned())) {
                    continue;
                }
                diags.push(symmetry_diagnostic(
                    RULE_IMPL_SYMMETRY,
                    &missing_fp.path,
                    missing_fp.span,
                    config.severity,
                    format!(
                        "`{trait_name}::{method}` omits `{axis}` guard used by {}/{k} sibling impls",
                        present.len()
                    ),
                    format!(
                        "impl symmetry ratio {}/{k}; peer `{}` in {}:{}",
                        present.len(),
                        peer.symbol,
                        peer.path,
                        peer.span.line
                    ),
                    related_location(
                        &peer.path,
                        peer.span,
                        format!("sibling `{trait_name}::{method}` applying `{axis}`"),
                    ),
                ));
            }
        }
    }
    diags
}

/// Flags `(k - 1) / k` missing error cleanup calls across peers that share a
/// resource or trait method.
#[must_use]
pub fn check_error_cleanup(
    clusters: &[ResourceCluster],
    footprints: &[FunctionFootprint],
    config: &DriftConfig,
) -> Vec<Diagnostic> {
    if config.error_cleanup_min_peers == 0 {
        return Vec::new();
    }
    let mut peer_groups: Vec<(String, Vec<usize>)> = clusters
        .iter()
        .map(|cluster| (cluster.tag.clone(), cluster.member_indices.clone()))
        .collect();

    let mut by_trait_method: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (idx, fp) in footprints.iter().enumerate() {
        for trait_name in &fp.impl_traits {
            by_trait_method
                .entry((trait_name.clone(), fp.symbol.clone()))
                .or_default()
                .push(idx);
        }
    }
    for ((trait_name, method), members) in by_trait_method {
        peer_groups.push((format!("{trait_name}::{method}"), members));
    }

    let mut seen: BTreeSet<(usize, String)> = BTreeSet::new();
    let mut diags = Vec::new();
    for (group_label, members) in peer_groups {
        let err_members: Vec<usize> = members
            .into_iter()
            .filter(|&idx| footprints.get(idx).is_some_and(|fp| fp.has_error_path))
            .collect();
        let k = err_members.len();
        if k < config.error_cleanup_min_peers {
            continue;
        }
        let mut action_present: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for &idx in &err_members {
            if let Some(fp) = footprints.get(idx) {
                for action in &fp.error_cleanup_actions {
                    action_present.entry(action.as_str()).or_default().push(idx);
                }
            }
        }
        for (action, present) in action_present {
            if present.len() + 1 != k {
                continue;
            }
            let present_set: BTreeSet<usize> = present.iter().copied().collect();
            let Some(peer) = present.first().and_then(|&i| footprints.get(i)) else {
                continue;
            };
            for &idx in &err_members {
                if present_set.contains(&idx) {
                    continue;
                }
                let Some(missing_fp) = footprints.get(idx) else {
                    continue;
                };
                if !seen.insert((idx, action.to_owned())) {
                    continue;
                }
                diags.push(symmetry_diagnostic(
                    RULE_ERROR_CLEANUP,
                    &missing_fp.path,
                    missing_fp.span,
                    config.severity,
                    format!(
                        "`{}` handles `{group_label}` errors without `{action}` used by {}/{k} peers",
                        missing_fp.symbol,
                        present.len()
                    ),
                    format!(
                        "error cleanup ratio {}/{k}; peer `{}` in {}:{}",
                        present.len(),
                        peer.symbol,
                        peer.path,
                        peer.span.line
                    ),
                    related_location(
                        &peer.path,
                        peer.span,
                        format!("peer performing `{action}` on error"),
                    ),
                ));
            }
        }
    }
    diags
}
