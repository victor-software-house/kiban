use std::collections::BTreeMap;
use std::process::ExitCode;

use indoc::indoc;
use kiban::cli::{CliOutput, EmptyOutcome};
use kiban::core::plan::EditPlan;
use kiban::lsp::edit_plan_to_workspace_edit_json;
use kiban::{McpConfig, SymbolicMcpServer, ToolMask};
use rstest::rstest;
use serde_json::{Value, json};

use crate::common::{Suite, run_kiban_bin};

#[test]
fn symbolic_mcp_exposes_seven_tools_and_enforces_deny_first_masks() {
    let suite = Suite::new("s6-mcp-tools").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");
    repo.file(
        "crates/core/src/plan.rs",
        indoc! {"
            pub struct Plan;
            impl Plan {
                pub fn validate(&self) -> bool { true }
            }
        "},
    )
    .expect("plan.rs");
    repo.file(
        "crates/cli/src/run.rs",
        indoc! {"
            use crate::plan::Plan;
            pub fn run(p: &Plan) -> bool {
                p.validate()
            }
        "},
    )
    .expect("run.rs");

    // Full server lists all seven symbolic tools.
    let full = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    let list_resp = full
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {}
        }))
        .expect("tools/list reply");
    let names: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "kiban_check",
            "kiban_map",
            "kiban_preflight",
            "kiban_symbols",
            "kiban_callers",
            "kiban_architecture",
            "kiban_refactor",
        ]
    );

    // Symbolic caller lookup resolves `Plan.validate` without line/col numbers.
    let callers_resp = full
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "kiban_callers",
                "arguments": {
                    "path": "crates/core/src/plan.rs",
                    "symbol": "Plan.validate",
                    "max_tokens": 500
                }
            }
        }))
        .expect("kiban_callers reply");
    let sc = &callers_resp["result"]["structuredContent"];
    assert_eq!(sc["resolved_member"].as_str(), Some("validate"));
    assert_eq!(sc["total_callers"].as_u64(), Some(1));
    assert_eq!(
        sc["callers"][0]["path"].as_str(),
        Some("crates/cli/src/run.rs")
    );
}

#[test]
fn symbolic_mcp_refreshes_stale_files_and_enforces_deny_first_masks() {
    let suite = Suite::new("s6-mcp-fresh-mask").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");
    repo.file("crates/cli/src/run.rs", "pub fn run() -> bool { true }\n")
        .expect("run.rs");

    let full = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());

    // First call warms the index; second call without edits refreshes zero
    // files.
    let _ = full
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "kiban_check", "arguments": {} }
        }))
        .expect("warmup check");
    let check_1 = full
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "kiban_check", "arguments": {} }
        }))
        .expect("check 1");
    assert_eq!(
        check_1["result"]["structuredContent"]["refreshed_files"].as_u64(),
        Some(0),
        "index already warm from previous call"
    );

    // Disk freshness check: modify a file between two calls and verify refresh.
    repo.file(
        "crates/cli/src/run.rs",
        indoc! {"
            pub fn run() -> bool {
                let ok = true;
                ok
            }
        "},
    )
    .expect("edit run.rs");
    let check_2 = full
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "kiban_check", "arguments": {} }
        }))
        .expect("check 2");
    assert!(
        check_2["result"]["structuredContent"]["refreshed_files"]
            .as_u64()
            .is_some_and(|n| n >= 1),
        "edited disk file must trigger index refresh: {check_2}"
    );

    // Deny-first hook mask hides unlisted tools and rejects calls to them.
    let masked = SymbolicMcpServer::new(
        repo.path().to_path_buf(),
        McpConfig {
            tool_mask: "-*,kiban_preflight,kiban_symbols".to_owned(),
            ..McpConfig::default()
        },
    );
    assert_eq!(
        masked.enabled_tools(),
        vec!["kiban_preflight", "kiban_symbols"]
    );
    let blocked = masked
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "kiban_refactor", "arguments": {} }
        }))
        .expect("blocked call");
    assert_eq!(blocked["error"]["code"].as_i64(), Some(-32602));
}

#[rstest]
#[case::all("*", "kiban_check", true)]
#[case::deny_all_then_allow("-*,kiban_preflight,kiban_symbols", "kiban_symbols", true)]
#[case::deny_all_blocks_other("-*,kiban_preflight,kiban_symbols", "kiban_refactor", false)]
#[case::allow_all_then_deny_one("*,-kiban_refactor", "kiban_refactor", false)]
#[case::allow_all_keeps_other("*,-kiban_refactor", "kiban_map", true)]
fn tool_mask_evaluates_deny_first_rules(
    #[case] mask_expr: &str,
    #[case] tool: &str,
    #[case] expected: bool,
) {
    let mask = ToolMask::parse(mask_expr);
    assert_eq!(mask.allows(tool), expected);
}

#[test]
fn refactor_cli_and_mcp_emit_readonly_diff_and_apply_writes_cleanly() {
    let suite = Suite::new("s6-refactor").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");
    let original_src = indoc! {"
        pub fn compute(a: i32, b: i32) -> i32 {
            double(a + b)
        }
    "};
    repo.file("src/lib.rs", original_src).expect("src/lib.rs");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&[
        "refactor",
        "--dir",
        &dir_str,
        "--lang",
        "rust",
        "--pattern",
        "double($X)",
        "--replace",
        "$X * 2",
        "--dry-run",
    ]);
    assert_eq!(code, ExitCode::SUCCESS, "stderr={stderr}");
    assert_eq!(
        repo.read("src/lib.rs").expect("read"),
        original_src,
        "--dry-run must leave disk files unchanged"
    );

    // Verify MCP kiban_refactor produces the exact same read-only unified diff.
    let mcp = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    let mcp_resp = mcp
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "kiban_refactor",
                "arguments": {
                    "lang": "rust",
                    "pattern": "double($X)",
                    "replace": "$X * 2"
                }
            }
        }))
        .expect("mcp refactor");
    let mcp_diff = mcp_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("mcp diff text");
    assert_eq!(
        mcp_diff.trim(),
        stdout.trim(),
        "CLI refactor and MCP kiban_refactor must emit identical diffs"
    );
    let plan: EditPlan =
        serde_json::from_value(mcp_resp["result"]["structuredContent"]["edit_plan"].clone())
            .expect("deserialize EditPlan");
    let mut sources = BTreeMap::new();
    sources.insert(
        "src/lib.rs".to_owned(),
        repo.read("src/lib.rs").expect("read"),
    );
    let ws_edit = edit_plan_to_workspace_edit_json(repo.path(), &sources, &plan);
    assert!(
        ws_edit["changes"].as_object().is_some_and(|m| m.len() == 1),
        "LSP WorkspaceEdit must mirror EditPlan edits"
    );
    insta::assert_snapshot!("refactor_stm_dry_run_diff", stdout);

    // Apply writes atomically to disk.
    let (apply_code, _out, apply_err) = run_kiban_bin(&[
        "refactor",
        "--dir",
        &dir_str,
        "--lang",
        "rust",
        "--pattern",
        "double($X)",
        "--replace",
        "$X * 2",
        "--apply",
    ]);
    assert_eq!(apply_code, ExitCode::SUCCESS, "apply stderr={apply_err}");
    assert_eq!(
        repo.read("src/lib.rs").expect("read after apply"),
        indoc! {"
            pub fn compute(a: i32, b: i32) -> i32 {
                (a + b) * 2
            }
        "},
        "--apply must write parenthesized rewrite to disk"
    );
}

#[test]
fn authoring_loop_ast_test_rule_and_luau_api_snapshots() {
    let suite = Suite::new("s6-authoring").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    let sample = repo
        .file("sample.rs", "pub fn add(a: i32, b: i32) -> i32 { a + b }\n")
        .expect("sample.rs");
    let rule = repo
        .file(
            ".kiban/checks/no_raw_sql.luau",
            indoc! {r#"
                rule "custom/no-raw-sql" {
                    lang = "rust",
                    pattern = "db.query($SQL)",
                    severity = "error",
                    message = "avoid raw SQL queries",
                }
            "#},
        )
        .expect("rule");
    let fixtures = repo.dir("fixtures").expect("fixtures dir");
    repo.file(
        "fixtures/expect-violation.rs",
        "fn bad(db: Db, x: &str) { db.query(x); }\n",
    )
    .expect("violation fixture");
    repo.file(
        "fixtures/expect-clean.rs",
        "fn good(db: Db, x: &str) { db.prepared(x); }\n",
    )
    .expect("clean fixture");

    // 1. kiban ast
    let sample_str = sample.display().to_string();
    let (ast_code, ast_out, ast_err) = run_kiban_bin(&["ast", &sample_str, "--lang", "rust"]);
    assert_eq!(ast_code, ExitCode::SUCCESS, "ast stderr={ast_err}");
    insta::assert_snapshot!("kiban_ast_sample_rs", ast_out);

    // 2. kiban test-rule --inline
    let rule_str = rule.display().to_string();
    let (inline_code, inline_out, inline_err) = run_kiban_bin(&[
        "test-rule",
        &rule_str,
        "--inline",
        "fn f() { db.query(x); }",
        "--json",
    ]);
    assert_eq!(inline_code, ExitCode::SUCCESS, "inline stderr={inline_err}");
    let inline_json: Value = serde_json::from_str(&inline_out).expect("inline json");
    assert_eq!(inline_json["passed"].as_bool(), Some(true));
    assert_eq!(
        inline_json["cases"][0]["hits"][0]["rule_id"].as_str(),
        Some("custom/no-raw-sql")
    );

    // 3. kiban test-rule --fixture
    let fix_str = fixtures.display().to_string();
    let (fix_code, fix_out, fix_err) =
        run_kiban_bin(&["test-rule", &rule_str, "--fixture", &fix_str, "--json"]);
    assert_eq!(fix_code, ExitCode::SUCCESS, "fixture stderr={fix_err}");
    let fix_json: Value = serde_json::from_str(&fix_out).expect("fixture json");
    assert_eq!(fix_json["passed"].as_bool(), Some(true));
    assert_eq!(fix_json["cases"].as_array().map(Vec::len), Some(2));

    // 4. kiban luau-api --examples
    let (api_code, api_out, api_err) = run_kiban_bin(&["luau-api", "--examples"]);
    assert_eq!(api_code, ExitCode::SUCCESS, "luau-api stderr={api_err}");
    insta::assert_snapshot!("kiban_luau_api_with_examples", api_out);
}

#[test]
fn cli_output_type_is_importable_for_smoke_check() {
    let empty = CliOutput::Empty(EmptyOutcome::default());
    let val = serde_json::to_value(&empty).expect("serialize empty");
    assert!(val.is_object());
}

#[test]
fn mcp_protocol_all_seven_tools_and_dir_traversal_guard() {
    let suite = Suite::new("s6-mcp-all-tools").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
            configure "duplicates" { warn_tokens = 12, warn_lines = 3 }
        "#},
    )
    .expect("kiban.luau");
    let dup_body = indoc! {r#"
        pub fn validate_one(raw: &str) {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                report_error("one");
                return;
            }
            record_valid(trimmed);
        }
    "#};
    let dup_body_2 = indoc! {r#"
        pub fn validate_two(raw: &str) {
            let cleaned = raw.trim();
            if cleaned.is_empty() {
                report_error("two");
                return;
            }
            record_valid(cleaned);
        }
    "#};
    repo.file("src/a.rs", dup_body).expect("src/a.rs");
    repo.file("src/b.rs", dup_body_2).expect("src/b.rs");

    let srv = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());

    // Handshake: init, ping, notice, and unknown method.
    let init = srv
        .handle_message(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }))
        .expect("init reply");
    assert_eq!(init["result"]["serverInfo"]["name"].as_str(), Some("kiban"));

    let ping = srv
        .handle_message(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ping", "params": {} }))
        .expect("ping reply");
    assert!(ping["result"].is_object());

    assert!(
        srv.handle_message(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        }))
        .is_none(),
        "notifications emit no reply"
    );

    let unknown = srv
        .handle_message(&json!({ "jsonrpc": "2.0", "id": 3, "method": "bogus/method" }))
        .expect("unknown reply");
    assert_eq!(unknown["error"]["code"].as_i64(), Some(-32601));

    // Reject dirs outside the root.
    let escaped = srv
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "kiban_check", "arguments": { "dir": "/tmp" } }
        }))
        .expect("escape reply");
    assert_eq!(escaped["error"]["code"].as_i64(), Some(-32602));

    // Call map, preflight, symbols, arch, and clone refactor tools.
    let map_resp = srv
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "kiban_map", "arguments": { "format": "text", "max_tokens": 500 } }
        }))
        .expect("map reply");
    assert_eq!(map_resp["result"]["isError"].as_bool(), Some(false));

    let pre_resp = srv
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "kiban_preflight",
                "arguments": { "target": "src/a.rs", "name": "validate_one" }
            }
        }))
        .expect("preflight reply");
    assert_eq!(pre_resp["result"]["isError"].as_bool(), Some(false));

    let sym_resp = srv
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "kiban_symbols",
                "arguments": { "query": "validate", "max_tokens": 500 }
            }
        }))
        .expect("symbols reply");
    assert_eq!(sym_resp["result"]["isError"].as_bool(), Some(false));

    let arch_resp = srv
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "kiban_architecture",
                "arguments": { "include_dsm": true, "cycles_only": false }
            }
        }))
        .expect("arch reply");
    assert_eq!(arch_resp["result"]["isError"].as_bool(), Some(false));

    let ref_resp = srv
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": {
                "name": "kiban_refactor",
                "arguments": { "helper_name": "shared_validate", "roi_multiplier": 1.0 }
            }
        }))
        .expect("refactor reply");
    assert_eq!(ref_resp["result"]["isError"].as_bool(), Some(false));
}

#[test]
fn refactor_clone_mode_cli_formats_confidence_gate_and_single_flag_error() {
    let suite = Suite::new("s6-refactor-clones").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
            configure "duplicates" { warn_tokens = 12, warn_lines = 3 }
        "#},
    )
    .expect("kiban.luau");
    repo.file(
        "src/a.rs",
        indoc! {r#"
            pub fn check_one(raw: &str) {
                setup_one();
                start_span("one");
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    emit_err("one");
                }
                finish_span("one");
            }
        "#},
    )
    .expect("a.rs");
    repo.file(
        "src/b.rs",
        indoc! {r#"
            pub fn check_two(raw: &str) {
                setup_two();
                extra_two();
                start_span("two");
                let cleaned = raw.trim();
                if cleaned.is_empty() {
                    emit_err("two");
                }
                finish_span("two");
            }
        "#},
    )
    .expect("b.rs");

    let dir_str = repo.path().display().to_string();

    // Reject --pattern when --replace is missing.
    let (bad_code, _, _) = run_kiban_bin(&["refactor", "--dir", &dir_str, "--pattern", "foo($X)"]);
    assert_ne!(bad_code, ExitCode::SUCCESS);

    // Clone dry-run across terminal, ai, and json formats.
    let (t_code, t_out, t_err) = run_kiban_bin(&[
        "refactor",
        "--dir",
        &dir_str,
        "--helper-name",
        "shared_check",
        "--roi-multiplier",
        "1.0",
        "--format",
        "terminal",
    ]);
    assert_eq!(t_code, ExitCode::SUCCESS, "terminal stderr={t_err}");
    assert_ne!(t_out, "");

    let (ai_code, ai_out, ai_err) = run_kiban_bin(&[
        "refactor",
        "--dir",
        &dir_str,
        "--helper-name",
        "shared_check",
        "--roi-multiplier",
        "1.0",
        "--format",
        "ai",
    ]);
    assert_eq!(ai_code, ExitCode::SUCCESS, "ai stderr={ai_err}");
    assert_ne!(ai_out, "");

    let (j_code, j_out, j_err) = run_kiban_bin(&[
        "refactor",
        "--dir",
        &dir_str,
        "--helper-name",
        "shared_check",
        "--roi-multiplier",
        "1.0",
        "--format",
        "json",
    ]);
    assert_eq!(j_code, ExitCode::SUCCESS, "json stderr={j_err}");
    assert_ne!(j_out, "");

    // A high cap skips writes and sets applied to false.
    let (skip_code, skip_out, skip_err) = run_kiban_bin(&[
        "refactor",
        "--dir",
        &dir_str,
        "--helper-name",
        "shared_check",
        "--roi-multiplier",
        "1.0",
        "--min-confidence",
        "0.99",
        "--apply",
        "--format",
        "json",
    ]);
    assert_eq!(skip_code, ExitCode::SUCCESS, "stderr={skip_err}");
    let skip_json: Value = serde_json::from_str(&skip_out).expect("skip json");
    assert_eq!(skip_json["applied"].as_bool(), Some(false));

    // Default confidence writes edits and sets applied to true.
    let (ok_code, ok_out, ok_err) = run_kiban_bin(&[
        "refactor",
        "--dir",
        &dir_str,
        "--helper-name",
        "shared_check",
        "--roi-multiplier",
        "1.0",
        "--apply",
        "--format",
        "json",
    ]);
    assert_eq!(ok_code, ExitCode::SUCCESS, "stderr={ok_err}");
    let ok_json: Value = serde_json::from_str(&ok_out).expect("ok json");
    assert_eq!(
        ok_json["applied"].as_bool(),
        Some(true),
        "ok_json={ok_json}"
    );
}
