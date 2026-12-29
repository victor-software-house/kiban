use std::time::Duration;

use ctl_core::fixture::Suite;
use indoc::indoc;

use super::{PressureAction, WorkspaceCacheStore};

#[test]
fn cache_store_warms_module_graph_and_reclaims_under_pressure() {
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

    let store = WorkspaceCacheStore::default();
    let (snap1, canonical) = store
        .refresh_workspace(repo.path())
        .expect("initial refresh");
    assert_eq!(snap1.refreshed_files, 1);

    let graph1 = store.module_graph(&canonical, &snap1.corpus.index);
    assert_eq!(graph1.nodes.len(), 1);
    let stats_warm = store.stats();
    assert_eq!(stats_warm.workspaces, 1);
    assert_eq!(stats_warm.cached_graphs, 1);
    assert_eq!(stats_warm.fragment_files, 1);

    let graph2 = store.module_graph(&canonical, &snap1.corpus.index);
    assert_eq!(graph2.nodes.len(), graph1.nodes.len());

    let after_warn = store.reclaim(PressureAction::Warn, Duration::from_secs(60));
    assert_eq!(after_warn.workspaces, 1);
    assert_eq!(after_warn.cached_graphs, 0);
    assert_eq!(after_warn.fragment_files, 0);

    let after_crit = store.reclaim(PressureAction::Critical, Duration::from_secs(60));
    assert_eq!(after_crit.workspaces, 0);
}
