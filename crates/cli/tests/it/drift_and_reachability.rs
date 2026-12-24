use std::collections::BTreeSet;
use std::io;
use std::process::ExitCode;

use indoc::indoc;
use kiban::{McpConfig, SymbolicMcpServer};
use serde_json::{Value, json};

use crate::common::{Scenario, Suite, run_kiban_bin};

fn seed_drift_repo(repo: &Scenario) -> io::Result<()> {
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
            configure "intent_drift" {
                min_sites = 5,
                dominant_ratio = 0.80,
                axis_min_peers = 3,
                custom_resources = {
                    { tag_prefix = "queue:", call_names = { "enqueue_job" } },
                },
            }
            configure "reachability" {
                enabled = false,
            }
        "#},
    )?;

    repo.file(
        "src/calls.rs",
        indoc! {r#"
            pub fn with_timeout<T>(f: impl FnOnce() -> T) -> T { f() }
            pub fn http_fetch(_url: &str) {}
            pub fn call_a() { with_timeout(|| http_fetch("a")); }
            pub fn call_b() { with_timeout(|| http_fetch("b")); }
            pub fn call_c() { with_timeout(|| http_fetch("c")); }
            pub fn call_d() { with_timeout(|| http_fetch("d")); }
            pub fn call_e() { with_timeout(|| http_fetch("e")); }
            pub fn call_bad() { http_fetch("z"); }
        "#},
    )?;

    repo.file(
        "src/orders.rs",
        indoc! {r#"
            pub fn authorize() {}
            pub fn query(_sql: &str) {}
            pub fn invalidate_cache(_key: &str) {}
            pub fn enqueue_job(_topic: &str) {}
            pub fn retry_block<T>(f: impl FnOnce() -> T) -> T { f() }
            pub fn create_order() { authorize(); query("INSERT INTO orders VALUES (1)"); invalidate_cache("cache:order:1"); }
            pub fn update_order() { authorize(); query("UPDATE orders SET s = 1"); invalidate_cache("cache:order:2"); }
            pub fn cancel_order() { authorize(); query("DELETE FROM orders WHERE id = 1"); invalidate_cache("cache:order:3"); }
            pub fn backfill_order() { query("UPDATE orders SET s = 2"); }
            pub fn job_1() { retry_block(|| enqueue_job("billing")); }
            pub fn job_2() { retry_block(|| enqueue_job("billing")); }
            pub fn job_3() { retry_block(|| enqueue_job("billing")); }
            pub fn job_4() { enqueue_job("billing"); }
        "#},
    )?;
    Ok(())
}

#[test]
fn drift_outliers_plane_c_and_custom_luau_rules_surface_across_cli_and_mcp() {
    let suite = Suite::new("s7-drift").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    seed_drift_repo(&repo).expect("seed drift repo");

    let dir_str = repo.path().display().to_string();
    let (arch_code, arch_out, arch_err) = run_kiban_bin(&["arch", "--dir", &dir_str, "--json"]);
    assert_eq!(
        arch_code,
        ExitCode::SUCCESS,
        "warn-only exits 0; err={arch_err}"
    );
    let arch_json: Value = serde_json::from_str(&arch_out).expect("arch json");
    let rule_ids: BTreeSet<&str> = arch_json["report"]["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter_map(|d| d["rule_id"].as_str())
        .collect();
    let expected_rules: BTreeSet<&str> = BTreeSet::from([
        "arch/drift/axis-coverage",
        "arch/drift/cache-symmetry",
        "arch/drift/outlier-call",
    ]);
    assert_eq!(rule_ids, expected_rules);
    assert!(
        arch_json["report"]["health"]["overall_score"]
            .as_f64()
            .is_some(),
        "Bayesian health score present: {arch_json}"
    );

    // MCP `kiban_callers` reports the same call-site outlier.
    let mcp = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    let callers_resp = mcp
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "kiban_callers",
                "arguments": {
                    "path": "src/calls.rs",
                    "symbol": "http_fetch"
                }
            }
        }))
        .expect("mcp callers");
    assert_eq!(
        callers_resp["result"]["structuredContent"]["outliers"]
            .as_array()
            .map(Vec::len),
        Some(1),
        "MCP kiban_callers surfaces outlier: {callers_resp}"
    );

    // `kiban check` reports the exact same drift warnings at `warn` severity.
    let (chk_code, chk_out, chk_err) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--json", "--no-cache"]);
    assert_eq!(
        chk_code,
        ExitCode::SUCCESS,
        "warn-only check exits 0; err={chk_err}"
    );
    let chk_json: Value = serde_json::from_str(&chk_out).expect("check json");
    let chk_rules: BTreeSet<&str> = chk_json["diagnostics"]
        .as_array()
        .expect("check diagnostics")
        .iter()
        .filter_map(|d| d["rule_id"].as_str())
        .filter(|id| id.starts_with("arch/drift/"))
        .collect();
    assert_eq!(chk_rules, expected_rules);
}

#[test]
fn dual_root_reachability_splits_classes_honors_custom_roots_and_explains_scores() {
    let suite = Suite::new("s7-reachability").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
            configure "intent_drift" {
                enabled = false,
            }
            configure "reachability" {
                min_confidence = 65,
                roots = { "src/plugin_entry.rs" },
            }
        "#},
    )
    .expect("kiban.luau");
    repo.file(
        "src/main.rs",
        indoc! {"
            mod helpers;
            fn main() {
                helpers::live_fn();
            }
        "},
    )
    .expect("main.rs");
    repo.file(
        "src/helpers.rs",
        indoc! {"
            pub fn live_fn() {}
            fn only_tested() {}
            fn truly_dead() {}
        "},
    )
    .expect("helpers.rs");
    repo.file(
        "tests/integration.rs",
        indoc! {"
            #[test]
            fn checks_helper() {
                only_tested();
            }
        "},
    )
    .expect("integration.rs");
    repo.file("src/orphan.rs", "fn lonely() {}\n")
        .expect("orphan.rs");
    repo.file("src/plugin_entry.rs", "fn boot_plugin() {}\n")
        .expect("plugin_entry.rs");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&["arch", "--dir", &dir_str, "--explain", "--json"]);
    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "warn-only exits 0; stderr={stderr}"
    );
    let json_val: Value = serde_json::from_str(&stdout).expect("arch json");
    let findings = json_val["report"]["reachability"]["findings"]
        .as_array()
        .expect("reachability findings");

    let mut pairs: Vec<(String, String)> = findings
        .iter()
        .map(|f| {
            (
                f["class"].as_str().unwrap_or("").to_owned(),
                f["symbol"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    pairs.sort();
    assert_eq!(
        pairs,
        vec![
            ("orphaned_module".to_owned(), "src/orphan.rs".to_owned()),
            ("unused".to_owned(), "truly_dead".to_owned()),
            ("used_only_by_tests".to_owned(), "only_tested".to_owned()),
        ],
        "expected exact split across Unused, UsedOnlyByTests, OrphanedModule with plugin_entry live"
    );

    let (exp_code, exp_out, exp_err) = run_kiban_bin(&["arch", "--dir", &dir_str, "--explain"]);
    assert_eq!(exp_code, ExitCode::SUCCESS, "stderr={exp_err}");
    insta::assert_snapshot!("arch_reachability_explain_output", exp_out);
}
