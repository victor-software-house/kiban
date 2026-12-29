use std::{
    collections::BTreeMap,
    io::{self, Write as _},
    process::{ExitCode, Stdio},
};

use indoc::indoc;
use kiban::{
    McpConfig, SymbolicMcpServer, ToolMask,
    cli::{CliOutput, EmptyOutcome},
    core::plan::{EditPlan, Plan},
    lsp::edit_plan_to_workspace_edit_json,
};
use rstest::rstest;
use serde_json::{Value, json};

use crate::common::{Scenario, Suite, kiban_cmd, run_kiban_bin};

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
            "kiban_extract_file",
            "kiban_organize_imports",
            "kiban_rename",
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

fn populate_mcp_clone_repo(repo: &Scenario) -> io::Result<()> {
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
            configure "duplicates" { warn_tokens = 12, warn_lines = 3 }
        "#},
    )?;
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
    )?;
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
    )?;
    Ok(())
}

#[test]
fn mcp_protocol_handshake_and_dir_traversal_guard() {
    let suite = Suite::new("s6-mcp-handshake").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    populate_mcp_clone_repo(&repo).expect("populate");
    let srv = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());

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
        .is_none()
    );

    let unknown = srv
        .handle_message(&json!({ "jsonrpc": "2.0", "id": 3, "method": "bogus/method" }))
        .expect("unknown reply");
    assert_eq!(unknown["error"]["code"].as_i64(), Some(-32601));

    let escaped = srv
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "kiban_check", "arguments": { "dir": "/tmp" } }
        }))
        .expect("escape reply");
    assert_eq!(escaped["error"]["code"].as_i64(), Some(-32602));
}

#[rstest]
#[case::map("kiban_map", json!({ "format": "text", "max_tokens": 500 }))]
#[case::preflight("kiban_preflight", json!({ "target": "src/a.rs", "name": "check_one" }))]
#[case::symbols_fuzzy("kiban_symbols", json!({ "query": "ck_one", "max_edits": 2 }))]
#[case::arch_dsm("kiban_architecture", json!({ "include_dsm": true, "cycles_only": false }))]
#[case::arch_cycles("kiban_architecture", json!({ "include_dsm": true, "cycles_only": true }))]
#[case::callers_colon("kiban_callers", json!({ "path": "src/a.rs", "symbol": "mod::check_one" }))]
#[case::refactor_clones("kiban_refactor", json!({ "helper_name": "shared_check", "roi_multiplier": 1.0 }))]
fn mcp_symbolic_tools_dispatch_cleanly(#[case] tool_name: &str, #[case] args: Value) {
    let suite = Suite::new("s6-mcp-dispatch").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    populate_mcp_clone_repo(&repo).expect("populate");
    let srv = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    let resp = srv
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": tool_name, "arguments": args }
        }))
        .expect("tool reply");
    assert_eq!(
        resp["result"]["isError"].as_bool(),
        Some(false),
        "{tool_name} failed: {resp}"
    );
}

#[rstest]
#[case::terminal("terminal")]
#[case::ai("ai")]
#[case::json("json")]
fn refactor_clone_mode_renders_all_formats(#[case] fmt: &str) {
    let suite = Suite::new("s6-refactor-fmt").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    populate_mcp_clone_repo(&repo).expect("populate");
    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&[
        "refactor",
        "--dir",
        &dir_str,
        "--helper-name",
        "shared_check",
        "--roi-multiplier",
        "1.0",
        "--format",
        fmt,
    ]);
    assert_eq!(code, ExitCode::SUCCESS, "fmt={fmt} stderr={stderr}");
    assert_ne!(stdout, "");
}

#[test]
fn refactor_clone_mode_confidence_gate_apply_and_single_flag_error() {
    let suite = Suite::new("s6-refactor-apply").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    populate_mcp_clone_repo(&repo).expect("populate");
    let dir_str = repo.path().display().to_string();

    let (bad_code, _, _) = run_kiban_bin(&["refactor", "--dir", &dir_str, "--pattern", "foo($X)"]);
    assert_ne!(bad_code, ExitCode::SUCCESS);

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

#[test]
fn authoring_commands_handle_max_depth_failing_fixtures_and_plain_api() {
    let suite = Suite::new("s6-authoring-edges").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    let sample = repo
        .file("sample.rs", "pub fn f(x: i32) -> i32 { x + 1 }\n")
        .expect("sample.rs");
    let rule = repo
        .file(
            "rule.luau",
            indoc! {r#"
                rule "custom/no-todo" {
                    lang = "rust",
                    pattern = "todo!()",
                    severity = "error",
                    message = "avoid todo",
                }
            "#},
        )
        .expect("rule.luau");
    let bad_dir = repo.dir("bad_fix").expect("bad_fix");
    repo.file("bad_fix/expect-violation.rs", "fn clean() {}\n")
        .expect("mismatch fixture");

    let sample_str = sample.display().to_string();
    let (ast_code, ast_out, ast_err) = run_kiban_bin(&[
        "ast",
        &sample_str,
        "--lang",
        "rust",
        "--max-depth",
        "2",
        "--format",
        "json",
    ]);
    assert_eq!(ast_code, ExitCode::SUCCESS, "ast stderr={ast_err}");
    assert_ne!(ast_out, "");

    let rule_str = rule.display().to_string();
    let bad_str = bad_dir.display().to_string();
    let (fail_code, _, _) = run_kiban_bin(&["test-rule", &rule_str, "--fixture", &bad_str]);
    assert_ne!(fail_code, ExitCode::SUCCESS);

    let (missing_code, _, _) = run_kiban_bin(&["test-rule", &rule_str]);
    assert_ne!(missing_code, ExitCode::SUCCESS);

    let (api_code, api_out, api_err) = run_kiban_bin(&["luau-api", "--format", "json"]);
    assert_eq!(api_code, ExitCode::SUCCESS, "api stderr={api_err}");
    assert_ne!(api_out, "");

    let on_rule = repo
        .file(
            "on_rule.luau",
            indoc! {r#"
                rule "custom/find-call" {
                    lang = "rust",
                    on = "call_expression",
                    severity = "warn",
                    message = "call found",
                }
            "#},
        )
        .expect("on_rule");
    let on_str = on_rule.display().to_string();
    let (on_code, on_out, on_err) = run_kiban_bin(&[
        "test-rule",
        &on_str,
        "--inline",
        "fn g() { run(); }",
        "--format",
        "json",
    ]);
    assert_eq!(on_code, ExitCode::SUCCESS, "on_rule stderr={on_err}");
    let on_json: Value = serde_json::from_str(&on_out).expect("on json");
    assert_eq!(
        on_json["cases"][0]["hits"].as_array().map(Vec::len),
        Some(1)
    );
}

#[test]
fn mcp_stdio_cli_and_ai_diagnostics_truncation() {
    let suite = Suite::new("s6-mcp-stdio").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    populate_mcp_clone_repo(&repo).expect("populate");
    let dir_str = repo.path().display().to_string();

    let mut child = kiban_cmd()
        .args(["mcp", "--dir", &dir_str, "--tools", "*"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kiban mcp");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        let payload = indoc! {r#"
            {"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
            not-valid-json
            {"jsonrpc":"2.0","id":2,"method":"ping","params":{}}
            {"jsonrpc":"2.0","id":3,"method":"resources/list","params":{}}
        "#};
        stdin.write_all(payload.as_bytes()).expect("write stdin");
    }
    let output = child.wait_with_output().expect("wait mcp");
    assert!(output.status.success(), "mcp stdio exited non-zero");
    let text = String::from_utf8(output.stdout).expect("utf8");
    let replies: Vec<Value> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid json reply"))
        .collect();
    assert_eq!(
        replies[0]["result"]["serverInfo"]["name"].as_str(),
        Some("kiban")
    );
    assert_eq!(replies[1]["error"]["code"].as_i64(), Some(-32700));

    // Run check --format ai with diagnostics so AI summary lines execute.
    repo.file(
        "src/bad.rs",
        indoc! {r#"
            pub fn bad() {
                let msg = "line1\nline2\nline3";
                println!("{msg}");
            }
        "#},
    )
    .expect("bad.rs");
    let (_chk_code, chk_out, _chk_err) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--format", "ai"]);
    assert_ne!(chk_out, "");

    // Exercise McpConfig overrides from a Plan.
    let mut plan = Plan::default();
    plan.overrides.insert(
        "mcp".to_owned(),
        json!({ "tool_mask": "*,-kiban_refactor", "max_search_results": 10 }),
    );
    let parsed_cfg = McpConfig::from_plan(&plan);
    assert_eq!(parsed_cfg.max_search_results, 10);
}

#[test]
fn ai_format_truncation_and_empty_refactor_presentation() {
    let (ai_api_code, ai_api_out, _) = run_kiban_bin(&["luau-api", "--examples", "--format", "ai"]);
    assert_eq!(ai_api_code, ExitCode::SUCCESS);
    assert_eq!(
        ai_api_out.lines().last(),
        Some("... (truncated to token budget)")
    );

    let suite = Suite::new("s6-ai-trunc").expect("suite");
    let empty_repo = suite.scenario("empty").expect("empty scenario");
    empty_repo
        .file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("empty kiban.luau");
    let empty_dir = empty_repo.path().display().to_string();
    let (ref_code, ref_out, _) = run_kiban_bin(&["refactor", "--dir", &empty_dir]);
    assert_eq!(ref_code, ExitCode::SUCCESS);
    assert_eq!(ref_out.trim(), "no extractable clones found");

    let many_bad = (0..50)
        .map(|i| format!(r#"pub fn bad_{i}() {{ let s = "a\nb\nc"; println!("{{s}}"); }}"#))
        .collect::<Vec<_>>()
        .join("\n");
    empty_repo.file("src/many.rs", &many_bad).expect("many.rs");
    let (_many_code, many_out, _) =
        run_kiban_bin(&["check", "--dir", &empty_dir, "--format", "ai"]);
    assert!(
        many_out.lines().any(|line| line.starts_with("... (+")),
        "expected truncated AI diagnostics footer: {many_out}"
    );
}
