use std::{fs, path::PathBuf, time::Duration};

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
    assert_eq!(evicted_warn, Vec::<PathBuf>::new());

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

    // Keep valid keys when one key is bad. Fail closed on a bad tool_mask.
    plan.overrides.insert(
        "mcp".to_owned(),
        json!({
            "tool_mask": "-*,kiban_map",
            "default_page_tokens": -1,
            "daemon_idle_timeout_secs": 0,
            "reclaim_on_pressure": false
        }),
    );
    let preserved = McpConfig::from_plan(&plan);
    assert_eq!(preserved.tool_mask, "-*,kiban_map");
    assert_eq!(preserved.daemon_idle_timeout_secs, 0);
    assert!(!preserved.reclaim_on_pressure);
    assert_eq!(
        preserved.default_page_tokens,
        McpConfig::default().default_page_tokens
    );

    plan.overrides.insert(
        "mcp".to_owned(),
        json!({
            "tool_mask": 42,
            "daemon_idle_timeout_secs": 15
        }),
    );
    let fail_closed = McpConfig::from_plan(&plan);
    assert_eq!(fail_closed.tool_mask, "-*");
    assert_eq!(fail_closed.daemon_idle_timeout_secs, 15);
}

#[test]
fn cache_reclaim_keeps_held_snapshot_and_clears_fragments_without_full_clone() {
    let suite = Suite::new("mcp-cache-shared-arc");
    let repo = suite.scenario("repo");
    let _ = repo.file("src/lib.rs", "pub fn alpha() -> i32 { 1 }\n");

    let store = WorkspaceCacheStore::default();
    let (held_snapshot, _) = store.refresh_workspace(repo.path()).expect("refresh");
    assert_eq!(held_snapshot.corpus.fragments.len(), 1);

    let (stats, _) = store.reclaim(PressureAction::Warn, Duration::from_secs(60));
    assert_eq!(stats.fragment_files, 0);
    assert_eq!(held_snapshot.corpus.fragments.len(), 1);
}

#[cfg(all(unix, feature = "mcp-daemon"))]
#[test]
fn watch_dirs_include_src_build_reset_coverage_on_growth_and_flag_truncation() {
    use kiban_engine::ignore_eval::discover_watch_dirs;

    use super::{ConfigChange, WatchCoverage, WatchTargets, WatchTracking};

    let suite = Suite::new("mcp-watch-dirs");
    let repo = suite.scenario("repo");
    let _ = repo.file("src/lib.rs", "pub fn root() -> i32 { 1 }\n");
    let _ = repo.file("src/build/helper.rs", "pub fn helper() -> i32 { 2 }\n");

    let full_scan =
        discover_watch_dirs(repo.path(), &[], &Plan::default().ignore, 64).expect("full scan");
    assert!(!full_scan.truncated);
    let rel_dirs: Vec<String> = full_scan
        .dirs
        .iter()
        .filter_map(|p| p.strip_prefix(repo.path()).ok())
        .map(|p| p.display().to_string())
        .collect();
    assert_eq!(rel_dirs, vec!["", "src", "src/build"]);

    let capped_scan =
        discover_watch_dirs(repo.path(), &[], &Plan::default().ignore, 2).expect("capped scan");
    assert!(capped_scan.truncated);

    let store = WorkspaceCacheStore::default();
    store.set_watch_tracking(WatchTracking::Enabled);
    let (_, canonical) = store.refresh_workspace(repo.path()).expect("initial");
    store.set_watch_coverage(&canonical, WatchCoverage::Complete);
    assert!(!store.needs_watch_registration(&canonical));

    let _ = repo.file("src/new_dir/mod.rs", "pub fn added() -> i32 { 3 }\n");
    store.mark_dirty(&canonical, ConfigChange::CodeOnly);
    let _ = store.refresh_workspace(repo.path()).expect("after add");
    assert!(
        store.needs_watch_registration(&canonical),
        "growing watch dirs/files must reset Complete coverage to Unwatched"
    );
    let WatchTargets::Paths(targets) = store
        .collect_watch_targets(&canonical)
        .expect("watch targets")
    else {
        panic!("expected non-truncated watch targets");
    };
    let rel_targets: Vec<String> = targets
        .iter()
        .filter_map(|p| p.strip_prefix(&canonical).ok())
        .map(|p| p.display().to_string())
        .collect();
    assert_eq!(
        rel_targets,
        vec![
            "",
            "src",
            "src/build",
            "src/build/helper.rs",
            "src/lib.rs",
            "src/new_dir",
            "src/new_dir/mod.rs",
        ]
    );
}

#[cfg(all(unix, feature = "mcp-daemon"))]
#[test]
fn cache_fast_path_reloads_config_watches_ignores_and_refreshes_manifests() {
    use kiban_core::error::KibanError;

    use super::{ConfigChange, WatchCoverage, WatchTargets, WatchTracking};

    let suite = Suite::new("mcp-cache-coverage");
    let repo = suite.scenario("repo");
    let _ = repo.file(".kiban/init.luau", "use { \"@std/rust\" }\n");
    let _ = repo.file(".kibanignore", "target/\n");
    let _ = repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["crates/pkg"]
        "#},
    );
    let _ = repo.file(
        "crates/pkg/Cargo.toml",
        indoc! {r#"
            [package]
            name = "alpha"
            version = "0.1.0"
        "#},
    );
    let _ = repo.file("crates/pkg/src/lib.rs", "pub fn ok() -> i32 { 1 }\n");

    let store = WorkspaceCacheStore::default();
    store.set_watch_tracking(WatchTracking::Enabled);
    let (snap1, canonical) = store.refresh_workspace(repo.path()).expect("initial");

    let graph1 = store.module_graph(&canonical, &snap1.corpus);
    assert!(graph1.nodes.iter().any(|n| n.owner == "alpha"));
    let _ = repo.file(
        "crates/pkg/Cargo.toml",
        indoc! {r#"
            [package]
            name = "beta"
            version = "0.1.0"
        "#},
    );
    let graph2 = store.module_graph(&canonical, &snap1.corpus);
    assert!(graph2.nodes.iter().any(|n| n.owner == "beta"));

    store.set_watch_coverage(&canonical, WatchCoverage::Complete);

    let (fast_snap, _) = store.refresh_workspace(repo.path()).expect("fast path");
    assert_eq!(fast_snap.refreshed_files, 0);

    let WatchTargets::Paths(targets) = store.collect_watch_targets(&canonical).expect("targets")
    else {
        panic!("expected non-truncated targets");
    };
    let rel_targets: Vec<String> = targets
        .iter()
        .filter_map(|p| p.strip_prefix(&canonical).ok())
        .map(|p| p.display().to_string())
        .collect();
    assert_eq!(
        rel_targets,
        vec![
            "",
            ".kiban",
            ".kiban/init.luau",
            ".kibanignore",
            "Cargo.toml",
            "crates",
            "crates/pkg",
            "crates/pkg/Cargo.toml",
            "crates/pkg/src",
            "crates/pkg/src/lib.rs",
        ]
    );

    store.mark_dirty(&canonical, ConfigChange::ConfigOrGit);
    let _ = repo.file(".kiban/init.luau", "invalid luau syntax (((\n");
    let err = store
        .refresh_workspace(repo.path())
        .expect_err("invalid luau config fails refresh");
    assert!(
        matches!(
            err.downcast_ref::<KibanError>(),
            Some(KibanError::Luau {
                path: _,
                message: _,
            })
        ),
        "expected Luau config error, got: {err:?}"
    );

    let _ = repo.file(".kiban/init.luau", "use { \"@std/rust\" }\n");
    let _ = store.refresh_workspace(repo.path()).expect("recovered");
    let _ = store.reclaim(PressureAction::Warn, Duration::from_secs(60));
    let stale_graph = store.module_graph(&canonical, &snap1.corpus);
    assert_eq!(stale_graph.nodes.len(), 2);
}

#[cfg(all(unix, feature = "mcp-daemon"))]
#[test]
fn module_graph_revalidates_manifests_when_dirty_gen_advances_under_lock_contention() {
    use super::{ConfigChange, WatchCoverage, WatchTracking};

    let suite = Suite::new("mcp-graph-validated-gen");
    let repo = suite.scenario("repo");
    let _ = repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            members = ["crates/pkg"]
        "#},
    );
    let _ = repo.file(
        "crates/pkg/Cargo.toml",
        indoc! {r#"
            [package]
            name = "alpha"
            version = "0.1.0"
        "#},
    );
    let _ = repo.file("crates/pkg/src/lib.rs", "pub fn ok() -> i32 { 1 }\n");

    let store = WorkspaceCacheStore::default();
    store.set_watch_tracking(WatchTracking::Enabled);
    let (snap1, canonical) = store.refresh_workspace(repo.path()).expect("initial");
    store.set_watch_coverage(&canonical, WatchCoverage::Complete);

    let graph1 = store.module_graph(&canonical, &snap1.corpus);
    assert!(graph1.nodes.iter().any(|n| n.owner == "alpha"));

    // Simulate `mark_dirty` advancing `dirty_gen` while the workspace state
    // lock is held (so `try_lock` skips setting `graph_stale`), followed by a
    // clean `refresh_workspace`.
    let _ = repo.file(
        "crates/pkg/Cargo.toml",
        indoc! {r#"
            [package]
            name = "gamma"
            version = "0.1.0"
        "#},
    );
    {
        let slot = store.get_slot(&canonical).expect("slot");
        let _held = slot.state.lock().expect("lock state");
        store.mark_dirty(&canonical, ConfigChange::CodeOnly);
    }
    let (snap2, _) = store.refresh_workspace(repo.path()).expect("sync gen");
    let graph2 = store.module_graph(&canonical, &snap2.corpus);
    assert!(
        graph2.nodes.iter().any(|n| n.owner == "gamma"),
        "module_graph must revalidate manifests when dirty_gen advanced past graph_validated_gen"
    );
}

#[cfg(all(unix, feature = "mcp-daemon"))]
#[test]
fn git_ignore_watch_dirs_and_confined_roots_enforce_scope() {
    use kiban_engine::ignore_eval::discover_watch_dirs;

    use crate::commands::mcp::SymbolicMcpServer;

    let suite = Suite::new("mcp-cache-scope");
    let repo = suite.scenario("repo");
    let git_repo = suite.scenario("git-repo");
    let other = suite.scenario("other");
    let _ = repo.file("src/lib.rs", "pub fn ok() -> i32 { 1 }\n");
    let _ = git_repo.file(".git/HEAD", "ref: refs/heads/main\n");
    let _ = git_repo.file(".ignore", "extra/\n");
    let _ = git_repo.file("extra/keep.rs", "pub fn kept() -> i32 { 2 }\n");
    let _ = other.file("lib.rs", "pub fn other() -> i32 { 3 }\n");

    let git_scan =
        discover_watch_dirs(git_repo.path(), &[], &Plan::default().ignore, 64).expect("git scan");
    assert!(!git_scan.truncated);
    let git_rel_dirs: Vec<String> = git_scan
        .dirs
        .iter()
        .filter_map(|p| p.strip_prefix(git_repo.path()).ok())
        .map(|p| p.display().to_string())
        .collect();
    assert_eq!(git_rel_dirs, vec!["", "extra"]);

    let confined = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    let scope_reply = confined
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "kiban/daemonScope",
            "params": {}
        }))
        .expect("scope reply");
    assert!(scope_reply["result"]["confinedRoot"].is_string());

    let bad_dir = confined
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "kiban_symbols",
                "arguments": { "query": "ok", "dir": other.path().display().to_string() }
            }
        }))
        .expect("confined reply");
    assert!(bad_dir["error"]["message"].is_string());

    let sub_ok = confined
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "kiban_symbols",
                "arguments": { "query": "ok", "dir": "src" }
            }
        }))
        .expect("subdir reply");
    assert_eq!(sub_ok["result"]["isError"].as_bool(), Some(false));

    let daemon = SymbolicMcpServer::new_daemon(repo.path().to_path_buf(), McpConfig::default());
    let daemon_scope = daemon
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "kiban/daemonScope",
            "params": {}
        }))
        .expect("daemon scope");
    assert!(daemon_scope["result"]["confinedRoot"].is_null());

    let file_err = daemon
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "kiban_symbols",
                "arguments": { "query": "ok", "dir": "src/lib.rs" }
            }
        }))
        .expect("file dir reply");
    assert!(file_err["error"]["message"].is_string());
}
