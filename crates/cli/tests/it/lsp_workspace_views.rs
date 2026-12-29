//! Integration tests for custom `kiban/*` LSP workspace views.

use std::{
    env, fs,
    io::{Error, ErrorKind, Result as IoResult},
    path::{Path, PathBuf},
};

use indoc::indoc;
use serde_json::{Value, json};

use crate::common::{
    Scenario, Suite, kiban_cmd,
    lsp::{LspTestClient, file_uri},
};

fn wait_for_workspace_state(client: &mut LspTestClient, target_kind: &str) -> IoResult<u64> {
    for _ in 0..64 {
        let msg = client.read_msg()?;
        if msg.get("method").and_then(Value::as_str) == Some("kiban/workspaceStateChanged")
            && msg["params"]["kind"].as_str() == Some(target_kind)
        {
            return Ok(msg["params"]["revision"].as_u64().unwrap_or(0));
        }
    }
    Err(Error::new(
        ErrorKind::TimedOut,
        format!("did not receive kiban/workspaceStateChanged for {target_kind}"),
    ))
}

fn create_xdg_sandbox(root: &Path) -> IoResult<PathBuf> {
    let xdg = root.join(".test-xdg");
    for sub in ["cache", "config", "data", "state"] {
        fs::create_dir_all(xdg.join(sub))?;
    }
    Ok(xdg)
}

#[test]
fn lsp_workspace_duplicates_and_cluster_compare_return_holes_and_extractability() {
    let suite = Suite::new("lsp-views-dups").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust-workspace" }
            configure "duplicates" {
              warn_tokens = 12,
              warn_lines = 3,
            }
        "#},
    )
    .expect("kiban.luau");
    repo.file(
        "src/billing.rs",
        indoc! {r#"
            pub fn check_billing(raw: &str) {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    log_error("billing");
                }
            }
        "#},
    )
    .expect("billing.rs");
    repo.file(
        "src/auth.rs",
        indoc! {r#"
            pub fn check_auth(raw: &str) {
                let cleaned = raw.trim();
                if cleaned.is_empty() {
                    log_error("auth");
                }
            }
        "#},
    )
    .expect("auth.rs");

    let mut client = LspTestClient::spawn_with_debounce(repo.path(), 20).expect("spawn lsp");
    let revision = wait_for_workspace_state(&mut client, "duplicates").expect("warmup state");
    assert!(revision >= 1, "revision must advance after warmup");

    let dups_resp = client
        .request("kiban/workspaceDuplicates", &json!({ "groupBy": "roi" }))
        .expect("workspaceDuplicates");
    let result = &dups_resp["result"];
    assert_eq!(result["warmed"].as_bool(), Some(true));
    let clusters = result["clusters"].as_array().expect("clusters array");
    assert_eq!(
        clusters.len(),
        1,
        "expected one duplicate cluster: {result}"
    );
    let cluster = &clusters[0];
    let fingerprint = cluster["fingerprint"].as_str().expect("fingerprint");
    let sites = cluster["sites"].as_array().expect("sites");
    assert_eq!(sites.len(), 2);
    assert!(sites.iter().all(|s| s["symbol"].as_str().is_some()));

    let compare_resp = client
        .request(
            "kiban/clusterCompare",
            &json!({
                "fingerprint": fingerprint,
                "leftSiteIndex": 0,
                "rightSiteIndex": 1,
                "contextLines": 2
            }),
        )
        .expect("clusterCompare");
    let cmp = &compare_resp["result"];
    assert_eq!(cmp["fingerprint"].as_str(), Some(fingerprint));
    assert_eq!(cmp["siteCount"].as_u64(), Some(2));
    assert_eq!(cmp["left"]["languageId"].as_str(), Some("rust"));
    assert_eq!(cmp["extractApplicable"].as_bool(), Some(true));
    let holes = cmp["holes"].as_array().expect("holes array");
    assert!(!holes.is_empty(), "expected parameter holes in {cmp}");
    assert!(
        holes
            .iter()
            .any(|h| h["leftText"].as_str() == Some(r#""auth""#)
                || h["rightText"].as_str() == Some(r#""auth""#)),
        "expected literal divergence hole in {holes:?}"
    );

    let missing_resp = client
        .request(
            "kiban/clusterCompare",
            &json!({ "fingerprint": "rust:0000000000000000" }),
        )
        .expect("missing compare");
    assert!(missing_resp["result"].is_null());

    client.shutdown().expect("shutdown lsp");
}

fn setup_arch_and_trust_repo(name: &str) -> IoResult<(Suite, Scenario, PathBuf)> {
    let suite = Suite::new(name)?;
    let repo = suite.scenario("repo")?;
    let parent = repo
        .path()
        .parent()
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "repo parent missing"))?;
    let xdg = create_xdg_sandbox(parent)?;

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            configure "architecture" {
              cycle_severity = "error",
              layers = {
                {
                  name = "app-layers",
                  layers = { "src/ui", "src/core" },
                },
              },
            }
        "#},
    )?;
    repo.file(
        ".kiban/checks/audit.luau",
        indoc! {r#"
            check "custom/audit" {
              run = function(_ctx) end,
            }
        "#},
    )?;
    repo.file(
        "src/ui/view.ts",
        indoc! {r#"
            import { coreRun } from "../core/run";
            export function render() { return coreRun(); }
        "#},
    )?;
    repo.file(
        "src/core/run.ts",
        indoc! {r#"
            import { render } from "../ui/view";
            export function coreRun() { return render(); }
        "#},
    )?;
    Ok((suite, repo, xdg))
}

#[test]
fn lsp_architecture_overview_reports_cycles_layers_and_dsm_edges() {
    let (_suite, repo, xdg) = setup_arch_and_trust_repo("lsp-views-arch").expect("setup repo");
    let mut client = LspTestClient::spawn_with_xdg(repo.path(), &xdg).expect("spawn lsp");
    let _rev = wait_for_workspace_state(&mut client, "architecture").expect("arch warmup");

    let arch_resp = client
        .request(
            "kiban/architectureOverview",
            &json!({ "dsmDepth": 2, "cyclesOnly": false }),
        )
        .expect("architectureOverview");
    let overview = &arch_resp["result"];
    assert_eq!(overview["warmed"].as_bool(), Some(true));
    assert!(overview["healthScore"].as_f64().is_some());
    assert!(
        !overview["cycles"].as_array().expect("cycles").is_empty(),
        "ui <-> core cycle must be reported: {overview}"
    );
    assert!(
        !overview["layers"].as_array().expect("layers").is_empty(),
        "core -> ui upward layer violation must be reported: {overview}"
    );
    let cell_edges = overview["dsm"]["cellEdges"]
        .as_array()
        .expect("dsm.cellEdges");
    assert!(
        cell_edges
            .iter()
            .any(|cell| cell["isCycle"].as_bool() == Some(true)
                && !cell["edges"].as_array().expect("edges").is_empty()),
        "DSM cellEdges must expose clickable cycle import edges: {cell_edges:?}"
    );
    assert!(
        overview["dsm"]["html"]
            .as_str()
            .is_some_and(|html| html.contains("<table>"))
    );

    client.shutdown().expect("shutdown lsp");
}

#[test]
fn lsp_trust_flip_and_closed_file_refresh_update_views() {
    let (_suite, repo, xdg) = setup_arch_and_trust_repo("lsp-views-trust").expect("setup repo");
    let mut client = LspTestClient::spawn_with_xdg(repo.path(), &xdg).expect("spawn lsp");
    let _rev = wait_for_workspace_state(&mut client, "architecture").expect("arch warmup");

    let untrusted_resp = client
        .request("kiban/trustStatus", &json!({}))
        .expect("trustStatus untrusted");
    assert_eq!(untrusted_resp["result"]["trusted"].as_bool(), Some(false));
    assert_eq!(
        untrusted_resp["result"]["pendingCallbacks"],
        json!(["custom/audit"])
    );
    assert_eq!(
        untrusted_resp["result"]["trustCommand"].as_str(),
        Some("kiban trust")
    );

    let trust_out = kiban_cmd()
        .args(["trust", "--dir", &repo.path().display().to_string()])
        .env("XDG_STATE_HOME", xdg.join("state"))
        .env("XDG_CONFIG_HOME", xdg.join("config"))
        .env("XDG_CACHE_HOME", xdg.join("cache"))
        .env("XDG_DATA_HOME", xdg.join("data"))
        .env("PATH", env::var_os("PATH").unwrap_or_default())
        .output()
        .expect("run kiban trust");
    assert!(trust_out.status.success(), "kiban trust must succeed");

    let view_uri = file_uri(&repo.path().join("src/ui/view.ts"));
    let _ = client.did_open(
        &view_uri,
        "typescript",
        &repo.read("src/ui/view.ts").expect("read view.ts"),
    );

    let trusted_resp = client
        .request("kiban/trustStatus", &json!({}))
        .expect("trustStatus trusted");
    assert_eq!(trusted_resp["result"]["trusted"].as_bool(), Some(true));
    assert_eq!(trusted_resp["result"]["pendingCallbacks"], json!([]));

    let baseline_arch = client
        .request(
            "kiban/architectureOverview",
            &json!({ "dsmDepth": 2, "cyclesOnly": false }),
        )
        .expect("baseline architectureOverview");
    assert!(
        !baseline_arch["result"]["cycles"]
            .as_array()
            .expect("baseline cycles")
            .is_empty(),
        "baseline overview must populate cycle edges before edit: {baseline_arch}"
    );
    assert!(
        !baseline_arch["result"]["layers"]
            .as_array()
            .expect("baseline layers")
            .is_empty(),
        "baseline overview must populate layer findings before edit: {baseline_arch}"
    );

    repo.file(
        "src/core/run.ts",
        "export function coreRun() { return 42; }\n",
    )
    .expect("break cycle externally");
    let refreshed_arch = client
        .request(
            "kiban/architectureOverview",
            &json!({ "dsmDepth": 2, "cyclesOnly": false }),
        )
        .expect("refreshed architectureOverview");
    assert_eq!(
        refreshed_arch["result"]["cycles"],
        json!([]),
        "breaking cycle in closed file must clear cycles: {refreshed_arch}"
    );
    assert_eq!(
        refreshed_arch["result"]["layers"],
        json!([]),
        "removing upward import in closed file must clear layer violations: {refreshed_arch}"
    );

    client.shutdown().expect("shutdown lsp");
}

#[test]
fn lsp_closed_file_transient_skip_retains_retry_tracking() {
    let (_suite, repo, xdg) = setup_arch_and_trust_repo("lsp-views-retry").expect("setup repo");
    let mut client = LspTestClient::spawn_with_xdg(repo.path(), &xdg).expect("spawn lsp");
    let _rev = wait_for_workspace_state(&mut client, "architecture").expect("arch warmup");

    let baseline = client
        .request(
            "kiban/architectureOverview",
            &json!({ "dsmDepth": 2, "cyclesOnly": false }),
        )
        .expect("baseline overview");
    assert!(
        !baseline["result"]["cycles"]
            .as_array()
            .expect("cycles")
            .is_empty(),
        "baseline cycle must exist before transient skip: {baseline}"
    );

    repo.file(
        "src/core/run.ts",
        indoc! {r#"
            // Code generated by tool. DO NOT EDIT.
            export function coreRun() { return 0; }
        "#},
    )
    .expect("mark run.ts generated transiently");
    let skipped = client
        .request(
            "kiban/architectureOverview",
            &json!({ "dsmDepth": 2, "cyclesOnly": false }),
        )
        .expect("overview during generated skip");
    assert_eq!(
        skipped["result"]["cycles"],
        json!([]),
        "generated header temporarily drops run.ts from graph: {skipped}"
    );

    repo.file(
        "src/core/run.ts",
        indoc! {r#"
            import { render } from "../ui/view";
            export function coreRun() { return render(); }
        "#},
    )
    .expect("restore run.ts cycle");
    let recovered = client
        .request(
            "kiban/architectureOverview",
            &json!({ "dsmDepth": 2, "cyclesOnly": false }),
        )
        .expect("overview after recovery");
    assert!(
        !recovered["result"]["cycles"]
            .as_array()
            .expect("recovered cycles")
            .is_empty(),
        "restoring closed file after transient skip must recover cycle: {recovered}"
    );

    client.shutdown().expect("shutdown lsp");
}
