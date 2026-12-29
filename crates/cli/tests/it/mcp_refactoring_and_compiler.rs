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
fn mcp_rename_fails_closed_when_workspace_is_untrusted() {
    let suite = Suite::new("mcp-rename-untrusted").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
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
    assert_eq!(resp["result"]["isError"].as_bool(), Some(true));
}
