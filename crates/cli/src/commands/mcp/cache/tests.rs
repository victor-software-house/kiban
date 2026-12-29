use std::{fs, time::Duration};

use ctl_core::fixture::Suite;
use indoc::indoc;
use kiban_core::plan::Plan;
use serde_json::json;

use super::{PressureAction, WorkspaceCacheStore};
use crate::commands::mcp::McpConfig;

#[test]
fn cache_store_warms_module_graph_handles_deletions_and_reclaims() {
    let suite = Suite::new("mcp-cache-unit");
    let repo = suite.scenario("repo");
    let _ = repo.file(
        "src/lib.rs",
        indoc! {"
            pub fn compute(raw: &str) -> usize {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return 0;
                }
                trimmed.len()
            }
        "},
    );
    let _ = repo.file("src/extra.rs", "pub fn extra() -> i32 { 7 }\n");
    let _ = repo.file(
        "src/gen.rs",
        indoc! {"
            // @generated
            pub fn skip() {}
        "},
    );

    let store = WorkspaceCacheStore::default();
    let (snap1, canonical) = store
        .refresh_workspace(repo.path())
        .expect("initial refresh");
    assert_eq!(snap1.refreshed_files, 2);
    assert!(snap1.corpus.index.get_by_path("src/gen.rs").is_none());

    let graph1 = store.module_graph(&canonical, &snap1.corpus);
    assert_eq!(graph1.nodes.len(), 2);
    let stats_warm = store.stats();
    assert_eq!(stats_warm.workspaces, 1);
    assert_eq!(stats_warm.cached_graphs, 1);
    assert_eq!(stats_warm.fragment_files, 2);

    let graph2 = store.module_graph(&canonical, &snap1.corpus);
    assert_eq!(graph2.nodes.len(), graph1.nodes.len());

    fs::remove_file(repo.path().join("src/extra.rs")).expect("remove extra");
    let (snap2, _) = store
        .refresh_workspace(repo.path())
        .expect("post-delete refresh");
    assert_eq!(snap2.refreshed_files, 1);
    assert!(snap2.corpus.index.get_by_path("src/extra.rs").is_none());

    let (after_warn, evicted_warn) = store.reclaim(PressureAction::Warn, Duration::from_secs(60));
    assert_eq!(after_warn.workspaces, 1);
    assert_eq!(after_warn.cached_graphs, 0);
    assert_eq!(after_warn.fragment_files, 0);
    assert!(evicted_warn.is_empty());

    let (after_crit, evicted_crit) =
        store.reclaim(PressureAction::Critical, Duration::from_secs(60));
    assert_eq!(after_crit.workspaces, 0);
    assert_eq!(evicted_crit, vec![canonical]);
}

#[test]
fn mcp_config_from_plan_decodes_partial_overrides_and_clamps_zeros() {
    let mut plan = Plan::default();
    assert_eq!(McpConfig::from_plan(&plan), McpConfig::default());

    plan.overrides.insert(
        "mcp".to_owned(),
        json!({
            "tool_mask": "-*,kiban_map",
            "default_page_tokens": 0,
            "max_search_results": 0,
            "daemon_idle_timeout_secs": 45,
            "max_watched_paths": 128,
            "reclaim_on_pressure": false
        }),
    );
    let parsed = McpConfig::from_plan(&plan);
    assert_eq!(parsed.tool_mask, "-*,kiban_map");
    assert_eq!(
        parsed.default_page_tokens,
        McpConfig::default().default_page_tokens
    );
    assert_eq!(
        parsed.max_search_results,
        McpConfig::default().max_search_results
    );
    assert_eq!(parsed.daemon_idle_timeout_secs, 45);
    assert_eq!(parsed.max_watched_paths, 128);
    assert!(!parsed.reclaim_on_pressure);

    // Keep the tool mask when another field is bad.
    plan.overrides.insert(
        "mcp".to_owned(),
        json!({
            "tool_mask": "-*,kiban_map",
            "default_page_tokens": -1
        }),
    );
    let preserved = McpConfig::from_plan(&plan);
    assert_eq!(preserved.tool_mask, "-*,kiban_map");
}
