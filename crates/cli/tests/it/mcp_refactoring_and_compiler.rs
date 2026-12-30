use std::fs;

use indoc::indoc;
use kiban::{McpConfig, SymbolicMcpServer};
use serde_json::json;

use crate::common::Suite;

#[test]
fn mcp_extract_file_and_organize_imports_return_read_only_edit_plans() {
    let suite = Suite::new("mcp-refactor-tools").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");
    let original_lib = indoc! {"
        use std::path::PathBuf;
        use std::collections::BTreeMap;

        pub fn helper(p: PathBuf, m: BTreeMap<String, usize>) -> usize {
            p.as_os_str().len() + m.len()
        }

        pub fn keep() -> usize {
            1
        }
    "};
    repo.file("src/lib.rs", original_lib).expect("src/lib.rs");

    let server = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());

    let extract_resp = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "kiban_extract_file",
                "arguments": {
                    "source": "src/lib.rs",
                    "target": "src/helper.rs",
                    "symbols": ["helper"]
                }
            }
        }))
        .expect("extract reply");
    assert_eq!(extract_resp["result"]["isError"].as_bool(), Some(false));
    let extract_sc = &extract_resp["result"]["structuredContent"];
    assert_eq!(extract_sc["read_only"].as_bool(), Some(true));
    assert_eq!(
        extract_sc["outcome"]["applicable"].as_bool(),
        Some(true),
        "extract-file must plan cleanly: {extract_sc}"
    );
    assert!(
        !repo.path().join("src/helper.rs").exists(),
        "MCP kiban_extract_file must stay read-only and never create files on disk"
    );

    let imports_resp = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "kiban_organize_imports",
                "arguments": {
                    "paths": ["src/lib.rs"]
                }
            }
        }))
        .expect("organize imports reply");
    assert_eq!(imports_resp["result"]["isError"].as_bool(), Some(false));
    let imports_sc = &imports_resp["result"]["structuredContent"];
    assert_eq!(imports_sc["read_only"].as_bool(), Some(true));
    assert!(
        imports_sc["edit_plan"].is_object(),
        "unsorted imports must return an EditPlan: {imports_sc}"
    );
    let on_disk = fs::read_to_string(repo.path().join("src/lib.rs")).expect("read lib.rs");
    assert_eq!(on_disk, original_lib, "disk file stays unchanged");
}

#[test]
fn mcp_check_ingests_pyright_ruff_and_swiftc_compiler_json() {
    let suite = Suite::new("mcp-compiler-presets").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");
    repo.file("app/main.py", "x: int = 'bad'\n")
        .expect("app/main.py");
    repo.file("Sources/Main.swift", "let unused = 1\n")
        .expect("Main.swift");
    repo.file(
        "reports/pyright.json",
        r#"{"generalDiagnostics":[{"file":"app/main.py","severity":"error","message":"Cannot assign str to int","rule":"reportAssignmentType","range":{"start":{"line":0,"character":9},"end":{"line":0,"character":14}}}]}"#,
    )
    .expect("pyright.json");
    repo.file(
        "reports/ruff.json",
        r#"[{"code":"F401","message":"unused import","filename":"app/main.py","location":{"row":1,"column":1},"end_location":{"row":1,"column":4}}]"#,
    )
    .expect("ruff.json");
    repo.file(
        "reports/swiftc.json",
        r#"[{"file":"Sources/Main.swift","line":1,"column":5,"severity":"warning","code":"unused_value","message":"unused local"}]"#,
    )
    .expect("swiftc.json");

    let server = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    let check_resp = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "kiban_check",
                "arguments": {
                    "compiler_json": [
                        "pyright:reports/pyright.json",
                        "ruff:reports/ruff.json",
                        "swiftc:reports/swiftc.json"
                    ]
                }
            }
        }))
        .expect("check reply");
    assert_eq!(check_resp["result"]["isError"].as_bool(), Some(false));
    let diags = check_resp["result"]["structuredContent"]["diagnostics"]
        .as_array()
        .expect("diagnostics array");
    let rules: Vec<&str> = diags.iter().filter_map(|d| d["rule_id"].as_str()).collect();
    assert_eq!(
        rules,
        vec![
            "compiler/swiftc/unused_value",
            "compiler/ruff/F401",
            "compiler/pyright/reportAssignmentType",
        ]
    );
}

#[test]
fn mcp_rename_runs_without_trust_gate_and_rejects_path_escape() {
    let suite = Suite::new("mcp-rename-untrusted").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            configure "lsp_clients" {
                enabled = false,
            }
        "#},
    )
    .expect("kiban.luau");
    repo.file("src/lib.rs", "pub fn demo() {}\n")
        .expect("src/lib.rs");

    let server = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    let resp = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "kiban_rename",
                "arguments": {
                    "path": "src/lib.rs",
                    "line": 1,
                    "column": 8,
                    "new_name": "renamed_demo"
                }
            }
        }))
        .expect("rename reply");
    assert_eq!(resp["result"]["isError"].as_bool(), Some(false));
    assert!(resp["result"]["structuredContent"]["prepared"].is_null());

    let escape_rename = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "kiban_rename",
                "arguments": {
                    "path": "../outside.rs",
                    "byte_offset": 0,
                    "new_name": "renamed_demo"
                }
            }
        }))
        .expect("escape rename reply");
    assert_eq!(escape_rename["result"]["isError"].as_bool(), Some(true));
}

#[test]
fn mcp_refactor_clone_mode_and_extract_file_options() {
    let suite = Suite::new("mcp-refactor-options").expect("suite");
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
            pub fn run_a(raw: &str) -> usize {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return "a".len();
                }
                trimmed.len()
            }
        "#},
    )
    .expect("src/a.rs");
    repo.file(
        "src/b.rs",
        indoc! {r#"
            pub fn run_b(raw: &str) -> usize {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return "b".len();
                }
                trimmed.len()
            }
        "#},
    )
    .expect("src/b.rs");

    let server = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    let refactor_resp = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "kiban_refactor",
                "arguments": {
                    "helper_name": "shared_trim_len",
                    "roi_multiplier": 1.0,
                    "max_total_params": 6,
                    "max_divergence_params": 3,
                    "lsp": true
                }
            }
        }))
        .expect("refactor reply");
    assert_eq!(refactor_resp["result"]["isError"].as_bool(), Some(false));
    assert!(
        refactor_resp["result"]["structuredContent"]["edit_plan"].is_object(),
        "clone refactor must emit an EditPlan: {refactor_resp}"
    );

    let extract_opts = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "kiban_extract_file",
                "arguments": {
                    "source": "src/a.rs",
                    "target": "src/moved.rs",
                    "symbols": ["run_a"],
                    "reexport": "public_only",
                    "visibility_promotion": "minimal",
                    "preserve_headers": true,
                    "update_callers": true,
                    "enforce_boundaries": "warn",
                    "allow_existing_target": false,
                    "lsp": true
                }
            }
        }))
        .expect("extract opts reply");
    assert_eq!(extract_opts["result"]["isError"].as_bool(), Some(false));
}

#[test]
fn mcp_organize_imports_enforces_containment_and_propagates_config_errors() {
    let suite = Suite::new("mcp-imports-guards").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");
    repo.file("src/a.rs", "pub fn ok() -> usize { 1 }\n")
        .expect("src/a.rs");

    let server = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    let escape_imports = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "kiban_organize_imports",
                "arguments": { "paths": ["../outside.rs"], "remove_unused": false }
            }
        }))
        .expect("escape imports reply");
    assert_eq!(escape_imports["result"]["isError"].as_bool(), Some(true));

    let dir_imports = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "kiban_organize_imports",
                "arguments": { "paths": ["src"], "remove_unused": false }
            }
        }))
        .expect("directory imports reply");
    assert_eq!(dir_imports["result"]["isError"].as_bool(), Some(true));

    let workspace_imports = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "kiban_organize_imports",
                "arguments": { "remove_unused": false }
            }
        }))
        .expect("workspace imports reply");
    assert_eq!(
        workspace_imports["result"]["isError"].as_bool(),
        Some(false)
    );

    let bad = suite.scenario("bad-imports-cfg").expect("bad scenario");
    bad.file(
        "kiban.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            configure "imports" { organize = { unknown_field = true } }
        "#},
    )
    .expect("bad kiban.luau");
    let bad_server = SymbolicMcpServer::new(bad.path().to_path_buf(), McpConfig::default());
    let bad_resp = bad_server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "kiban_organize_imports", "arguments": {} }
        }))
        .expect("bad cfg reply");
    assert_eq!(bad_resp["result"]["isError"].as_bool(), Some(true));
}

#[test]
fn mcp_callers_propagates_cross_file_guard_within_configured_hops() {
    let suite = Suite::new("mcp-callers-hops").expect("suite");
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
        "src/guard.rs",
        indoc! {"
            pub fn prepare_session() {
                verify_actor();
            }
        "},
    )
    .expect("src/guard.rs");
    repo.file(
        "src/auth.rs",
        indoc! {"
            pub fn verify_actor() {
                authorize();
            }
        "},
    )
    .expect("src/auth.rs");
    repo.file(
        "src/db.rs",
        indoc! {"
            pub fn write_db() {}
            pub fn authorize() {}
        "},
    )
    .expect("src/db.rs");
    repo.file(
        "src/handlers.rs",
        indoc! {"
            use crate::{db::{authorize, write_db}, guard::prepare_session};
            pub fn h1() { authorize(); write_db(); }
            pub fn h2() { authorize(); write_db(); }
            pub fn h3() { authorize(); write_db(); }
            pub fn h4() { authorize(); write_db(); }
            pub fn h5() { prepare_session(); write_db(); }
        "},
    )
    .expect("src/handlers.rs");

    let server = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    let resp = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "kiban_callers",
                "arguments": { "path": "src/db.rs", "symbol": "write_db" }
            }
        }))
        .expect("callers reply");
    assert_eq!(resp["result"]["isError"].as_bool(), Some(false));
    assert_eq!(
        resp["result"]["structuredContent"]["outliers"]
            .as_array()
            .map(Vec::len),
        Some(0),
        "cross-file helper guard must propagate in kiban_callers: {resp}"
    );

    // Edit handlers.rs so the call cache refreshes and flags the new caller.
    repo.file(
        "src/handlers.rs",
        indoc! {"
            use crate::{db::{authorize, write_db}, guard::prepare_session};
            pub fn h1() { authorize(); write_db(); }
            pub fn h2() { authorize(); write_db(); }
            pub fn h3() { authorize(); write_db(); }
            pub fn h4() { authorize(); write_db(); }
            pub fn h5() { prepare_session(); write_db(); }
            pub fn h6_unguarded() { write_db(); }
        "},
    )
    .expect("update handlers.rs");
    let resp_after_edit = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "kiban_callers",
                "arguments": { "path": "src/db.rs", "symbol": "write_db" }
            }
        }))
        .expect("callers reply after edit");
    assert_eq!(resp_after_edit["result"]["isError"].as_bool(), Some(false));
    assert_eq!(
        resp_after_edit["result"]["structuredContent"]["outliers"]
            .as_array()
            .map(Vec::len),
        Some(1),
        "cache must invalidate on file edit and report new unguarded caller: {resp_after_edit}"
    );
}
