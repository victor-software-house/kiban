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
